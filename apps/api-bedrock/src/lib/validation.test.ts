import { describe, expect, it } from "vitest";

import {
  DOCUMENT_NAMES,
  MAX_DECODED_MEDIA_BYTES,
  OPERATION_LIMITS,
  OPERATIONS,
  base64DecodedByteLength,
  checkContentEncoding,
  validateInvokeRequest,
} from "./validation.ts";

const REQUEST_ID = "9f8b1e0c-77a2-4f4e-8a1d-1c9f5b3e2d10";

function base64OfBytes(count: number): string {
  return Buffer.alloc(count, 7).toString("base64");
}

function chatBody(overrides: Record<string, unknown> = {}): string {
  return JSON.stringify({
    operation: "chat",
    system: "You are a budgeting assistant.",
    messages: [{ role: "user", content: [{ type: "text", text: "hello" }] }],
    client_request_id: REQUEST_ID,
    ...overrides,
  });
}

function statementBody(media: Record<string, unknown>): string {
  return JSON.stringify({
    operation: "statement_import",
    system: "Extract transactions.",
    messages: [
      {
        role: "user",
        content: [{ type: "text", text: "Categorize these." }, media],
      },
    ],
    client_request_id: REQUEST_ID,
  });
}

function expectFailure(body: string) {
  const result = validateInvokeRequest(body);
  if (result.ok) throw new Error("expected validation to fail");
  return result.failure;
}

function expectSuccess(body: string) {
  const result = validateInvokeRequest(body);
  if (!result.ok) {
    throw new Error(`expected validation to pass, got: ${result.failure.message}`);
  }
  return result.value;
}

describe("AD-8 step 0: transport guard", () => {
  it("accepts an absent, empty, or identity Content-Encoding", () => {
    expect(checkContentEncoding(undefined)).toBeUndefined();
    expect(checkContentEncoding({})).toBeUndefined();
    expect(checkContentEncoding({ "Content-Encoding": "identity" })).toBeUndefined();
    expect(checkContentEncoding({ "content-encoding": " IDENTITY " })).toBeUndefined();
    expect(checkContentEncoding({ "content-encoding": "" })).toBeUndefined();
  });

  it("rejects any real encoding with 415 and no fallback", () => {
    for (const encoding of ["gzip", "br", "deflate", "gzip, identity"]) {
      const failure = checkContentEncoding({ "Content-Encoding": encoding });
      expect(failure).toEqual({
        code: "unsupported_encoding",
        status: 415,
        message: expect.any(String),
      });
    }
  });

  it("matches the header case-insensitively as HTTP requires", () => {
    expect(checkContentEncoding({ "CONTENT-ENCODING": "gzip" })?.status).toBe(415);
  });
});

describe("closed top-level schema", () => {
  it("accepts the exact four-field contract", () => {
    const prepared = expectSuccess(chatBody());
    expect(prepared.operation).toBe("chat");
    expect(prepared.clientRequestId).toBe(REQUEST_ID);
    expect(prepared.messages).toEqual([
      { role: "user", content: [{ type: "text", text: "hello" }] },
    ]);
  });

  it("rejects a missing or malformed body", () => {
    expect(expectFailure("").code).toBe("validation");
    expect(validateInvokeRequest(undefined).ok).toBe(false);
    expect(expectFailure("{").message).toMatch(/valid JSON/);
    expect(expectFailure("[]").message).toMatch(/JSON object/);
    expect(expectFailure('"a"').message).toMatch(/JSON object/);
  });

  it("rejects a client-supplied model id as an unknown field", () => {
    const failure = expectFailure(
      chatBody({ model_id: "us.anthropic.claude-sonnet-4-6" })
    );
    expect(failure.status).toBe(400);
    expect(failure.message).toContain("model_id");
  });

  it("rejects a client-supplied token limit override as an unknown field", () => {
    expect(expectFailure(chatBody({ max_tokens: 99999 })).message).toContain(
      "max_tokens"
    );
    expect(expectFailure(chatBody({ maxTokens: 1 })).message).toContain("maxTokens");
  });

  it("rejects a body-supplied identity, which is never trusted", () => {
    expect(expectFailure(chatBody({ user_id: "someone-else" })).message).toContain(
      "user_id"
    );
    expect(expectFailure(chatBody({ sub: "someone-else" })).message).toContain("sub");
  });

  it("rejects a legacy separate media field", () => {
    expect(expectFailure(chatBody({ media: {} })).message).toContain("media");
  });

  it("rejects an operation outside the closed enum", () => {
    expect(expectFailure(chatBody({ operation: "summarize" })).code).toBe(
      "validation"
    );
    expect(expectFailure(chatBody({ operation: "CHAT" })).code).toBe("validation");
    expect(expectFailure(chatBody({ operation: 1 })).code).toBe("validation");
  });

  it("accepts every operation in the closed enum", () => {
    expect(OPERATIONS).toEqual([
      "chat",
      "statement_import",
      "project_advice",
      "trends_insight",
    ]);
    for (const operation of ["chat", "project_advice", "trends_insight"] as const) {
      expect(expectSuccess(chatBody({ operation })).operation).toBe(operation);
    }
  });

  it("requires system to be a string or blocks, and permits an empty string", () => {
    expect(expectFailure(chatBody({ system: 42 })).code).toBe("validation");
    expect(expectFailure(chatBody({ system: null })).code).toBe("validation");
    expect(expectSuccess(chatBody({ system: "" })).system).toEqual([{ text: "" }]);
  });

  describe("system blocks", () => {
    const block = (text: string, cache?: unknown) => ({
      type: "text",
      text,
      ...(cache === undefined ? {} : { cache }),
    });

    it("turns a string into one uncached block", () => {
      expect(expectSuccess(chatBody()).system).toEqual([
        { text: "You are a budgeting assistant." },
      ]);
    });

    it("gives the first cached block 1h and the second 5m, whatever sits between", () => {
      const system = expectSuccess(
        chatBody({
          system: [block("stable", true), block("plain"), block("volatile", true)],
        })
      ).system;

      expect(system).toEqual([
        { text: "stable", cacheTtl: "1h" },
        { text: "plain" },
        { text: "volatile", cacheTtl: "5m" },
      ]);
    });

    it("refuses a third cached block, an empty array and more than three blocks", () => {
      const three = [block("a", true), block("b", true), block("c", true)];
      expect(expectFailure(chatBody({ system: three })).code).toBe("validation");
      expect(expectFailure(chatBody({ system: [] })).code).toBe("validation");
      expect(
        expectFailure(
          chatBody({ system: [block("a"), block("b"), block("c"), block("d")] })
        ).code
      ).toBe("validation");
    });

    it("refuses unknown block fields, a non-text type, empty text and a falsy cache flag", () => {
      for (const bad of [
        { ...block("a"), ttl: "1h" },
        { type: "image", text: "a" },
        block(""),
        block("a", false),
        block("a", "1h"),
        "a string, not a block",
      ]) {
        expect(expectFailure(chatBody({ system: [bad] })).code).toBe("validation");
      }
    });

    it("refuses cache on every operation but chat, without echoing the block", () => {
      const failure = expectFailure(
        JSON.stringify({
          operation: "trends_insight",
          system: [block("SECRET-PROMPT", true)],
          messages: [{ role: "user", content: [{ type: "text", text: "x" }] }],
          client_request_id: REQUEST_ID,
        })
      );

      expect(failure.code).toBe("validation");
      expect(failure.message).not.toContain("SECRET-PROMPT");
    });

    it("accepts uncached blocks on a non-chat operation", () => {
      const value = expectSuccess(
        JSON.stringify({
          operation: "project_advice",
          system: [block("plain")],
          messages: [{ role: "user", content: [{ type: "text", text: "x" }] }],
          client_request_id: REQUEST_ID,
        })
      );

      expect(value.system).toEqual([{ text: "plain" }]);
    });

    it("keeps the request to exactly four top-level fields", () => {
      const failure = expectFailure(
        chatBody({ system: [block("a", true)], model: "x" })
      );

      expect(failure.message).toContain("model");
    });
  });

  it("requires client_request_id to be a UUID and never uses it as an idempotency token", () => {
    expect(expectFailure(chatBody({ client_request_id: "abc" })).code).toBe(
      "validation"
    );
    expect(expectFailure(chatBody({ client_request_id: 1 })).code).toBe("validation");
    expect(
      expectSuccess(chatBody({ client_request_id: REQUEST_ID.toUpperCase() }))
        .clientRequestId
    ).toBe(REQUEST_ID.toUpperCase());
  });
});

describe("closed message and content schema", () => {
  it("rejects an empty or non-array messages field", () => {
    expect(expectFailure(chatBody({ messages: [] })).message).toMatch(/non-empty/);
    expect(expectFailure(chatBody({ messages: {} })).message).toMatch(/non-empty/);
  });

  it("rejects an unknown message field or an unknown role", () => {
    expect(
      expectFailure(
        chatBody({
          messages: [
            { role: "user", content: [{ type: "text", text: "x" }], name: "n" },
          ],
        })
      ).message
    ).toContain("name");
    expect(
      expectFailure(
        chatBody({ messages: [{ role: "system", content: [{ type: "text", text: "x" }] }] })
      ).message
    ).toMatch(/role must be one of/);
  });

  it("rejects empty content and an unknown content type", () => {
    expect(
      expectFailure(chatBody({ messages: [{ role: "user", content: [] }] })).message
    ).toMatch(/non-empty array/);
    expect(
      expectFailure(
        chatBody({ messages: [{ role: "user", content: [{ type: "video" }] }] })
      ).message
    ).toMatch(/type must be one of/);
  });

  it("rejects an unknown field inside a content block", () => {
    expect(
      expectFailure(
        chatBody({
          messages: [
            { role: "user", content: [{ type: "text", text: "x", cache: true }] },
          ],
        })
      ).message
    ).toContain("cache");
  });

  it("reports the failing position without echoing any content", () => {
    const failure = expectFailure(
      chatBody({
        messages: [
          { role: "user", content: [{ type: "text", text: "safe" }] },
          { role: "assistant", content: [{ type: "text", text: "SECRET-BALANCE-4242" }, { type: "image", format: "png", data_base64: "AAAA" }] },
        ],
      })
    );
    expect(failure.message).toContain("messages[1].content[1]");
    expect(failure.message).not.toContain("SECRET-BALANCE-4242");
    expect(failure.message).not.toContain("AAAA");
  });
});

describe("per-operation content rules", () => {
  it("refuses an image or document block on every text-only operation", () => {
    for (const operation of ["project_advice", "trends_insight"] as const) {
      for (const block of [
        { type: "image", format: "png", data_base64: "AAAA" },
        { type: "document", format: "pdf", data_base64: "AAAA" },
      ]) {
        const failure = expectFailure(
          chatBody({
            operation,
            messages: [{ role: "user", content: [block] }],
          })
        );
        expect(failure.code).toBe("validation");
        expect(failure.message).toContain(operation);
      }
    }
  });

  it("accepts exactly one text block plus one media block for statement_import", () => {
    const prepared = expectSuccess(
      statementBody({ type: "image", format: "png", data_base64: base64OfBytes(64) })
    );
    expect(prepared.messages[0]!.content.map((block) => block.type)).toEqual([
      "text",
      "image",
    ]);
    const media = prepared.messages[0]!.content[1]!;
    expect(media.type === "image" && media.bytes.byteLength).toBe(64);
  });

  it("accepts a pdf document for statement_import", () => {
    const prepared = expectSuccess(
      statementBody({ type: "document", format: "pdf", data_base64: base64OfBytes(32) })
    );
    const media = prepared.messages[0]!.content[1]!;
    expect(media.type).toBe("document");
    expect(media.type === "document" && media.bytes.byteLength).toBe(32);
  });

  it("rejects zero, two, or more media blocks for statement_import", () => {
    const noMedia = JSON.stringify({
      operation: "statement_import",
      system: "s",
      messages: [{ role: "user", content: [{ type: "text", text: "t" }] }],
      client_request_id: REQUEST_ID,
    });
    expect(expectFailure(noMedia).message).toMatch(/exactly one text block/);

    const twoMedia = JSON.stringify({
      operation: "statement_import",
      system: "s",
      messages: [
        {
          role: "user",
          content: [
            { type: "text", text: "t" },
            { type: "image", format: "png", data_base64: base64OfBytes(8) },
            { type: "image", format: "png", data_base64: base64OfBytes(8) },
          ],
        },
      ],
      client_request_id: REQUEST_ID,
    });
    expect(expectFailure(twoMedia).message).toMatch(/exactly one text block/);
  });

  it("rejects two text blocks or a missing text block for statement_import", () => {
    const twoText = JSON.stringify({
      operation: "statement_import",
      system: "s",
      messages: [
        {
          role: "user",
          content: [
            { type: "text", text: "a" },
            { type: "text", text: "b" },
            { type: "image", format: "png", data_base64: base64OfBytes(8) },
          ],
        },
      ],
      client_request_id: REQUEST_ID,
    });
    expect(expectFailure(twoText).message).toMatch(/exactly one text block/);

    const onlyMedia = JSON.stringify({
      operation: "statement_import",
      system: "s",
      messages: [
        {
          role: "user",
          content: [{ type: "image", format: "png", data_base64: base64OfBytes(8) }],
        },
      ],
      client_request_id: REQUEST_ID,
    });
    expect(expectFailure(onlyMedia).message).toMatch(/exactly one text block/);
  });

  it("rejects more than one message, or a non-user message, for statement_import", () => {
    const twoMessages = JSON.stringify({
      operation: "statement_import",
      system: "s",
      messages: [
        {
          role: "user",
          content: [
            { type: "text", text: "a" },
            { type: "image", format: "png", data_base64: base64OfBytes(8) },
          ],
        },
        { role: "assistant", content: [{ type: "text", text: "b" }] },
      ],
      client_request_id: REQUEST_ID,
    });
    expect(expectFailure(twoMessages).message).toMatch(/exactly one message/);

    const assistantOnly = JSON.stringify({
      operation: "statement_import",
      system: "s",
      messages: [
        {
          role: "assistant",
          content: [
            { type: "text", text: "a" },
            { type: "image", format: "png", data_base64: base64OfBytes(8) },
          ],
        },
      ],
      client_request_id: REQUEST_ID,
    });
    expect(expectFailure(assistantOnly).message).toMatch(/role 'user'/);
  });

  it("rejects an unsupported media format", () => {
    expect(
      expectFailure(
        statementBody({ type: "image", format: "gif", data_base64: base64OfBytes(8) })
      ).message
    ).toMatch(/format for operation 'statement_import' must be one of: png, jpeg/);
    expect(
      expectFailure(
        statementBody({ type: "document", format: "docx", data_base64: base64OfBytes(8) })
      ).message
    ).toMatch(
      /format for operation 'statement_import' must be one of: pdf, csv, txt, xls, xlsx/
    );
  });

  it("never accepts a client-supplied document name", () => {
    expect(
      expectFailure(
        statementBody({
          type: "document",
          format: "pdf",
          data_base64: base64OfBytes(8),
          name: "../../etc/passwd",
        })
      ).message
    ).toContain("name");
  });
});

describe("base64 and media size ceilings", () => {
  it("computes the decoded length from the encoded length, including padding", () => {
    expect(base64DecodedByteLength("")).toBe(0);
    expect(base64DecodedByteLength(Buffer.alloc(1).toString("base64"))).toBe(1);
    expect(base64DecodedByteLength(Buffer.alloc(2).toString("base64"))).toBe(2);
    expect(base64DecodedByteLength(Buffer.alloc(3).toString("base64"))).toBe(3);
    expect(base64DecodedByteLength(Buffer.alloc(600).toString("base64"))).toBe(600);
  });

  it("rejects malformed base64 as a validation error, never as a size error", () => {
    for (const encoded of ["not!base64", "AAA", "AA=A", "===="]) {
      const failure = expectFailure(
        statementBody({ type: "image", format: "png", data_base64: encoded })
      );
      expect(failure.code).toBe("validation");
    }
  });

  it("rejects an empty or non-string data_base64", () => {
    expect(
      expectFailure(statementBody({ type: "image", format: "png", data_base64: "" }))
        .message
    ).toMatch(/non-empty string/);
    expect(
      expectFailure(statementBody({ type: "image", format: "png", data_base64: 5 }))
        .message
    ).toMatch(/non-empty string/);
  });

  it("accepts media exactly at the 4 MiB decoded ceiling", () => {
    const prepared = expectSuccess(
      statementBody({
        type: "document",
        format: "pdf",
        data_base64: base64OfBytes(MAX_DECODED_MEDIA_BYTES),
      })
    );
    const media = prepared.messages[0]!.content[1]!;
    expect(media.type === "document" && media.bytes.byteLength).toBe(
      MAX_DECODED_MEDIA_BYTES
    );
  });

  it("rejects media one byte over the ceiling with 413 payload_too_large", () => {
    const failure = expectFailure(
      statementBody({
        type: "document",
        format: "pdf",
        data_base64: base64OfBytes(MAX_DECODED_MEDIA_BYTES + 1),
      })
    );
    expect(failure).toMatchObject({ code: "payload_too_large", status: 413 });
  });
});

describe("serialized JSON ceilings exclude media", () => {
  it("pins the architecture's concrete per-operation limits", () => {
    expect(OPERATION_LIMITS).toEqual({
      chat: { serializedJsonBytes: 1048576, outputTokens: 4096 },
      statement_import: { serializedJsonBytes: 262144, outputTokens: 8192 },
      project_advice: { serializedJsonBytes: 262144, outputTokens: 1024 },
      trends_insight: { serializedJsonBytes: 262144, outputTokens: 1024 },
    });
  });

  it("lets a large but legal attachment through without counting toward the JSON ceiling", () => {
    // 4 MiB of media base64-encodes to ~5.3 MiB, far over statement_import's
    // 256 KiB JSON ceiling: excluding media is what makes the ceiling meaningful.
    const prepared = expectSuccess(
      statementBody({
        type: "document",
        format: "pdf",
        data_base64: base64OfBytes(MAX_DECODED_MEDIA_BYTES),
      })
    );
    expect(prepared.operation).toBe("statement_import");
  });

  it("rejects oversized non-media JSON with 413", () => {
    const failure = expectFailure(
      chatBody({
        operation: "project_advice",
        messages: [
          {
            role: "user",
            content: [{ type: "text", text: "x".repeat(300 * 1024) }],
          },
        ],
      })
    );
    expect(failure).toMatchObject({ code: "payload_too_large", status: 413 });
    expect(failure.message).toContain("project_advice");
  });

  it("allows chat a larger JSON budget than the other operations", () => {
    const body = chatBody({
      messages: [
        { role: "user", content: [{ type: "text", text: "x".repeat(300 * 1024) }] },
      ],
    });
    expect(expectSuccess(body).operation).toBe("chat");
  });
});

/*
 * Input is bounded in BYTES, not tokens: quota is one unit per request, so there is no
 * upstream token count to gate on and no input-token ceiling to enforce. Only the output
 * ceiling stays token-shaped, because only the model can apply it.
 */
describe("no input-token ceiling exists to be enforced", () => {
  it("declares only a byte ceiling and an output-token ceiling per operation", () => {
    for (const [operation, limits] of Object.entries(OPERATION_LIMITS)) {
      expect(Object.keys(limits).sort(), operation).toEqual([
        "outputTokens",
        "serializedJsonBytes",
      ]);
    }
  });

  /* A reintroduced input-token limit would need an upstream count to compare against,
   * which is exactly the call this design removed. */
  it("exports no input-token ceiling check", async () => {
    const module = await import("./validation.ts");
    expect(module).not.toHaveProperty("checkInputTokenCeiling");
    expect(Object.keys(module).filter((name) => /inputToken/i.test(name))).toEqual([]);
  });
});

/*
 * Confirmed against the current contract before encoding: the AWS Bedrock user
 * guide states the Anthropic Messages API "operates on alternating user and
 * assistant conversational turns", and this repo's own `alternating_turns` helper
 * documents that "Bedrock rejects any history that repeats a role or opens with the
 * assistant". Prefilling with a trailing assistant turn is documented as supported,
 * so that case must stay legal.
 */
describe("role alternation is rejected as validation, not as an outage", () => {
  function chatWithRoles(roles: ("user" | "assistant")[]): string {
    return JSON.stringify({
      operation: "chat",
      system: "s",
      messages: roles.map((role) => ({
        role,
        content: [{ type: "text", text: "t" }],
      })),
      client_request_id: REQUEST_ID,
    });
  }

  it("accepts a well-formed alternating history", () => {
    expect(expectSuccess(chatWithRoles(["user"])).operation).toBe("chat");
    expect(
      expectSuccess(chatWithRoles(["user", "assistant", "user"])).messages
    ).toHaveLength(3);
    expect(
      expectSuccess(chatWithRoles(["user", "assistant", "user", "assistant", "user"]))
        .messages
    ).toHaveLength(5);
  });

  /* Prefilling the answer with a final assistant turn is a supported pattern, so
   * rejecting it would break a legitimate caller. */
  it("allows a trailing assistant turn, which is the documented prefill pattern", () => {
    expect(
      expectSuccess(chatWithRoles(["user", "assistant"])).messages
    ).toHaveLength(2);
    expect(
      expectSuccess(chatWithRoles(["user", "assistant", "user", "assistant"]))
        .messages
    ).toHaveLength(4);
  });

  it("rejects a history that opens with the assistant", () => {
    const failure = expectFailure(chatWithRoles(["assistant", "user"]));

    expect(failure).toMatchObject({ code: "validation", status: 400 });
    expect(failure.message).toMatch(/begin with a 'user' turn/);
  });

  it("rejects a repeated role and names the offending position", () => {
    const failure = expectFailure(chatWithRoles(["user", "user"]));

    expect(failure).toMatchObject({ code: "validation", status: 400 });
    expect(failure.message).toContain("messages[1]");
    expect(failure.message).toContain("user");
  });

  it("rejects a repeated assistant role mid-history", () => {
    const failure = expectFailure(
      chatWithRoles(["user", "assistant", "assistant", "user"])
    );

    expect(failure).toMatchObject({ code: "validation", status: 400 });
    expect(failure.message).toContain("messages[2]");
  });

  /* The whole point of catching it here: `validation` forbids fallback, whereas the
   * `hosted_unavailable` it would otherwise become sends the desktop to a BYO
   * provider that rejects the identical history for the identical reason. */
  it("never classifies a malformed history as a hosted outage", () => {
    for (const roles of [
      ["assistant"],
      ["assistant", "user"],
      ["user", "user"],
      ["user", "assistant", "assistant"],
    ] as ("user" | "assistant")[][]) {
      const failure = expectFailure(chatWithRoles(roles));
      expect(failure.code, roles.join(",")).toBe("validation");
      expect(failure.code).not.toBe("hosted_unavailable");
    }
  });

  it("applies the same rule to the other text operations", () => {
    for (const operation of ["project_advice", "trends_insight"] as const) {
      const body = JSON.stringify({
        operation,
        system: "s",
        messages: [
          { role: "user", content: [{ type: "text", text: "a" }] },
          { role: "user", content: [{ type: "text", text: "b" }] },
        ],
        client_request_id: REQUEST_ID,
      });
      expect(expectFailure(body).code, operation).toBe("validation");
    }
  });
});

/*
 * Chat attachments. Unlike statement_import, chat carries history, so the rules are
 * positional rather than shape-exact: at most one media block, on the newest user turn.
 */
describe("chat attachment rules", () => {
  function chatWithAttachment(media: Record<string, unknown>): string {
    return chatBody({
      messages: [
        { role: "user", content: [{ type: "text", text: "earlier" }] },
        { role: "assistant", content: [{ type: "text", text: "earlier answer" }] },
        { role: "user", content: [{ type: "text", text: "what is in this?" }, media] },
      ],
    });
  }

  it("accepts one media block on the newest user message", () => {
    const prepared = expectSuccess(
      chatWithAttachment({
        type: "document",
        format: "csv",
        data_base64: base64OfBytes(64),
      })
    );

    const newest = prepared.messages[2]!;
    expect(newest.role).toBe("user");
    expect(newest.content).toHaveLength(2);
    const media = newest.content[1]!;
    expect(media.type).toBe("document");
    expect(media.type === "document" && media.format).toBe("csv");
    expect(media.type === "document" && media.bytes.byteLength).toBe(64);
  });

  it("accepts every document format the contract declares", () => {
    for (const format of ["pdf", "csv", "txt", "xls", "xlsx"] as const) {
      const prepared = expectSuccess(
        chatWithAttachment({ type: "document", format, data_base64: base64OfBytes(8) })
      );
      const media = prepared.messages[2]!.content[1]!;
      expect(media.type === "document" && media.format, format).toBe(format);
    }
  });

  it("accepts an image attachment on a chat turn", () => {
    const prepared = expectSuccess(
      chatWithAttachment({ type: "image", format: "png", data_base64: base64OfBytes(8) })
    );

    expect(prepared.messages[2]!.content[1]!.type).toBe("image");
  });

  /*
   * The desktop never persists attachment bytes, so media on an older turn could only come
   * from a caller replaying something the app cannot have re-derived.
   */
  it("refuses media on any message other than the newest user turn", () => {
    const failure = expectFailure(
      chatBody({
        messages: [
          {
            role: "user",
            content: [
              { type: "text", text: "earlier" },
              { type: "document", format: "pdf", data_base64: base64OfBytes(8) },
            ],
          },
          { role: "assistant", content: [{ type: "text", text: "answer" }] },
          { role: "user", content: [{ type: "text", text: "newest" }] },
        ],
      })
    );

    expect(failure.code).toBe("validation");
    expect(failure.status).toBe(400);
    // Positioned, so a caller can locate the offending block in its own payload.
    expect(failure.message).toContain("messages[0].content[1]");
    expect(failure.message).toContain("newest");
  });

  it("refuses media on an assistant turn", () => {
    const failure = expectFailure(
      chatBody({
        messages: [
          { role: "user", content: [{ type: "text", text: "ask" }] },
          {
            role: "assistant",
            content: [
              { type: "text", text: "answer" },
              { type: "image", format: "png", data_base64: base64OfBytes(8) },
            ],
          },
        ],
      })
    );

    expect(failure.code).toBe("validation");
  });

  /* One file per message: two would double the effective media ceiling for one quota unit. */
  it("refuses more than one media block", () => {
    const failure = expectFailure(
      chatBody({
        messages: [
          {
            role: "user",
            content: [
              { type: "text", text: "two files" },
              { type: "document", format: "csv", data_base64: base64OfBytes(8) },
              { type: "document", format: "pdf", data_base64: base64OfBytes(8) },
            ],
          },
        ],
      })
    );

    expect(failure.code).toBe("validation");
    expect(failure.message).toContain("at most one");
  });

  it("refuses an attachment with no accompanying text block", () => {
    const failure = expectFailure(
      chatBody({
        messages: [
          {
            role: "user",
            content: [{ type: "document", format: "pdf", data_base64: base64OfBytes(8) }],
          },
        ],
      })
    );

    expect(failure.code).toBe("validation");
  });

  it("refuses a document format outside the contract", () => {
    for (const format of ["docx", "doc", "html", "md", "png"]) {
      const failure = expectFailure(
        chatWithAttachment({ type: "document", format, data_base64: base64OfBytes(8) })
      );
      expect(failure.code, format).toBe("validation");
    }
  });

  /* The 4 MiB media boundary is unchanged by chat gaining attachments. */
  it("refuses a chat attachment over the decoded media ceiling", () => {
    const failure = expectFailure(
      chatWithAttachment({
        type: "document",
        format: "csv",
        data_base64: base64OfBytes(MAX_DECODED_MEDIA_BYTES + 1),
      })
    );

    expect(failure.code).toBe("payload_too_large");
    expect(failure.status).toBe(413);
  });

  it("accepts a chat attachment exactly at the decoded media ceiling", () => {
    const prepared = expectSuccess(
      chatWithAttachment({
        type: "document",
        format: "csv",
        data_base64: base64OfBytes(MAX_DECODED_MEDIA_BYTES),
      })
    );

    const media = prepared.messages[2]!.content[1]!;
    expect(media.type === "document" && media.bytes.byteLength).toBe(
      MAX_DECODED_MEDIA_BYTES
    );
  });

  /*
   * A text-only chat request must validate exactly as it did before attachments existed:
   * every conversation in the app is one of these.
   */
  it("leaves a text-only chat request unaffected", () => {
    const prepared = expectSuccess(chatBody());

    expect(prepared.operation).toBe("chat");
    expect(prepared.messages[0]!.content).toHaveLength(1);
  });
});

/*
 * Document formats and document names are per operation, not global. Widening either for
 * chat's benefit would change what statement_import sends to the model, which is the one
 * thing this feature may not do.
 */
describe("per-operation document formats and names", () => {
  function documentBody(
    operation: string,
    format: string,
    extra: Record<string, unknown> = {}
  ): string {
    return JSON.stringify({
      operation,
      system: "s",
      messages: [
        {
          role: "user",
          content: [
            { type: "text", text: "read this" },
            { type: "document", format, data_base64: base64OfBytes(16) },
          ],
        },
      ],
      client_request_id: REQUEST_ID,
      ...extra,
    });
  }

  const WIDER_FORMATS = ["txt", "xls", "xlsx"] as const;

  /* INVARIANT — statement_import accepts statement PDFs, CSV exports, Excel workbooks, and
   * plain-text exports (txt/tsv and OFX/QFX/QBO bank downloads, all sent as `txt`). */
  it("accepts pdf, csv, txt, xls, and xlsx documents for statement_import", () => {
    for (const format of ["pdf", "csv", ...WIDER_FORMATS] as const) {
      const prepared = expectSuccess(documentBody("statement_import", format));
      const media = prepared.messages[0]!.content[1]!;

      expect(media.type === "document" && media.format, format).toBe(format);
    }
  });

  it("accepts every wider format on chat", () => {
    for (const format of WIDER_FORMATS) {
      const prepared = expectSuccess(documentBody("chat", format));
      const media = prepared.messages[0]!.content[1]!;

      expect(media.type === "document" && media.format, format).toBe(format);
    }
  });

  it("still accepts png and jpeg images for statement_import", () => {
    for (const format of ["png", "jpeg"] as const) {
      const prepared = expectSuccess(
        statementBody({ type: "image", format, data_base64: base64OfBytes(16) })
      );

      expect(prepared.messages[0]!.content[1]!.type, format).toBe("image");
    }
  });

  /* INVARIANT — the Bedrock document name is per operation. statement_import keeps
   * `statement`; chat gets a neutral `attachment` because a chat file is not a statement. */
  it("resolves the document name from the operation", () => {
    expect(DOCUMENT_NAMES.statement_import).toBe("statement");
    expect(DOCUMENT_NAMES.chat).toBe("attachment");
  });

  it("stamps each operation's name onto its prepared document block", () => {
    expect(
      expectSuccess(documentBody("statement_import", "pdf")).messages[0]!.content[1]
    ).toMatchObject({ type: "document", name: "statement" });
    expect(
      expectSuccess(documentBody("chat", "csv")).messages[0]!.content[1]
    ).toMatchObject({ type: "document", name: "attachment" });
  });

  /* A name that could be read as a path or a file name would defeat the whole reason the
   * caller is not allowed to supply one. */
  it("never resolves a name that looks like a file name or a path", () => {
    for (const operation of OPERATIONS) {
      const name = DOCUMENT_NAMES[operation];

      expect(name, operation).not.toContain(".");
      expect(name, operation).not.toContain("/");
      expect(name, operation).not.toContain("\\");
    }
  });

  it("gives every operation a resolved name", () => {
    for (const operation of OPERATIONS) {
      expect(DOCUMENT_NAMES[operation], operation).toBeTruthy();
    }
  });

  /* The two text-only surfaces take no document at all, and the empty format list must read
   * as "not permitted for this operation" rather than an empty allow-list message. */
  it("refuses a document on the text-only operations by naming the operation", () => {
    for (const operation of ["project_advice", "trends_insight"] as const) {
      const failure = expectFailure(documentBody(operation, "pdf"));

      expect(failure.code, operation).toBe("validation");
      expect(failure.message, operation).toContain(operation);
    }
  });
});

/*
 * Native tool use. Every failure here must be `validation` and raised before a quota unit is
 * reserved: Bedrock refuses an unpaired or malformed tool exchange only after the reserve,
 * and that refusal would be refunded as an outage and sent to BYO, hiding the bug.
 */
describe("native tool use", () => {
  const TOOL = {
    name: "query_expenses",
    description: "Lists expenses.",
    input_schema: { type: "object", properties: { limit: { type: "integer" } } },
  };
  const OTHER_TOOL = { ...TOOL, name: "create_expense" };

  const user = (...content: Record<string, unknown>[]) => ({ role: "user", content });
  const assistant = (...content: Record<string, unknown>[]) => ({ role: "assistant", content });
  const text = (value = "t") => ({ type: "text", text: value });
  const toolUse = (id: string, extra: Record<string, unknown> = {}) => ({
    type: "tool_use",
    tool_use_id: id,
    name: "query_expenses",
    input: { limit: 5 },
    ...extra,
  });
  const toolResult = (id: string, extra: Record<string, unknown> = {}) => ({
    type: "tool_result",
    tool_use_id: id,
    status: "success",
    text: "12 rows",
    ...extra,
  });
  const withTools = (messages: unknown[], overrides: Record<string, unknown> = {}) =>
    chatBody({ tools: [TOOL], messages, ...overrides });

  const ROUND_TRIP = [
    user(text("compare")),
    assistant(text("checking"), toolUse("a"), toolUse("b")),
    user(toolResult("a"), toolResult("b", { status: "error" }), text("answer now")),
  ];

  describe("tools", () => {
    it("accepts 1 to 16 tools and prepares them with an `inputSchema`", () => {
      const prepared = expectSuccess(chatBody({ tools: [TOOL, OTHER_TOOL] }));

      expect(prepared.tools).toEqual([
        { name: "query_expenses", description: "Lists expenses.", inputSchema: TOOL.input_schema },
        { name: "create_expense", description: "Lists expenses.", inputSchema: TOOL.input_schema },
      ]);

      const sixteen = Array.from({ length: 16 }, (_, index) => ({ ...TOOL, name: `tool_${index}` }));
      expect(expectSuccess(chatBody({ tools: sixteen })).tools).toHaveLength(16);
    });

    it("prepares an empty tool list when the request has none", () => {
      expect(expectSuccess(chatBody()).tools).toEqual([]);
    });

    it("refuses tools on every operation but chat", () => {
      for (const operation of ["statement_import", "project_advice", "trends_insight"]) {
        const failure = expectFailure(
          JSON.stringify({
            operation,
            system: "s",
            messages: [user(text())],
            client_request_id: REQUEST_ID,
            tools: [TOOL],
          })
        );
        expect(failure.code, operation).toBe("validation");
        expect(failure.message, operation).toContain(operation);
      }
    });

    it("refuses zero tools, seventeen tools, and a non-array", () => {
      const seventeen = Array.from({ length: 17 }, (_, index) => ({ ...TOOL, name: `tool_${index}` }));
      for (const tools of [[], seventeen, null, {}, "query_expenses"]) {
        expect(expectFailure(chatBody({ tools })).code, JSON.stringify(tools)?.slice(0, 20)).toBe(
          "validation"
        );
      }
    });

    it("refuses a name outside the pattern, a duplicate name, and a non-string name", () => {
      for (const name of ["", "has space", "dot.name", "é", "a".repeat(65), 7, null]) {
        expect(expectFailure(chatBody({ tools: [{ ...TOOL, name }] })).code, String(name)).toBe(
          "validation"
        );
      }
      expect(expectSuccess(chatBody({ tools: [{ ...TOOL, name: "a".repeat(64) }] })).tools).toHaveLength(1);

      const failure = expectFailure(chatBody({ tools: [TOOL, { ...OTHER_TOOL }, TOOL] }));
      expect(failure.code).toBe("validation");
      expect(failure.message).toContain("tools[2]");
    });

    it("refuses an empty, non-string or oversized description, counted in UTF-8 bytes", () => {
      for (const description of ["", 3, null, "x".repeat(4097), "é".repeat(2049)]) {
        expect(
          expectFailure(chatBody({ tools: [{ ...TOOL, description }] })).code,
          String(description).slice(0, 8)
        ).toBe("validation");
      }
      expect(
        expectSuccess(chatBody({ tools: [{ ...TOOL, description: "é".repeat(2048) }] })).tools
      ).toHaveLength(1);
      expect(
        expectSuccess(chatBody({ tools: [{ ...TOOL, description: "x".repeat(4096) }] })).tools
      ).toHaveLength(1);
    });

    it("refuses an input_schema that is not an object whose type is 'object'", () => {
      for (const input_schema of [
        {},
        { type: "string" },
        { type: ["object"] },
        [],
        null,
        "object",
      ]) {
        expect(
          expectFailure(chatBody({ tools: [{ ...TOOL, input_schema }] })).code,
          JSON.stringify(input_schema)
        ).toBe("validation");
      }
    });

    it("refuses an unknown field on a tool, a missing field, and a non-object entry", () => {
      expect(expectFailure(chatBody({ tools: [{ ...TOOL, strict: true }] })).message).toContain(
        "strict"
      );
      const { description: _description, ...noDescription } = TOOL;
      void _description;
      expect(expectFailure(chatBody({ tools: [noDescription] })).code).toBe("validation");
      expect(expectFailure(chatBody({ tools: ["query_expenses"] })).code).toBe("validation");
    });

    it("keeps the request to the four required fields plus `tools`", () => {
      expect(expectFailure(chatBody({ tools: [TOOL], tool_choice: "any" })).message).toContain(
        "tool_choice"
      );
    });

    it("never echoes a description or schema in a failure", () => {
      const failure = expectFailure(
        chatBody({
          tools: [{ ...TOOL, description: "SECRET-DESCRIPTION", input_schema: { type: "string", x: "SECRET-SCHEMA" } }],
        })
      );

      expect(failure.message).not.toContain("SECRET-DESCRIPTION");
      expect(failure.message).not.toContain("SECRET-SCHEMA");
    });

    it("counts the tools JSON toward the chat 1 MiB serialized ceiling", () => {
      const schemaOf = (bytes: number) => ({
        type: "object",
        properties: { note: { type: "string", description: "x".repeat(bytes) } },
      });

      expect(
        expectSuccess(chatBody({ tools: [{ ...TOOL, input_schema: schemaOf(900 * 1024) }] })).tools
      ).toHaveLength(1);

      const failure = expectFailure(
        chatBody({ tools: [{ ...TOOL, input_schema: schemaOf(1100 * 1024) }] })
      );
      expect(failure).toMatchObject({ code: "payload_too_large", status: 413 });
    });
  });

  describe("tool blocks", () => {
    it("prepares a full round trip with the results first in the user message", () => {
      const prepared = expectSuccess(withTools(ROUND_TRIP));

      expect(prepared.messages[1]!.content).toEqual([
        { type: "text", text: "checking" },
        { type: "tool_use", toolUseId: "a", name: "query_expenses", input: { limit: 5 } },
        { type: "tool_use", toolUseId: "b", name: "query_expenses", input: { limit: 5 } },
      ]);
      expect(prepared.messages[2]!.content).toEqual([
        { type: "tool_result", toolUseId: "a", status: "success", text: "12 rows" },
        { type: "tool_result", toolUseId: "b", status: "error", text: "12 rows" },
        { type: "text", text: "answer now" },
      ]);
    });

    it("accepts a user message that holds only tool results", () => {
      const messages = [user(text()), assistant(toolUse("a")), user(toolResult("a"))];

      expect(expectSuccess(withTools(messages)).messages).toHaveLength(3);
    });

    it("accepts several tool rounds in one history", () => {
      const messages = [
        user(text()),
        assistant(toolUse("a")),
        user(toolResult("a")),
        assistant(toolUse("b")),
        user(toolResult("b"), text("final")),
      ];

      expect(expectSuccess(withTools(messages)).messages).toHaveLength(5);
    });

    it("accepts a trailing assistant message that holds no tool_use", () => {
      const messages = [user(text()), assistant(toolUse("a")), user(toolResult("a")), assistant(text("so"))];

      expect(expectSuccess(withTools(messages)).messages).toHaveLength(4);
    });

    it("refuses tool blocks when the request carries no tools, saying tools are required", () => {
      for (const block of [toolUse("a"), toolResult("a")]) {
        const role = block.type === "tool_use" ? "assistant" : "user";
        const failure = expectFailure(
          chatBody({
            messages: [user(text()), { role, content: [block] }],
          })
        );
        expect(failure.code, block.type).toBe("validation");
        expect(failure.message, block.type).toContain("tools");
        expect(failure.message, block.type).toContain("messages[1].content[0]");
      }
    });

    it("refuses tool blocks on a non-chat operation", () => {
      const failure = expectFailure(
        JSON.stringify({
          operation: "project_advice",
          system: "s",
          messages: [user(toolResult("a"))],
          client_request_id: REQUEST_ID,
        })
      );

      expect(failure.code).toBe("validation");
      expect(failure.message).toContain("project_advice");
    });

    it("refuses a tool_use on a user message and a tool_result on an assistant message", () => {
      const toolUseOnUser = expectFailure(
        withTools([user(text()), assistant(toolUse("a")), user(toolResult("a"), toolUse("b"))])
      );
      expect(toolUseOnUser.code).toBe("validation");
      expect(toolUseOnUser.message).toContain("messages[2].content[1]");

      const resultOnAssistant = expectFailure(
        withTools([user(text()), assistant(toolResult("a"))])
      );
      expect(resultOnAssistant.code).toBe("validation");
      expect(resultOnAssistant.message).toContain("messages[1].content[0]");
    });

    it("refuses unknown fields on a tool_use and on a tool_result", () => {
      expect(
        expectFailure(withTools([user(text()), assistant(toolUse("a", { cache: true }))])).message
      ).toContain("cache");
      expect(
        expectFailure(
          withTools([user(text()), assistant(toolUse("a")), user(toolResult("a", { is_error: true }))])
        ).message
      ).toContain("is_error");
    });

    it("refuses an id outside Bedrock's pattern, empty, missing or not a string", () => {
      for (const id of ["", "has space", "a".repeat(65), "é", 5, null]) {
        expect(
          expectFailure(withTools([user(text()), assistant(toolUse("a", { tool_use_id: id }))])).code,
          String(id)
        ).toBe("validation");
        expect(
          expectFailure(
            withTools([user(text()), assistant(toolUse("a")), user(toolResult("a", { tool_use_id: id }))])
          ).code,
          String(id)
        ).toBe("validation");
      }
      const { tool_use_id: _id, ...noId } = toolUse("a");
      void _id;
      expect(expectFailure(withTools([user(text()), assistant(noId)])).code).toBe("validation");
    });

    it("refuses a tool_use name outside the pattern and an input that is not an object", () => {
      for (const name of ["", "has space", "a".repeat(65), 1]) {
        expect(
          expectFailure(withTools([user(text()), assistant(toolUse("a", { name }))])).code,
          String(name)
        ).toBe("validation");
      }
      for (const input of [[], null, "{}", 3, undefined]) {
        expect(
          expectFailure(withTools([user(text()), assistant(toolUse("a", { input }))])).code,
          JSON.stringify(input)
        ).toBe("validation");
      }
    });

    it("refuses a tool_result with a bad status or with blank text", () => {
      for (const status of ["ok", "", "SUCCESS", true, null]) {
        expect(
          expectFailure(
            withTools([user(text()), assistant(toolUse("a")), user(toolResult("a", { status }))])
          ).code,
          String(status)
        ).toBe("validation");
      }
      for (const value of ["", "   ", "\n\t", 4, null]) {
        expect(
          expectFailure(
            withTools([user(text()), assistant(toolUse("a")), user(toolResult("a", { text: value }))])
          ).code,
          JSON.stringify(value)
        ).toBe("validation");
      }
    });

    it("never echoes an id, a tool name, an input or a result in a failure", () => {
      const failure = expectFailure(
        withTools([
          user(text()),
          assistant(
            toolUse("SECRET-ID-1", { name: "SECRET_NAME", input: { v: "SECRET-INPUT" } })
          ),
          user(toolResult("SECRET-ID-2", { text: "SECRET-RESULT" })),
        ])
      );

      expect(failure.code).toBe("validation");
      for (const secret of ["SECRET-ID", "SECRET_NAME", "SECRET-INPUT", "SECRET-RESULT"]) {
        expect(failure.message, secret).not.toContain(secret);
      }
    });
  });

  describe("pairing", () => {
    it("refuses a tool_result with no tool_use before it, at message 0 or after a plain turn", () => {
      const atStart = expectFailure(withTools([user(toolResult("a"), text())]));
      expect(atStart.code).toBe("validation");
      expect(atStart.message).toContain("messages[0].content[0]");

      const afterPlain = expectFailure(
        withTools([user(text()), assistant(text("hi")), user(toolResult("a"), text())])
      );
      expect(afterPlain.code).toBe("validation");
      expect(afterPlain.message).toContain("messages[2].content[0]");
    });

    it("refuses a tool_result that answers an id the preceding assistant message did not use", () => {
      const failure = expectFailure(
        withTools([user(text()), assistant(toolUse("a")), user(toolResult("a"), toolResult("zzz"))])
      );

      expect(failure.code).toBe("validation");
      expect(failure.message).toContain("messages[2].content[1]");
    });

    it("refuses a tool_result that answers a tool_use from an earlier round", () => {
      const failure = expectFailure(
        withTools([
          user(text()),
          assistant(toolUse("a")),
          user(toolResult("a")),
          assistant(toolUse("b")),
          user(toolResult("a")),
        ])
      );

      expect(failure.code).toBe("validation");
      // The unanswered tool_use is reported first, at the earlier position.
      expect(failure.message).toContain("messages[3].content[0]");
    });

    it("refuses a tool_use that the next user message does not answer", () => {
      const failure = expectFailure(
        withTools([
          user(text()),
          assistant(toolUse("a"), toolUse("b")),
          user(toolResult("a"), text()),
        ])
      );

      expect(failure.code).toBe("validation");
      expect(failure.message).toContain("messages[1].content[1]");
    });

    it("refuses a tool_use followed by a user message with no results at all", () => {
      const failure = expectFailure(
        withTools([user(text()), assistant(toolUse("a")), user(text("next"))])
      );

      expect(failure.code).toBe("validation");
      expect(failure.message).toContain("messages[1].content[0]");
    });

    it("refuses an id answered twice", () => {
      const failure = expectFailure(
        withTools([
          user(text()),
          assistant(toolUse("a")),
          user(toolResult("a"), toolResult("a"), text()),
        ])
      );

      expect(failure.code).toBe("validation");
      expect(failure.message).toContain("messages[2].content[1]");
    });

    it("refuses a tool_use id repeated within one message", () => {
      const failure = expectFailure(
        withTools([
          user(text()),
          assistant(toolUse("a"), toolUse("a")),
          user(toolResult("a")),
        ])
      );

      expect(failure.code).toBe("validation");
      expect(failure.message).toContain("messages[1].content[1]");
    });

    it("refuses a tool_result that comes after a text, image or document block", () => {
      for (const other of [
        text(),
        { type: "image", format: "png", data_base64: base64OfBytes(8) },
        { type: "document", format: "csv", data_base64: base64OfBytes(8) },
      ]) {
        const failure = expectFailure(
          withTools([user(text()), assistant(toolUse("a")), user(text(), other, toolResult("a"))])
        );
        expect(failure.code, String(other.type)).toBe("validation");
        expect(failure.message, String(other.type)).toContain("messages[2].content[2]");
      }
    });

    it("refuses a trailing assistant message that holds a tool_use", () => {
      const failure = expectFailure(
        withTools([user(text()), assistant(text("let me look"), toolUse("a"))])
      );

      expect(failure.code).toBe("validation");
      expect(failure.message).toContain("messages[1].content[1]");
    });

    it("still applies the turn-order rule to a history that carries tool blocks", () => {
      const failure = expectFailure(
        withTools([user(text()), assistant(toolUse("a")), assistant(toolUse("b"))])
      );

      expect(failure.code).toBe("validation");
      expect(failure.message).toContain("messages[2]");
    });

    it("never classifies a pairing mistake as a hosted outage", () => {
      const failure = expectFailure(
        withTools([user(text()), assistant(toolUse("a")), user(text("next"))])
      );

      expect(failure).toMatchObject({ code: "validation", status: 400 });
    });
  });

  describe("attachment carrier", () => {
    const document = () => ({ type: "document", format: "csv", data_base64: base64OfBytes(8) });

    it("accepts the attachment on the original user message with a result-only message after it", () => {
      const prepared = expectSuccess(
        withTools([
          user(text("what is in this?"), document()),
          assistant(toolUse("a")),
          user(toolResult("a")),
        ])
      );

      expect(prepared.messages[0]!.content.map((block) => block.type)).toEqual(["text", "document"]);
    });

    it("accepts the attachment on the newest user text message after earlier tool rounds", () => {
      const prepared = expectSuccess(
        withTools([
          user(text("first")),
          assistant(toolUse("a")),
          user(toolResult("a")),
          assistant(text("done")),
          user(text("and this file?"), document()),
        ])
      );

      expect(prepared.messages).toHaveLength(5);
    });

    it("accepts the attachment on a user message that mixes results, text and the file", () => {
      const prepared = expectSuccess(
        withTools([
          user(text("first")),
          assistant(toolUse("a")),
          user(toolResult("a"), text("now this"), document()),
        ])
      );

      expect(prepared.messages[2]!.content.map((block) => block.type)).toEqual([
        "tool_result",
        "text",
        "document",
      ]);
    });

    it("refuses the attachment on the original message once a later user message has text", () => {
      const failure = expectFailure(
        withTools([
          user(text("what is in this?"), document()),
          assistant(toolUse("a")),
          user(toolResult("a"), text("answer now")),
        ])
      );

      expect(failure.code).toBe("validation");
      expect(failure.message).toContain("messages[0].content[1]");
      expect(failure.message).toContain("newest");
    });

    it("refuses the attachment on a message that holds only tool results", () => {
      const failure = expectFailure(
        withTools([user(text("first")), assistant(toolUse("a")), user(toolResult("a"), document())])
      );

      expect(failure.code).toBe("validation");
    });

    it("refuses the attachment on an older message", () => {
      const failure = expectFailure(
        withTools([
          user(text("older"), document()),
          assistant(text("answer")),
          user(text("newer")),
          assistant(toolUse("a")),
          user(toolResult("a")),
        ])
      );

      expect(failure.code).toBe("validation");
      expect(failure.message).toContain("messages[0].content[1]");
    });

    it("keeps the one-media-block and text-block rules", () => {
      const twoFiles = expectFailure(
        withTools([user(text("two"), document(), document())])
      );
      expect(twoFiles.message).toContain("at most one");

      const noText = expectFailure(
        withTools([user(document()), assistant(toolUse("a")), user(toolResult("a"))])
      );
      expect(noText.code).toBe("validation");
    });
  });

});

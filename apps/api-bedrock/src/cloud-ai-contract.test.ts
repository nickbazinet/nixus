import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

import type {
  CloudAiContent,
  CloudAiDocumentFormat,
  CloudAiErrorResponse,
  CloudAiFrame,
  CloudAiInvokeRequest,
  CloudAiStatusResponse,
} from "@nixus/shared";

import { validateInvokeRequest } from "./lib/validation.ts";

describe("@nixus/api-bedrock consumption of the shared cloud-AI contract", () => {
  it("compiles an invoke-request fixture against the root shared type export", () => {
    const request: CloudAiInvokeRequest = {
      operation: "statement_import",
      system: "Extract transactions from the attached statement.",
      messages: [
        {
          role: "user",
          content: [
            { type: "text", text: "Categorize these transactions." },
            { type: "document", format: "pdf", data_base64: "ZG9jLXBkZg==" },
          ],
        },
      ],
      client_request_id: "9f8b1e0c-77a2-4f4e-8a1d-1c9f5b3e2d10",
    };

    const contentTypes = request.messages.flatMap((message) =>
      message.content.map((content: CloudAiContent) => content.type)
    );

    expect(request.operation).toBe("statement_import");
    expect(contentTypes).toEqual(["text", "document"]);
    expect(request.client_request_id).toBe(
      "9f8b1e0c-77a2-4f4e-8a1d-1c9f5b3e2d10"
    );
  });

  /* The chat-attachment shape the desktop now sends: media on the newest user turn, with
   * a non-pdf format, both of which the contract had to widen to permit. */
  it("compiles a chat request carrying one attachment on the newest user turn", () => {
    const request: CloudAiInvokeRequest = {
      operation: "chat",
      system: "You are a budgeting assistant.",
      messages: [
        { role: "user", content: [{ type: "text", text: "How is my budget?" }] },
        { role: "assistant", content: [{ type: "text", text: "It looks fine." }] },
        {
          role: "user",
          content: [
            { type: "text", text: "What is in this file?" },
            { type: "document", format: "csv", data_base64: "ZG9jLWNzdg==" },
          ],
        },
      ],
      client_request_id: "9f8b1e0c-77a2-4f4e-8a1d-1c9f5b3e2d10",
    };

    const formats: readonly CloudAiDocumentFormat[] = [
      "pdf",
      "csv",
      "txt",
      "xls",
      "xlsx",
    ];

    expect(request.messages[2]!.content).toHaveLength(2);
    expect(formats).toContain("csv");
  });

  it("compiles a chat request whose system prompt is cache-flagged blocks", () => {
    const request: CloudAiInvokeRequest = {
      operation: "chat",
      system: [
        { type: "text", text: "stable", cache: true },
        { type: "text", text: "volatile", cache: true },
      ],
      messages: [{ role: "user", content: [{ type: "text", text: "Hi" }] }],
      client_request_id: "9f8b1e0c-77a2-4f4e-8a1d-1c9f5b3e2d10",
    };

    expect(Array.isArray(request.system)).toBe(true);
    expect(Object.keys(request).sort()).toEqual([
      "client_request_id",
      "messages",
      "operation",
      "system",
    ]);
  });

  it("compiles status, frame, and pre-output error fixtures against the same root export", () => {
    const status: CloudAiStatusResponse = {
      premium: false,
      monthly_request_limit: 0,
      charged_count: 0,
      period: "2026-08",
    };
    const frames: readonly CloudAiFrame[] = [
      { type: "meta", operation: "chat", request_id: "req-1" },
      { type: "delta", text: "hello" },
      {
        type: "end",
        stop_reason: "max_tokens",
        input_tokens: 10,
        output_tokens: 20,
        cache_read_input_tokens: 0,
        cache_write_input_tokens: 0,
      },
      { type: "error", code: "hosted_unavailable", message: "upstream failed" },
    ];
    const preOutputError: CloudAiErrorResponse = {
      error: {
        code: "quota_exhausted",
        message: "monthly request limit reached",
        request_id: "req-2",
      },
    };

    expect(status.premium).toBe(false);
    expect(frames.map((frame) => frame.type)).toEqual([
      "meta",
      "delta",
      "end",
      "error",
    ]);
    expect(preOutputError.error.code).toBe("quota_exhausted");
  });

  it("compiles a chat request with tools and a tool round trip, and frames for it", () => {
    const request: CloudAiInvokeRequest = {
      operation: "chat",
      system: "You are a budgeting assistant.",
      messages: [
        { role: "user", content: [{ type: "text", text: "Compare my months." }] },
        {
          role: "assistant",
          content: [
            { type: "tool_use", tool_use_id: "tooluse_1", name: "query_expenses", input: {} },
          ],
        },
        {
          role: "user",
          content: [
            { type: "tool_result", tool_use_id: "tooluse_1", status: "success", text: "12 rows" },
          ],
        },
      ],
      client_request_id: "9f8b1e0c-77a2-4f4e-8a1d-1c9f5b3e2d10",
      tools: [
        { name: "query_expenses", description: "Lists expenses.", input_schema: { type: "object" } },
      ],
    };
    const frames: readonly CloudAiFrame[] = [
      { type: "tool_use_start", tool_use_id: "tooluse_1", name: "query_expenses" },
      { type: "tool_use", tool_use_id: "tooluse_1", name: "query_expenses", input_json: "{}" },
      {
        type: "end",
        stop_reason: "tool_use",
        input_tokens: 1,
        output_tokens: 1,
        cache_read_input_tokens: 0,
        cache_write_input_tokens: 0,
      },
    ];

    expect(request.tools).toHaveLength(1);
    expect(frames.map((frame) => frame.type)).toEqual(["tool_use_start", "tool_use", "end"]);
  });
});

/*
 * The shared fixtures are what the desktop's Rust tests deserialize too, so the Lambda must
 * accept every request in them: a drift between the two sides fails here.
 */
describe("canonical wire fixtures", () => {
  const FIXTURES = JSON.parse(
    readFileSync(
      fileURLToPath(
        new URL("../../../packages/shared/src/types/cloud-ai.fixtures.json", import.meta.url)
      ),
      "utf8"
    )
  ) as { requests: Record<string, CloudAiInvokeRequest> };

  it("passes every fixture request through validateInvokeRequest", () => {
    const names = Object.keys(FIXTURES.requests);
    expect(names).toEqual([
      "chat_with_tools",
      "chat_tool_round_trip",
      "chat_tool_round_trip_with_attachment",
    ]);

    for (const name of names) {
      const result = validateInvokeRequest(JSON.stringify(FIXTURES.requests[name]));
      if (!result.ok) throw new Error(`${name}: ${result.failure.message}`);
      expect(result.value.operation, name).toBe("chat");
      expect(result.value.tools.length, name).toBeGreaterThan(0);
    }
  });
});

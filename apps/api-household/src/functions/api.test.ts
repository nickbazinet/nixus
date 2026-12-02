import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HOUSEHOLD_BODY_MAX_BYTES } from "@nixus/shared";

import { setDocumentClientForTesting } from "../lib/table.ts";
import { FakeDynamo, throttlingError } from "../lib/testing/fake-dynamo.ts";
import {
  HOUSEHOLD_ID,
  SUB_A,
  SUB_B,
  apiEvent,
  clearHouseholdEnvironment,
  installHouseholdEnvironment,
  memberRecord,
  membershipRecord,
  metaRecord,
} from "../lib/testing/fixtures.ts";
import { ME_ROUTE, ROUTE_KEYS, dispatch } from "./api.ts";

/*
 * The single dispatcher. It owns identity, the body bound, the route table and
 * the one place a failure becomes a status and a body - so every assertion here
 * is about a boundary no handler is allowed to re-decide.
 */

let dynamo: FakeDynamo;

beforeEach(() => {
  installHouseholdEnvironment();
  dynamo = new FakeDynamo();
  setDocumentClientForTesting(dynamo.asDocumentClient());
  // The dispatcher logs every request; the lines themselves are asserted in
  // src/no-personal-data.test.ts and src/lib/logging.test.ts.
  vi.spyOn(console, "log").mockImplementation(() => {});
  vi.spyOn(console, "error").mockImplementation(() => {});
});

afterEach(() => {
  setDocumentClientForTesting(undefined);
  clearHouseholdEnvironment();
  vi.restoreAllMocks();
});

async function call(args: {
  readonly route?: string;
  readonly method?: string;
  readonly sub?: string;
  readonly body?: unknown;
  readonly rawBody?: string;
}) {
  const response = await dispatch(
    apiEvent({
      route: args.route ?? ME_ROUTE,
      method: args.method ?? "GET",
      ...(args.sub === undefined ? {} : { sub: args.sub }),
      ...(args.body === undefined ? {} : { body: args.body }),
      ...(args.rawBody === undefined ? {} : { rawBody: args.rawBody }),
    }),
  );
  return {
    status: response.statusCode,
    headers: response.headers ?? {},
    body: JSON.parse(response.body as string) as Record<string, unknown>,
  };
}

describe("GET /me answers the acceptance criterion", () => {
  /* Story 36.3: a valid token for a user in no household gets exactly this, with
   * HTTP 200. */
  it("returns membership null and an empty invite list with HTTP 200", async () => {
    const response = await call({ sub: SUB_A });

    expect(response.status).toBe(200);
    expect(response.body).toEqual({ membership: null, pending_invites: [] });
    expect(response.headers["Content-Type"]).toBe("application/json");
  });

  it("returns a member's own membership", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex" }))
      .seed(
        memberRecord({
          memberSub: SUB_B,
          displayName: "Sam",
          joinedAt: "2026-12-02T09:00:00.000Z",
        }),
      );

    const response = await call({ sub: SUB_A });
    expect(response.status).toBe(200);
    expect(response.body).toMatchObject({
      membership: { member_sub: SUB_A },
      pending_invites: [],
    });
  });

  /* Resolving pending invites needs AdminGetUser and the invite HMAC key, which
   * are Story 36.4's criteria - so the member is declared and empty rather than
   * absent, and a client written against the contract needs no change when 36.4
   * fills it in. */
  it("always carries pending_invites, empty in this build", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex" }));

    expect((await call({ sub: SUB_A })).body.pending_invites).toEqual([]);
  });
});

describe("every route needs an identity", () => {
  /* This service publishes NO unauthenticated route, so there is no exception
   * list to keep in step with the template. */
  it("serves exactly one route in this build", () => {
    expect([...ROUTE_KEYS]).toEqual(["GET /me"]);
  });

  /* The claim must look like a `sub` BEFORE a key is composed from it, and an
   * unusable claim is never echoed - not in the body, not in the logs. */
  it("refuses a request with no authorizer at all", async () => {
    const response = await call({});

    expect(response.status).toBe(401);
    expect(response.body).not.toHaveProperty("error");
    expect(Object.keys(response.body).sort()).toEqual([
      "message",
      "request_id",
    ]);
    expect(dynamo.sent).toHaveLength(0);
  });

  it("refuses a claim that is not uuid-shaped without echoing it", async () => {
    const response = await call({ sub: "../../etc/passwd" });

    expect(response.status).toBe(401);
    expect(JSON.stringify(response.body)).not.toContain("etc/passwd");
    expect(dynamo.sent).toHaveLength(0);
  });
});

describe("a failure the closed union cannot name carries no code", () => {
  /* HOUSEHOLD_GATEWAY_RESPONSES maps these to `code: null`, so the Lambda's own
   * version of them must not invent one either: a client reads the status and
   * reports it through the transport or auth path it already has. */
  it("answers an undeclared route 404 with no envelope", async () => {
    const response = await call({ route: "/not-a-route", sub: SUB_A });

    expect(response.status).toBe(404);
    expect(response.body).not.toHaveProperty("error");
  });

  it("answers an unexpected storage failure 503 with no envelope", async () => {
    dynamo.queueError(new Error("boom"));

    const response = await call({ sub: SUB_A });
    expect(response.status).toBe(503);
    expect(response.body).not.toHaveProperty("error");
  });

  /* Storage throttling is the ONE storage failure the union names, because it is
   * also the only code the contract declares recoverable. */
  it("answers storage throttling 429 with the rate_limited envelope", async () => {
    dynamo.queueError(throttlingError());

    const response = await call({ sub: SUB_A });
    expect(response.status).toBe(429);
    expect(response.body).toMatchObject({
      error: { code: "rate_limited", request_id: "req-test" },
    });
  });

  /* A stated refusal DOES carry the envelope, so the two shapes are visibly
   * different on the wire rather than only in the code. */
  it("answers a stated refusal with the contract's envelope", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: "Alex",
          status: "removed",
          removedAt: "2026-12-05T09:00:00.000Z",
          removalReason: "lapsed",
        }),
      );

    const response = await call({ sub: SUB_A });
    expect(response.status).toBe(403);
    expect(response.body).toEqual({
      error: {
        code: "not_member",
        message: "You are not a member of this household.",
        request_id: "req-test",
      },
    });
  });
});

describe("the request body is bounded before a handler runs", () => {
  /* Checked on BYTES, not characters: a body of multi-byte characters is larger
   * than its length suggests. Refused before any storage read, so an oversize
   * body cannot cost a query. */
  it("refuses a body over the contract's ceiling, before reading storage", async () => {
    const response = await call({
      sub: SUB_A,
      rawBody: "é".repeat(HOUSEHOLD_BODY_MAX_BYTES),
    });

    expect(response.status).toBe(413);
    expect(response.body).not.toHaveProperty("error");
    expect(dynamo.sent).toHaveLength(0);
  });

  it("accepts a body at exactly the ceiling", async () => {
    const response = await call({
      sub: SUB_A,
      rawBody: "a".repeat(HOUSEHOLD_BODY_MAX_BYTES),
    });

    expect(response.status).toBe(200);
  });
});

describe("the response is always JSON", () => {
  it("names the content type on a success and on a refusal", async () => {
    expect((await call({ sub: SUB_A })).headers["Content-Type"]).toBe(
      "application/json",
    );
    expect((await call({})).headers["Content-Type"]).toBe("application/json");
  });

  it("never echoes a household id a caller did not already have", async () => {
    const response = await call({ sub: SUB_B });

    expect(response.status).toBe(200);
    expect(JSON.stringify(response.body)).not.toContain(HOUSEHOLD_ID);
  });
});

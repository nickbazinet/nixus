import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  HOUSEHOLD_ANOMALIES,
  logHouseholdAnomaly,
  logRequest,
  logUnhandled,
  type RequestLogFields,
} from "./logging.ts";

/*
 * HD-12's allow-list serializer. The type system refuses a forbidden field at
 * compile time; this file is the runtime half - it hands the serializer a payload
 * carrying every forbidden field through a cast and asserts the emitted line
 * contains none of them, which is what would still hold if a future caller found
 * a way around the types.
 */

const LEAKS = {
  email: "zyxwvut@example.com",
  email_hmac: "f".repeat(64),
  display_name: "Qqwerpy",
  household_name: "Squillionaire Manor",
  name: "Squillionaire Manor",
  invite_id: "33333333-4444-4555-8666-777777777777",
  key: "hh/0f0e0d0c-0b0a-4908-8706-050403020100/members/abc/shared",
  object_key: "hh/abc/inbox/def/1",
  prefix: "hh/abc/",
  bucket: "nixus-sync-000000000000-us-east-1",
  hmac_key: "super-secret-hmac-key",
  access_key_id: "ASIAZZZZZZZZZZZZZZZZ",
  secret_access_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
  session_token: "FwoGZXIvYXdzEBYaDBBBBBBBBBBB",
  token: "eyJhbGciOiJSUzI1NiJ9.payload.signature",
  authorization: "Bearer eyJhbGciOiJSUzI1NiJ9",
  cookie: "session=abc",
  body: '{"display_name":"Qqwerpy"}',
} as const;

let captured: string[];

beforeEach(() => {
  captured = [];
  const capture = (...args: unknown[]) => {
    captured.push(args.map((arg) => String(arg)).join(" "));
  };
  vi.spyOn(console, "log").mockImplementation(capture);
  vi.spyOn(console, "error").mockImplementation(capture);
});

afterEach(() => {
  vi.restoreAllMocks();
});

const ALLOWED: RequestLogFields = {
  request_id: "req-1",
  route: "/me",
  method: "GET",
  status: 200,
  latency_ms: 7,
  sub: "11111111-2222-4333-8444-555555555555",
};

const HOUSEHOLD_ID = "0f0e0d0c-0b0a-4908-8706-050403020100";

describe("only the allow-listed fields are emitted", () => {
  it("emits exactly the eight members, in a fixed shape", () => {
    logRequest(ALLOWED);

    expect(captured).toHaveLength(1);
    const line = JSON.parse(captured[0] as string) as Record<string, unknown>;
    expect(Object.keys(line).sort()).toEqual([
      "error_code",
      "event",
      "latency_ms",
      "method",
      "request_id",
      "route",
      "status",
      "sub",
    ]);
    expect(line.event).toBe("household_request");
    expect(line.sub).toBe(ALLOWED.sub);
    expect(line.error_code).toBeNull();
  });

  /* HD-12 permits the `hid`, but a request line is emitted for EVERY call - so
   * carrying it there would publish "this person belongs to this household" on
   * every read, for every member, for 14 days. The anomaly line carries it
   * instead, which is emitted only when this service contradicts itself. */
  it("carries no household id on a request line", () => {
    logRequest({ ...ALLOWED, household_id: HOUSEHOLD_ID } as never);

    expect(captured.join("\n")).not.toContain(HOUSEHOLD_ID);
    expect(captured.join("\n")).not.toContain("household_id");
  });

  /* Constructed member by member, never a spread: a spread is how an extra member
   * arrives in CloudWatch. The cast is the point of the test - a caller cannot
   * write this, and if one ever could, the line would still be clean. */
  it("drops every forbidden member handed to it anyway", () => {
    logRequest({ ...ALLOWED, ...LEAKS } as unknown as RequestLogFields);

    const line = captured.join("\n");
    for (const [field, value] of Object.entries(LEAKS)) {
      expect(line, `${field} leaked`).not.toContain(value);
      expect(line, `${field} named`).not.toContain(`"${field}"`);
    }
  });

  it("writes a 5xx to console.error and everything else to console.log", () => {
    const toError = vi.spyOn(console, "error");
    const toLog = vi.spyOn(console, "log");

    logRequest({ ...ALLOWED, status: 503 });
    logRequest({ ...ALLOWED, status: 403 });

    expect(toError).toHaveBeenCalledTimes(1);
    expect(toLog).toHaveBeenCalledTimes(1);
  });

  it("logs no subject when the identity was rejected", () => {
    logRequest({ ...ALLOWED, sub: undefined, status: 401 });

    const line = JSON.parse(captured[0] as string) as Record<string, unknown>;
    expect(line.sub).toBeNull();
  });
});

describe("an unhandled throw is recorded as a class name only", () => {
  /* An exception message can carry an email address, a household name, or a
   * composed object key. */
  it("keeps the message, the stack and the cause out of the log", () => {
    logUnhandled(
      "req-2",
      new TypeError(`cannot read HOUSEHOLD#abc for ${LEAKS.email}`),
    );

    const line = captured.join("\n");
    expect(line).toContain("household_unhandled_error");
    expect(line).toContain("TypeError");
    expect(line).not.toContain(LEAKS.email);
    expect(line).not.toContain("HOUSEHOLD#");
    expect(line).not.toContain("cannot read");
  });

  it("names a non-Error throw without serialising it", () => {
    logUnhandled("req-3", { email: LEAKS.email });

    expect(captured.join("\n")).not.toContain(LEAKS.email);
    expect(captured.join("\n")).toContain("unknown");
  });
});

describe("an anomaly is a closed name, never free text", () => {
  it("emits the name, the request id, the sub and the household id", () => {
    logHouseholdAnomaly({
      request_id: "req-4",
      anomaly: "dangling_membership",
      sub: ALLOWED.sub,
      household_id: HOUSEHOLD_ID,
    });

    const line = JSON.parse(captured[0] as string) as Record<string, unknown>;
    expect(Object.keys(line).sort()).toEqual([
      "anomaly",
      "event",
      "household_id",
      "request_id",
      "sub",
    ]);
    expect(line.anomaly).toBe("dangling_membership");
  });

  it("keeps the vocabulary closed, so no caller can log free text", () => {
    expect([...HOUSEHOLD_ANOMALIES]).toEqual([
      "dangling_membership",
      "malformed_record",
      "invite_lookup_unavailable",
      // Story 37.1: a removal that committed but whose object cleanup did not
      // finish. The only anomaly that is not a contradiction OR an outage.
      "member_objects_not_deleted",
      // Story 37.5: a delivery the lifecycle rule's pattern let through but the
      // handler does not dispatch on, and a member row the lifecycle cannot act
      // on. Both are acknowledged rather than retried or acted on blindly.
      "lifecycle_event_unrecognized",
      "lifecycle_member_unreadable",
    ]);
  });

  it("drops a forbidden member handed to it anyway", () => {
    logHouseholdAnomaly({
      request_id: "req-5",
      anomaly: "malformed_record",
      ...LEAKS,
    } as never);

    for (const value of Object.values(LEAKS)) {
      expect(captured.join("\n")).not.toContain(value);
    }
  });
});

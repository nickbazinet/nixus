import { describe, expect, it } from "vitest";
import {
  HOUSEHOLD_CLIENT_ONLY_ERROR_CODES,
  HOUSEHOLD_ERROR_CODES,
  HOUSEHOLD_ERROR_HTTP_STATUS,
  HOUSEHOLD_RECOVERABLE_ERROR_CODES,
} from "@nixus/shared";

import {
  HOUSEHOLD_UNSTATED_FAILURES,
  HouseholdFailureError,
  STATED_MESSAGES,
  UNSTATED_MESSAGES,
  errorBodyFor,
  fail,
  failUnstated,
  failureFromUnknown,
  isStated,
  messageFor,
  statusFor,
} from "./errors.ts";
import { throttlingError } from "./testing/fake-dynamo.ts";

/*
 * HD-12's two refusal shapes. The point of the second one is that this service
 * never squeezes a failure the closed union cannot name into a code that claims
 * something specific about a household or a plan.
 */

describe("the stated vocabulary is exactly the contract's service half", () => {
  it("has a message for every service code and for nothing else", () => {
    const expected = HOUSEHOLD_ERROR_CODES.filter(
      (code) =>
        !(HOUSEHOLD_CLIENT_ONLY_ERROR_CODES as readonly string[]).includes(code),
    );

    expect(Object.keys(STATED_MESSAGES).sort()).toEqual([...expected].sort());
  });

  /* The two client-only codes describe a refusal the DESKTOP makes before any
   * request (FR-3, FR-4). `fail` is typed to the service half, so naming one here
   * is a compile error rather than a confusing response - this asserts the
   * runtime half of the same guarantee. */
  it("cannot state a client-only code", () => {
    for (const code of HOUSEHOLD_CLIENT_ONLY_ERROR_CODES) {
      expect(Object.keys(STATED_MESSAGES)).not.toContain(code);
    }
  });

  it("takes every status from the contract, never from here", () => {
    for (const [code, status] of Object.entries(HOUSEHOLD_ERROR_HTTP_STATUS)) {
      expect(statusFor({ code } as never)).toBe(status);
    }
    // premium_required is 403 and never 401, so no client reads a plan
    // limitation as an expired session.
    expect(statusFor({ code: "premium_required" })).toBe(403);
    // The invite existed, which is what lets the UI say "that expired".
    expect(statusFor({ code: "invite_expired" })).toBe(410);
  });

  it("names no submitted value, email, display name or household name", () => {
    for (const message of [
      ...Object.values(STATED_MESSAGES),
      ...Object.values(UNSTATED_MESSAGES),
    ]) {
      expect(message).toMatch(/^[A-Z][A-Za-z ,'-]*\.$/);
    }
  });
});

describe("a stated failure carries the envelope, an unstated one carries none", () => {
  it("wraps a stated code in the contract's error envelope", () => {
    expect(errorBodyFor({ code: "not_member" }, "req-1")).toEqual({
      error: {
        code: "not_member",
        message: STATED_MESSAGES.not_member,
        request_id: "req-1",
      },
    });
  });

  /* The load-bearing half: HOUSEHOLD_GATEWAY_RESPONSES maps every failure the
   * union cannot name to `code: null`, so the service's own version of those
   * failures must not invent one either. A body with no `error` member is what
   * tells a client "report this through your transport or auth path". */
  it("gives an unstated failure a message and no code at all", () => {
    for (const reason of Object.keys(HOUSEHOLD_UNSTATED_FAILURES)) {
      const body = errorBodyFor({ reason } as never, "req-2");

      expect(body).not.toHaveProperty("error");
      expect(Object.keys(body).sort()).toEqual(["message", "request_id"]);
      expect(JSON.stringify(body)).not.toContain('"code"');
    }
  });

  it("answers each unstated reason with its own status", () => {
    expect(statusFor({ reason: "unauthorized" })).toBe(401);
    expect(statusFor({ reason: "malformed_request" })).toBe(400);
    expect(statusFor({ reason: "unknown_route" })).toBe(404);
    expect(statusFor({ reason: "request_too_large" })).toBe(413);
    expect(statusFor({ reason: "unavailable" })).toBe(503);
  });
});

describe("failures travel as a throw and are classified once", () => {
  it("carries a stated code out of the layer that detected it", () => {
    try {
      fail("household_full");
      expect.unreachable();
    } catch (error) {
      expect(error).toBeInstanceOf(HouseholdFailureError);
      const failure = (error as HouseholdFailureError).failure;
      expect(isStated(failure)).toBe(true);
      expect(messageFor(failure)).toBe(STATED_MESSAGES.household_full);
    }
  });

  it("carries an unstated reason the same way", () => {
    try {
      failUnstated("unknown_route");
      expect.unreachable();
    } catch (error) {
      expect((error as HouseholdFailureError).failure).toEqual({
        reason: "unknown_route",
      });
    }
  });

  /* Storage throttling is the one failure a client should retry, and it is also
   * the only recoverable code the contract declares - so it keeps its envelope
   * instead of degrading to an unstated 503 a client would never retry. */
  it("classifies storage throttling as the contract's one recoverable code", () => {
    expect(failureFromUnknown(throttlingError())).toEqual({
      code: "rate_limited",
    });
    expect(HOUSEHOLD_RECOVERABLE_ERROR_CODES).toEqual(["rate_limited"]);
  });

  /* An exception message can carry an email address, a household name or a
   * composed key, so nothing of the underlying error reaches the wire. */
  it("degrades anything else to an unstated unavailable, keeping no detail", () => {
    const failure = failureFromUnknown(
      new Error("cannot read HOUSEHOLD#abc for alice@example.com"),
    );

    expect(failure).toEqual({ reason: "unavailable" });
    const body = JSON.stringify(errorBodyFor(failure, "req-3"));
    expect(body).not.toContain("alice@example.com");
    expect(body).not.toContain("HOUSEHOLD#");
  });

  it("passes an already-classified failure through unchanged", () => {
    const original = new HouseholdFailureError({ code: "invite_expired" });
    expect(failureFromUnknown(original)).toBe(original.failure);
  });
});

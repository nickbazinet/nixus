import { describe, expect, it } from "vitest";
import {
  HOUSEHOLD_NAME_MAX_LENGTH,
  MEMBER_DISPLAY_NAME_MAX_LENGTH,
} from "@nixus/shared";

import {
  INVITE_EMAIL_MAX_LENGTH,
  parseAcceptInviteBody,
  parseCreateHouseholdBody,
  parseCreateInviteBody,
  parseJsonBody,
  parseRenameHouseholdBody,
} from "./body.ts";
import { HouseholdFailureError, isStated } from "./errors.ts";

/*
 * The request-body boundary. Everything it refuses is an UNSTATED
 * `malformed_request` carrying no envelope (HD-12): the closed error union has no
 * member for "your JSON was wrong", and inventing one would tell a user something
 * specific and false about their household.
 */

function failureOf(call: () => unknown) {
  try {
    call();
  } catch (error) {
    expect(error).toBeInstanceOf(HouseholdFailureError);
    const failure = (error as HouseholdFailureError).failure;
    expect(isStated(failure)).toBe(false);
    return failure;
  }
  throw new Error("the call did not fail");
}

describe("a body this cannot read is malformed, never a household refusal", () => {
  it.each([
    ["no body", null],
    ["an empty string", ""],
    ["whitespace", "   "],
    ["not JSON", "{"],
    ["a JSON array", "[]"],
    ["a JSON null", "null"],
    ["a JSON string", '"name"'],
    ["a JSON number", "7"],
  ])("refuses %s", (_label, raw) => {
    expect(failureOf(() => parseJsonBody(raw))).toEqual({
      reason: "malformed_request",
    });
  });

  it("accepts an object", () => {
    expect(parseJsonBody('{"name":"Our home"}')).toEqual({
      name: "Our home",
    });
  });
});

describe("the field bounds come from the shared contract", () => {
  it("accepts a name and display name at exactly the ceiling", () => {
    const body = parseCreateHouseholdBody(
      JSON.stringify({
        name: "x".repeat(HOUSEHOLD_NAME_MAX_LENGTH),
        display_name: "y".repeat(MEMBER_DISPLAY_NAME_MAX_LENGTH),
      }),
    );

    expect(body.name).toHaveLength(HOUSEHOLD_NAME_MAX_LENGTH);
    expect(body.displayName).toHaveLength(MEMBER_DISPLAY_NAME_MAX_LENGTH);
  });

  /* Trimmed BEFORE the emptiness check, so `"   "` is a missing name rather than
   * a household called three spaces - and before the length check, so trailing
   * whitespace cannot push a legal name over the bound. */
  it("trims before both the emptiness and the length check", () => {
    expect(
      parseCreateHouseholdBody(
        JSON.stringify({
          name: `  ${"x".repeat(HOUSEHOLD_NAME_MAX_LENGTH)}  `,
          display_name: " Alex ",
        }),
      ),
    ).toEqual({
      name: "x".repeat(HOUSEHOLD_NAME_MAX_LENGTH),
      displayName: "Alex",
    });
  });

  it("refuses one character over either ceiling", () => {
    expect(
      failureOf(() =>
        parseCreateHouseholdBody(
          JSON.stringify({
            name: "x".repeat(HOUSEHOLD_NAME_MAX_LENGTH + 1),
            display_name: "Alex",
          }),
        ),
      ),
    ).toEqual({ reason: "malformed_request" });
    expect(
      failureOf(() =>
        parseAcceptInviteBody(
          JSON.stringify({
            display_name: "x".repeat(MEMBER_DISPLAY_NAME_MAX_LENGTH + 1),
          }),
        ),
      ),
    ).toEqual({ reason: "malformed_request" });
  });

  it("reads the rename body's one field", () => {
    expect(parseRenameHouseholdBody('{"name":" Our home "}')).toEqual({
      name: "Our home",
    });
  });
});

describe("the email check is a shape check, not a validity oracle", () => {
  it.each([
    "partner@example.com",
    "first.last+nixus@sub.example.co.uk",
    "p@e",
    // A unicode local part is a real address, and refusing it would be
    // indistinguishable from "that address has no account" (FR-7).
    "münchner@example.de",
  ])("accepts %s", (email) => {
    expect(parseCreateInviteBody(JSON.stringify({ email })).email).toBe(email);
  });

  it.each([
    ["no @", "partner.example.com"],
    ["two @", "a@b@c"],
    ["a space", "part ner@example.com"],
    ["an empty local part", "@example.com"],
    ["an empty domain", "partner@"],
    ["only whitespace", "   "],
    ["a number", 7],
    ["missing", undefined],
  ])("refuses %s", (_label, email) => {
    expect(
      failureOf(() => parseCreateInviteBody(JSON.stringify({ email }))),
    ).toEqual({ reason: "malformed_request" });
  });

  /* RFC 5321's maximum. The bound exists so a value that could not possibly be an
   * address is not hashed and stored as if it were one. */
  it("accepts the longest address RFC 5321 carries and refuses one longer", () => {
    const local = "a".repeat(INVITE_EMAIL_MAX_LENGTH - "@example.com".length);

    expect(
      parseCreateInviteBody(
        JSON.stringify({ email: `${local}@example.com` }),
      ).email,
    ).toHaveLength(INVITE_EMAIL_MAX_LENGTH);
    expect(
      failureOf(() =>
        parseCreateInviteBody(
          JSON.stringify({ email: `${local}x@example.com` }),
        ),
      ),
    ).toEqual({ reason: "malformed_request" });
  });

  /* Normalisation is `lib/invite-email.ts`'s job; this boundary only trims, so
   * the case the user typed still reaches the hasher that lowercases it. */
  it("trims but does not lowercase", () => {
    expect(
      parseCreateInviteBody(JSON.stringify({ email: " Partner@Example.com " }))
        .email,
    ).toBe("Partner@Example.com");
  });
});

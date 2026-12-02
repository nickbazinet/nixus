import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { handleMe } from "../handlers/me.ts";
import {
  hashInviteEmail,
  resetInviteEmailKeyForTesting,
} from "./invite-email.ts";
import type { FakeCognito, FakeSsm } from "./testing/fake-aws.ts";
import type { FakeDynamo } from "./testing/fake-dynamo.ts";
import { throttlingError } from "./testing/fake-dynamo.ts";
import { installHousehold, teardownHousehold } from "./testing/harness.ts";
import {
  HOUSEHOLD_ID,
  INVITE_ID,
  OTHER_HOUSEHOLD_ID,
  OTHER_INVITE_ID,
  SUB_A,
  SUB_B,
  SUB_C,
  TEST_INVITE_EXPIRES_AT,
  TEST_NOW_MS,
  TEST_USER_POOL_ID,
  entitlementRecord,
  inviteRecord,
  inviteePointerRecord,
  memberRecord,
  membershipRecord,
  metaRecord,
} from "./testing/fixtures.ts";

/*
 * `GET /me`'s pending-invite half (FR-6): "which households have invited ME",
 * resolved from the VERIFIED email by HMAC and from nothing a client supplied.
 */

const INVITEE_EMAIL = "invitee@example.com";

let dynamo: FakeDynamo;
let cognito: FakeCognito;
let ssm: FakeSsm;
let logs: string[];

beforeEach(() => {
  ({ dynamo, cognito, ssm, logs } = installHousehold());
});

afterEach(() => {
  teardownHousehold();
});

async function seedInvite(args: {
  readonly email?: string;
  readonly inviteId?: string;
  readonly householdId?: string;
  readonly expiresAt?: number;
  readonly householdName?: string;
} = {}): Promise<string> {
  const hmac = await hashInviteEmail(args.email ?? INVITEE_EMAIL);
  const householdId = args.householdId ?? HOUSEHOLD_ID;

  dynamo
    .seed(
      args.householdName === undefined && householdId === HOUSEHOLD_ID
        ? metaRecord()
        : {
            ...metaRecord(),
            pk: `HOUSEHOLD#${householdId}`,
            household_id: householdId,
            name: args.householdName ?? "The Smiths",
          },
    )
    .seed(
      memberRecord({ memberSub: SUB_A, displayName: "Alex", householdId }),
    )
    .seed(
      inviteRecord({
        inviteeEmailHmac: hmac,
        inviteId: args.inviteId,
        householdId,
        expiresAt: args.expiresAt,
      }),
    )
    .seed(
      inviteePointerRecord({
        inviteeEmailHmac: hmac,
        inviteId: args.inviteId,
        householdId,
        expiresAt: args.expiresAt,
      }),
    );
  return hmac;
}

async function me(sub = SUB_B) {
  return handleMe({ sub, requestId: "req-test" });
}

describe("an invitee signed in sees their pending invites", () => {
  it("finds them by HMAC of the verified email, with both names resolved", async () => {
    await seedInvite();
    cognito.withVerifiedEmail(SUB_B, INVITEE_EMAIL);

    const result = await me();

    expect(result.membership).toBeNull();
    expect(result.pending_invites).toEqual([
      {
        invite_id: INVITE_ID,
        household_id: HOUSEHOLD_ID,
        household_name: "The Smiths",
        inviter_display_name: "Alex",
        // No address is stored, so there is none to return (NFR-5).
        email: null,
        created_at: "2026-12-02T09:00:00.000Z",
        expires_at: new Date(TEST_INVITE_EXPIRES_AT * 1000).toISOString(),
      },
    ]);
  });

  it("asks Cognito for the caller's own sub, on the configured pool", async () => {
    await seedInvite();
    cognito.withVerifiedEmail(SUB_B, INVITEE_EMAIL);

    await me();

    expect(cognito.calls).toHaveLength(1);
    expect(cognito.calls[0]!.name).toBe("AdminGetUserCommand");
    expect(cognito.calls[0]!.input).toEqual({
      UserPoolId: TEST_USER_POOL_ID,
      Username: SUB_B,
    });
  });

  /* The address a provider gave us is normalised the same way the inviter's
   * typing was, or the two would hash differently and the invite would be
   * invisible. */
  it("matches an invite created from a differently-cased address", async () => {
    await seedInvite({ email: "Invitee@Example.com" });
    cognito.withVerifiedEmail(SUB_B, "  INVITEE@EXAMPLE.COM ");

    expect((await me()).pending_invites).toHaveLength(1);
  });

  /* The names come from the household's CURRENT records, never from a copy taken
   * at invite time - so a renamed household shows its new name. */
  it("shows the household's current name after a rename", async () => {
    await seedInvite();
    dynamo.seed(metaRecord({ name: "The Smith-Joneses" }));
    cognito.withVerifiedEmail(SUB_B, INVITEE_EMAIL);

    expect((await me()).pending_invites[0]!.household_name).toBe(
      "The Smith-Joneses",
    );
  });

  it("lists invites from two households, soonest expiry first", async () => {
    await seedInvite({ expiresAt: TEST_INVITE_EXPIRES_AT });
    await seedInvite({
      householdId: OTHER_HOUSEHOLD_ID,
      inviteId: OTHER_INVITE_ID,
      householdName: "The Joneses",
      expiresAt: TEST_INVITE_EXPIRES_AT - 1000,
    });
    cognito.withVerifiedEmail(SUB_B, INVITEE_EMAIL);

    expect(
      (await me()).pending_invites.map((invite) => invite.household_name),
    ).toEqual(["The Joneses", "The Smiths"]);
  });
});

describe("an invite that cannot be acted on is not listed", () => {
  it("omits an expired invite", async () => {
    await seedInvite({ expiresAt: Math.floor(TEST_NOW_MS / 1000) - 1 });
    cognito.withVerifiedEmail(SUB_B, INVITEE_EMAIL);

    expect((await me()).pending_invites).toEqual([]);
  });

  /* An archived household issues no further membership (HD-9). */
  it("omits an invite from an archived household", async () => {
    await seedInvite();
    dynamo.seed(metaRecord({ status: "archived" }));
    cognito.withVerifiedEmail(SUB_B, INVITEE_EMAIL);

    expect((await me()).pending_invites).toEqual([]);
  });

  /* The index and the authoritative record have INDEPENDENT TTLs, so one without
   * the other is an ordinary half-reclaimed pair - dropped from the list rather
   * than failing the whole answer. */
  it("omits an invite whose authoritative record is already reclaimed", async () => {
    const hmac = await hashInviteEmail(INVITEE_EMAIL);
    dynamo
      .seed(metaRecord())
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex" }))
      .seed(inviteePointerRecord({ inviteeEmailHmac: hmac }));
    cognito.withVerifiedEmail(SUB_B, INVITEE_EMAIL);

    const result = await me();
    expect(result.pending_invites).toEqual([]);
    expect(result.membership).toBeNull();
  });

  it("omits an invite whose inviter has left the household", async () => {
    const hmac = await hashInviteEmail(INVITEE_EMAIL);
    dynamo
      .seed(metaRecord())
      .seed(memberRecord({ memberSub: SUB_C, displayName: "Casey" }))
      .seed(inviteRecord({ inviteeEmailHmac: hmac, inviterSub: SUB_A }))
      .seed(inviteePointerRecord({ inviteeEmailHmac: hmac }));
    cognito.withVerifiedEmail(SUB_B, INVITEE_EMAIL);

    expect((await me()).pending_invites).toEqual([]);
  });

  it("lists nothing for an account with no verified address", async () => {
    await seedInvite();
    cognito.withUnverifiedEmail(SUB_B, INVITEE_EMAIL);

    const result = await me();
    expect(result.pending_invites).toEqual([]);
    // An unverified address is not a failure, so no anomaly is recorded.
    expect(logs.join("\n")).not.toContain("household_anomaly");
  });
});

describe("resolution is best-effort, never an outage (NFR-8)", () => {
  /* `GET /me`'s real question is "am I in a household" - the answer the desktop
   * decides whether to make a local copy on (HD-10). A Cognito or Parameter Store
   * failure must not turn into a 503 on that question. */
  it("answers 200 with an empty list when Cognito fails", async () => {
    await seedInvite();
    cognito.failWith(new Error("Cognito is down"));

    const result = await me();

    expect(result).toEqual({ membership: null, pending_invites: [] });
    expect(logs.join("\n")).toContain("invite_lookup_unavailable");
  });

  it("answers 200 with an empty list when the HMAC key cannot be read", async () => {
    await seedInvite();
    cognito.withVerifiedEmail(SUB_B, INVITEE_EMAIL);
    // Seeding hashed an address, which memoised the key; the handler has to read
    // it again for this to be the Parameter Store failure it claims to be.
    resetInviteEmailKeyForTesting();
    ssm.failWith(new Error("AccessDeniedException"));

    const result = await me();

    expect(result).toEqual({ membership: null, pending_invites: [] });
    expect(logs.join("\n")).toContain("invite_lookup_unavailable");
    // The parameter NAME may appear in an error; its VALUE never can.
    expect(logs.join("\n")).not.toContain("AccessDeniedException");
  });

  it("answers 200 with an empty list when the invite query is throttled", async () => {
    await seedInvite();
    cognito.withVerifiedEmail(SUB_B, INVITEE_EMAIL);
    // The membership GetItem succeeds; the invitee-partition Query is throttled.
    dynamo.queuePass().queueError(throttlingError());

    const result = await me();

    expect(result).toEqual({ membership: null, pending_invites: [] });
    expect(logs.join("\n")).toContain("invite_lookup_unavailable");
  });
});

describe("a member's own load resolves no invites", () => {
  /* A member cannot accept an invitation, so resolving one would mean an
   * AdminGetUser and a Parameter Store read on every member's app load for a list
   * no surface can act on. */
  it("skips Cognito and the HMAC key entirely for a member", async () => {
    await seedInvite();
    dynamo
      .seed(entitlementRecord({ sub: SUB_A }))
      .seed(membershipRecord({ sub: SUB_A }));
    cognito.withVerifiedEmail(SUB_A, INVITEE_EMAIL);

    const result = await me(SUB_A);

    expect(result.membership?.member_sub).toBe(SUB_A);
    expect(result.pending_invites).toEqual([]);
    expect(cognito.calls).toEqual([]);
  });
});

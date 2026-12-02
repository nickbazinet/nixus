import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  HOUSEHOLD_INVITE_CREATIONS_PER_USER_PER_DAY,
  HOUSEHOLD_INVITE_TTL_DAYS,
  HOUSEHOLD_MAX_PENDING_INVITES,
  type Invite,
} from "@nixus/shared";

import { HouseholdFailureError } from "../lib/errors.ts";
import { hashInviteEmail } from "../lib/invite-email.ts";
import type { FakeCognito } from "../lib/testing/fake-aws.ts";
import type { FakeDynamo } from "../lib/testing/fake-dynamo.ts";
import {
  installHousehold,
  teardownHousehold,
} from "../lib/testing/harness.ts";
import {
  HOUSEHOLD_ID,
  INVITE_ID,
  OTHER_INVITE_ID,
  SUB_A,
  SUB_B,
  SUB_C,
  TEST_INVITE_EXPIRES_AT,
  TEST_NOW_ISO,
  TEST_NOW_MS,
  entitlementRecord,
  inviteRateRecord,
  inviteRecord,
  inviteePointerRecord,
  memberRecord,
  membershipRecord,
  metaRecord,
} from "../lib/testing/fixtures.ts";
import {
  handleAcceptInvite,
  handleCreateInvite,
  handleDeclineInvite,
  handleRevokeInvite,
} from "./invites.ts";

/*
 * FR-6..FR-9: invite, accept, decline, revoke - and the races the ACs name.
 *
 * The two properties under test that no other spec can reach:
 *
 *   - creating an invite is not an account-existence oracle (FR-7): the response
 *     is identical whether or not the address has an account, and the create path
 *     never asks Cognito anything;
 *   - two concurrent accepts into a household with one free slot leave exactly
 *     one member (the AC's own wording), proved against a fake store that honours
 *     condition expressions and cancels transactions positionally.
 */

const PARTNER_EMAIL = "partner@example.com";

let dynamo: FakeDynamo;
let cognito: FakeCognito;

beforeEach(() => {
  ({ dynamo, cognito } = installHousehold());
});

afterEach(() => {
  teardownHousehold();
});

async function failureOf(call: () => Promise<unknown>) {
  try {
    await call();
  } catch (error) {
    expect(error).toBeInstanceOf(HouseholdFailureError);
    return (error as HouseholdFailureError).failure;
  }
  throw new Error("the call did not fail");
}

/** One member (A), eligible, in an active household with a free slot. */
function seedSingleMemberHousehold(): void {
  dynamo
    .seed(entitlementRecord({ sub: SUB_A }))
    .seed(membershipRecord({ sub: SUB_A }))
    .seed(metaRecord())
    .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex" }));
}

async function invite(email = PARTNER_EMAIL, sub = SUB_A): Promise<Invite> {
  return handleCreateInvite({
    sub,
    requestId: "req-test",
    body: JSON.stringify({ email }),
  });
}

function storedInvites(): Record<string, unknown>[] {
  return dynamo
    .snapshot()
    .filter(
      (item) =>
        String(item.sk).startsWith("INVITE#") &&
        String(item.pk).startsWith("HOUSEHOLD#"),
    );
}

function storedMembers(): Record<string, unknown>[] {
  return dynamo
    .snapshot()
    .filter((item) => String(item.sk).startsWith("MEMBER#"));
}

function storedEvents(): Record<string, unknown>[] {
  return dynamo
    .snapshot()
    .filter((item) => String(item.sk).startsWith("EVENT#"));
}

describe("a member invites by email", () => {
  it("stores both records under the HMAC, with the contract's 7-day TTL", async () => {
    seedSingleMemberHousehold();

    const created = await invite();
    const hmac = await hashInviteEmail(PARTNER_EMAIL);

    expect(dynamo.transactions).toHaveLength(1);
    const household = storedInvites();
    expect(household).toHaveLength(1);
    expect(household[0]!.invitee_email_hmac).toBe(hmac);
    expect(household[0]!.inviter_sub).toBe(SUB_A);
    expect(household[0]!.status).toBe("pending");
    // Epoch SECONDS, because DynamoDB silently ignores a non-numeric TTL.
    expect(household[0]!.expires_at).toBe(TEST_INVITE_EXPIRES_AT);
    expect(typeof household[0]!.expires_at).toBe("number");

    const pointer = dynamo.itemAt({
      pk: `INVITEE#${hmac}`,
      sk: `INVITE#${created.invite_id}`,
    });
    expect(pointer?.household_id).toBe(HOUSEHOLD_ID);
    expect(pointer?.expires_at).toBe(TEST_INVITE_EXPIRES_AT);
  });

  it("returns the contract's Invite, with the expiry as RFC 3339", async () => {
    seedSingleMemberHousehold();

    const created = await invite();

    expect(Object.keys(created).sort()).toEqual([
      "created_at",
      "email",
      "expires_at",
      "household_id",
      "household_name",
      "invite_id",
      "inviter_display_name",
    ]);
    expect(created.household_id).toBe(HOUSEHOLD_ID);
    expect(created.household_name).toBe("The Smiths");
    expect(created.inviter_display_name).toBe("Alex");
    expect(created.created_at).toBe(TEST_NOW_ISO);
    expect(created.expires_at).toBe(
      new Date(
        TEST_NOW_MS + HOUSEHOLD_INVITE_TTL_DAYS * 86_400_000,
      ).toISOString(),
    );
  });

  /* NFR-5 permits "invite email as a keyed hash" and HD-5 says stored and looked
   * up only as an HMAC - so no address is stored, and the contract's nullable
   * `email` is always null from this service. */
  it("stores no address anywhere and returns email as null", async () => {
    seedSingleMemberHousehold();

    const created = await invite();

    expect(created.email).toBeNull();
    expect(JSON.stringify(dynamo.snapshot())).not.toContain("partner");
    expect(JSON.stringify(dynamo.snapshot())).not.toContain("@");
  });

  /* FR-6's normalisation, which is what makes the inviter's typing and the
   * invitee's verified claim hash to the same value. */
  it("normalises the address with lower(trim(email))", async () => {
    seedSingleMemberHousehold();

    await invite("  PARTNER@Example.COM  ");

    expect(storedInvites()[0]!.invitee_email_hmac).toBe(
      await hashInviteEmail(PARTNER_EMAIL),
    );
  });

  /* FR-7, the load-bearing one: the create path asks Cognito NOTHING, so there is
   * not even a latency difference between an address that has an account and one
   * that does not. */
  it("is identical whether or not the address has an account (FR-7)", async () => {
    seedSingleMemberHousehold();
    cognito.withVerifiedEmail(SUB_B, PARTNER_EMAIL);

    const withAccount = await invite(PARTNER_EMAIL);
    expect(cognito.calls).toEqual([]);

    teardownHousehold();
    ({ dynamo, cognito } = installHousehold());
    seedSingleMemberHousehold();
    const withoutAccount = await invite("nobody@example.com");

    expect(cognito.calls).toEqual([]);
    // Byte-identical but for the server-generated id and the hashed address.
    expect({ ...withoutAccount, invite_id: "" }).toEqual({
      ...withAccount,
      invite_id: "",
    });
  });

  it("records the creation as an EVENT# with no address and no invite id", async () => {
    seedSingleMemberHousehold();
    const created = await invite();

    const events = storedEvents();
    expect(events).toHaveLength(1);
    expect(events[0]!.action).toBe("invite_created");
    expect(JSON.stringify(events[0]!)).not.toContain(created.invite_id);
    expect(JSON.stringify(events[0]!)).not.toContain("partner");
  });

  it("refuses a caller who is in no household", async () => {
    dynamo.seed(entitlementRecord({ sub: SUB_A }));
    expect(await failureOf(() => invite())).toEqual({ code: "not_member" });
  });

  it("refuses without the capability, having written nothing (FR-2)", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex" }));

    expect(await failureOf(() => invite())).toEqual({
      code: "premium_required",
    });
    expect(dynamo.transactions).toHaveLength(0);
  });

  /* HD-9: a lapsed member is read-only for the grace week. */
  it("refuses a member in grace with household_read_only", async () => {
    dynamo
      .seed(entitlementRecord({ sub: SUB_A }))
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: "Alex",
          status: "grace",
          graceEndsAt: "2026-12-09T12:00:00.000Z",
        }),
      );

    expect(await failureOf(() => invite())).toEqual({
      code: "household_read_only",
    });
  });

  it.each([
    ["no @ at all", "partner.example.com"],
    ["whitespace inside", "part ner@example.com"],
    ["an empty local part", "@example.com"],
    ["a non-string", 7],
  ])("refuses %s as malformed", async (_label, email) => {
    seedSingleMemberHousehold();

    expect(
      await failureOf(() =>
        handleCreateInvite({
          sub: SUB_A,
          requestId: "req-test",
          body: JSON.stringify({ email }),
        }),
      ),
    ).toEqual({ reason: "malformed_request" });
    expect(dynamo.transactions).toHaveLength(0);
  });
});

describe("FR-8's capacity rules", () => {
  it("refuses when members plus pending invites reach max_members", async () => {
    seedSingleMemberHousehold();
    dynamo.seed(inviteRecord({ inviteeEmailHmac: "a".repeat(64) }));

    // One member + one pending invite = the cap of 2.
    expect(await failureOf(() => invite())).toEqual({
      code: "household_full",
    });
    expect(dynamo.transactions).toHaveLength(0);
  });

  it("refuses when the household already has its members", async () => {
    seedSingleMemberHousehold();
    dynamo.seed(memberRecord({ memberSub: SUB_B, displayName: "Sam" }));

    expect(await failureOf(() => invite())).toEqual({
      code: "household_full",
    });
  });

  /* A `removed` tombstone is kept for audit (HD-9) and occupies no slot. */
  it("does not count a removed member against the cap", async () => {
    seedSingleMemberHousehold();
    dynamo.seed(
      memberRecord({
        memberSub: SUB_B,
        displayName: "Sam",
        status: "removed",
        removedAt: "2026-12-01T12:00:00.000Z",
        removalReason: "left",
      }),
    );

    await expect(invite()).resolves.toMatchObject({ household_id: HOUSEHOLD_ID });
  });

  /* An EXPIRED invite occupies no slot either: the TTL reclaims it "within a few
   * days", so the read path's own comparison is what frees the slot. */
  it("does not count an expired invite against the cap", async () => {
    seedSingleMemberHousehold();
    dynamo.seed(
      inviteRecord({
        inviteeEmailHmac: "a".repeat(64),
        expiresAt: Math.floor(TEST_NOW_MS / 1000) - 1,
      }),
    );

    await expect(invite()).resolves.toMatchObject({ household_id: HOUSEHOLD_ID });
  });

  it("refuses the fourth pending invite even on a raised cap", async () => {
    seedSingleMemberHousehold();
    dynamo.seed(metaRecord({ max_members: 8 }));
    for (let index = 0; index < HOUSEHOLD_MAX_PENDING_INVITES; index += 1) {
      dynamo.seed(
        inviteRecord({
          inviteId: `0000000${index}-0b0a-4908-8706-050403020100`,
          inviteeEmailHmac: String(index).repeat(64),
        }),
      );
    }

    expect(await failureOf(() => invite())).toEqual({
      code: "household_full",
    });
  });
});

describe("FR-7's rate limit: 10 invite creations per user per day", () => {
  it("refuses the eleventh with rate_limited", async () => {
    seedSingleMemberHousehold();
    dynamo.seed(
      inviteRateRecord({
        sub: SUB_A,
        count: HOUSEHOLD_INVITE_CREATIONS_PER_USER_PER_DAY,
      }),
    );

    expect(await failureOf(() => invite())).toEqual({ code: "rate_limited" });
    // The cancelled transaction wrote nothing, including no invite.
    expect(storedInvites()).toEqual([]);
  });

  it("allows the tenth and counts it", async () => {
    seedSingleMemberHousehold();
    dynamo.seed(
      inviteRateRecord({
        sub: SUB_A,
        count: HOUSEHOLD_INVITE_CREATIONS_PER_USER_PER_DAY - 1,
      }),
    );

    await invite();

    const counter = dynamo
      .snapshot()
      .find((item) => String(item.sk).startsWith("RATE#INVITE#"));
    expect(counter?.invite_count).toBe(
      HOUSEHOLD_INVITE_CREATIONS_PER_USER_PER_DAY,
    );
  });

  it("creates the day's counter on the first invite, with a TTL", async () => {
    seedSingleMemberHousehold();

    await invite();

    const counter = dynamo
      .snapshot()
      .find((item) => String(item.sk).startsWith("RATE#INVITE#"));
    expect(counter?.invite_count).toBe(1);
    expect(counter?.sk).toBe(`RATE#INVITE#${TEST_NOW_ISO.slice(0, 10)}`);
    expect(typeof counter?.expires_at).toBe("number");
  });

  /* REVIEW FINDING (36.4). The counter's window is ONE UTC day, so it decides
   * nothing after that day; it carried the INVITE's 7-day expiry, which kept a
   * per-user-per-day row alive for a week after it stopped mattering. */
  it("expires the day's counter days after its window, not with the invite", async () => {
    seedSingleMemberHousehold();

    const created = await invite();

    const counter = dynamo
      .snapshot()
      .find((item) => String(item.sk).startsWith("RATE#INVITE#"));
    const day = 24 * 60 * 60;
    expect(counter?.expires_at).toBe(Math.floor(TEST_NOW_MS / 1000) + 2 * day);
    // And strictly shorter than the invite it was charged for.
    expect(counter?.expires_at as number).toBeLessThan(
      Math.floor(Date.parse(created.expires_at) / 1000),
    );
  });

  /* The limit is per UTC DAY: yesterday's exhausted counter must not refuse
   * today's first invite. */
  it("is bucketed by UTC day, so a new day starts fresh", async () => {
    seedSingleMemberHousehold();
    dynamo.seed(
      inviteRateRecord({
        sub: SUB_A,
        utcDay: "2026-12-01",
        count: HOUSEHOLD_INVITE_CREATIONS_PER_USER_PER_DAY,
      }),
    );

    await expect(invite()).resolves.toMatchObject({ household_id: HOUSEHOLD_ID });
  });

  /* It is per USER, not per household: a second member's quota is their own. */
  it("counts per user, not per household", async () => {
    seedSingleMemberHousehold();
    dynamo
      .seed(metaRecord({ max_members: 8 }))
      .seed(entitlementRecord({ sub: SUB_B }))
      .seed(membershipRecord({ sub: SUB_B }))
      .seed(memberRecord({ memberSub: SUB_B, displayName: "Sam" }))
      .seed(
        inviteRateRecord({
          sub: SUB_A,
          count: HOUSEHOLD_INVITE_CREATIONS_PER_USER_PER_DAY,
        }),
      );

    expect(await failureOf(() => invite(PARTNER_EMAIL, SUB_A))).toEqual({
      code: "rate_limited",
    });
    await expect(invite(PARTNER_EMAIL, SUB_B)).resolves.toMatchObject({
      inviter_display_name: "Sam",
    });
  });
});

describe("an invitee accepts", () => {
  async function seedPendingInviteFor(sub: string, email = PARTNER_EMAIL) {
    const hmac = await hashInviteEmail(email);
    dynamo
      .seed(entitlementRecord({ sub }))
      .seed(metaRecord())
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex" }))
      .seed(inviteRecord({ inviteeEmailHmac: hmac }))
      .seed(inviteePointerRecord({ inviteeEmailHmac: hmac }));
    cognito.withVerifiedEmail(sub, email);
    return hmac;
  }

  async function accept(args: {
    readonly sub?: string;
    readonly inviteId?: string;
    readonly displayName?: string;
  } = {}) {
    return handleAcceptInvite({
      sub: args.sub ?? SUB_B,
      requestId: "req-test",
      inviteId: args.inviteId ?? INVITE_ID,
      body: JSON.stringify({ display_name: args.displayName ?? "Sam" }),
    });
  }

  it("writes the member, the pointer, both deletions and an event in ONE transaction", async () => {
    const hmac = await seedPendingInviteFor(SUB_B);

    const me = await accept();

    expect(dynamo.transactions).toHaveLength(1);
    const items = dynamo.transactions[0]!.input.TransactItems as unknown[];
    expect(items).toHaveLength(6);

    expect(me.membership!.member_sub).toBe(SUB_B);
    expect(me.membership!.members.map((member) => member.member_sub)).toEqual([
      SUB_A,
      SUB_B,
    ]);
    expect(me.membership!.household.version).toBe(2);
    expect(me.pending_invites).toEqual([]);

    // Both invite records are gone, so the id cannot be accepted twice.
    expect(storedInvites()).toEqual([]);
    expect(
      dynamo.itemAt({ pk: `INVITEE#${hmac}`, sk: `INVITE#${INVITE_ID}` }),
    ).toBeUndefined();
    expect(storedEvents().map((event) => event.action)).toEqual([
      "member_joined",
    ]);
  });

  it("refuses without the capability, having written nothing (FR-2)", async () => {
    const hmac = await hashInviteEmail(PARTNER_EMAIL);
    dynamo
      .seed(metaRecord())
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex" }))
      .seed(inviteRecord({ inviteeEmailHmac: hmac }))
      .seed(inviteePointerRecord({ inviteeEmailHmac: hmac }));
    cognito.withVerifiedEmail(SUB_B, PARTNER_EMAIL);

    expect(await failureOf(() => accept())).toEqual({
      code: "premium_required",
    });
    expect(dynamo.transactions).toHaveLength(0);
    expect(storedInvites()).toHaveLength(1);
  });

  /* FR-9: in no OTHER household, and the pointer is the authority on that. */
  it("refuses a caller who already belongs to a household", async () => {
    await seedPendingInviteFor(SUB_B);
    dynamo.seed(membershipRecord({ sub: SUB_B, householdId: HOUSEHOLD_ID }));

    expect(await failureOf(() => accept())).toEqual({
      code: "already_in_household",
    });
    expect(dynamo.transactions).toHaveLength(0);
  });

  it("refuses an expired invite with invite_expired", async () => {
    const hmac = await hashInviteEmail(PARTNER_EMAIL);
    const expired = Math.floor(TEST_NOW_MS / 1000) - 1;
    dynamo
      .seed(entitlementRecord({ sub: SUB_B }))
      .seed(metaRecord())
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex" }))
      .seed(inviteRecord({ inviteeEmailHmac: hmac, expiresAt: expired }))
      .seed(inviteePointerRecord({ inviteeEmailHmac: hmac, expiresAt: expired }));
    cognito.withVerifiedEmail(SUB_B, PARTNER_EMAIL);

    expect(await failureOf(() => accept())).toEqual({ code: "invite_expired" });
  });

  /* The lookup key IS the HMAC of the verified address, so an invite written for
   * someone else is simply not reachable. */
  it("refuses an id that is not under the caller's own hash", async () => {
    await seedPendingInviteFor(SUB_B);
    cognito.withVerifiedEmail(SUB_C, "someone.else@example.com");
    dynamo.seed(entitlementRecord({ sub: SUB_C }));

    expect(await failureOf(() => accept({ sub: SUB_C }))).toEqual({
      code: "invite_not_found",
    });
    expect(storedInvites()).toHaveLength(1);
  });

  it("refuses an id nobody ever issued", async () => {
    await seedPendingInviteFor(SUB_B);

    expect(await failureOf(() => accept({ inviteId: OTHER_INVITE_ID }))).toEqual(
      { code: "invite_not_found" },
    );
  });

  /* Without a verified address there is nothing this service may match an invite
   * to - the same situation as being sent one at another address, and the refusal
   * that tells the caller what to do. */
  it("refuses a caller whose address is unverified with invite_email_mismatch", async () => {
    await seedPendingInviteFor(SUB_B);
    cognito.withUnverifiedEmail(SUB_B, PARTNER_EMAIL);

    expect(await failureOf(() => accept())).toEqual({
      code: "invite_email_mismatch",
    });
  });

  it("refuses a caller with no email attribute at all", async () => {
    await seedPendingInviteFor(SUB_B);
    cognito.withNoEmail(SUB_B);

    expect(await failureOf(() => accept())).toEqual({
      code: "invite_email_mismatch",
    });
  });

  /* The authoritative record's own statement about whose address it was written
   * for, compared in constant time. A disagreement means the index points at
   * someone else's invitation. */
  it("refuses when the index and the invite disagree about the address", async () => {
    const hmac = await hashInviteEmail(PARTNER_EMAIL);
    dynamo
      .seed(entitlementRecord({ sub: SUB_B }))
      .seed(metaRecord())
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex" }))
      .seed(inviteRecord({ inviteeEmailHmac: "f".repeat(64) }))
      .seed(inviteePointerRecord({ inviteeEmailHmac: hmac }));
    cognito.withVerifiedEmail(SUB_B, PARTNER_EMAIL);

    expect(await failureOf(() => accept())).toEqual({
      code: "invite_email_mismatch",
    });
  });

  /* The two records carry INDEPENDENT TTLs, so an index without its invite is an
   * ordinary half-reclaimed pair rather than a defect. */
  it("refuses with invite_not_found when only the index survives", async () => {
    const hmac = await hashInviteEmail(PARTNER_EMAIL);
    dynamo
      .seed(entitlementRecord({ sub: SUB_B }))
      .seed(metaRecord())
      .seed(inviteePointerRecord({ inviteeEmailHmac: hmac }));
    cognito.withVerifiedEmail(SUB_B, PARTNER_EMAIL);

    expect(await failureOf(() => accept())).toEqual({
      code: "invite_not_found",
    });
  });

  it("refuses an id that is not uuid-shaped as malformed", async () => {
    await seedPendingInviteFor(SUB_B);

    expect(
      await failureOf(() => accept({ inviteId: "../../etc/passwd" })),
    ).toEqual({ reason: "malformed_request" });
    expect(dynamo.sent).toEqual([]);
  });

  it("refuses a missing display name as malformed", async () => {
    await seedPendingInviteFor(SUB_B);

    expect(
      await failureOf(() =>
        handleAcceptInvite({
          sub: SUB_B,
          requestId: "req-test",
          inviteId: INVITE_ID,
          body: JSON.stringify({}),
        }),
      ),
    ).toEqual({ reason: "malformed_request" });
  });

  it("refuses an archived household with household_read_only", async () => {
    await seedPendingInviteFor(SUB_B);
    dynamo.seed(metaRecord({ status: "archived" }));

    expect(await failureOf(() => accept())).toEqual({
      code: "household_read_only",
    });
  });

  /* THE acceptance criterion: two concurrent accepts into a household with ONE
   * free slot. Both pin the same `META.version`; the store cancels the loser's
   * transaction, and the loser is told the truth by re-reading. */
  it("lets exactly one of two concurrent accepts win", async () => {
    const hmacB = await seedPendingInviteFor(SUB_B);
    const hmacC = await hashInviteEmail("second@example.com");
    dynamo
      .seed(entitlementRecord({ sub: SUB_C }))
      .seed(
        inviteRecord({
          inviteId: OTHER_INVITE_ID,
          inviteeEmailHmac: hmacC,
        }),
      )
      .seed(
        inviteePointerRecord({
          inviteId: OTHER_INVITE_ID,
          inviteeEmailHmac: hmacC,
        }),
      );
    cognito.withVerifiedEmail(SUB_C, "second@example.com");
    expect(hmacB).not.toBe(hmacC);

    // Both read the household at version 1 and then both commit: the fake
    // interleaves C's whole accept inside B's transaction window.
    dynamo.interleaveBeforeTransact(() => {
      dynamo.seed(
        memberRecord({ memberSub: SUB_C, displayName: "Casey" }),
      );
      dynamo.seed(membershipRecord({ sub: SUB_C }));
      dynamo.seed(metaRecord({ version: 2 }));
    });

    const failure = await failureOf(() => accept({ sub: SUB_B }));

    // The household had one free slot; C took it, so B is told it is full.
    expect(failure).toEqual({ code: "household_full" });
    expect(storedMembers().map((member) => member.member_sub).sort()).toEqual(
      [SUB_A, SUB_C].sort(),
    );
    // B's invite survives, so nothing of the losing transaction applied.
    expect(storedInvites().map((item) => item.invite_id)).toContain(INVITE_ID);
  });

  /* A loser whose slot was NOT taken - a rename, say - is told `rate_limited`,
   * the contract's only recoverable code, rather than something false. */
  it("tells a loser whose slot survived to try again", async () => {
    await seedPendingInviteFor(SUB_B);
    dynamo.interleaveBeforeTransact(() => {
      dynamo.seed(metaRecord({ version: 2, name: "Renamed" }));
    });

    expect(await failureOf(() => accept())).toEqual({ code: "rate_limited" });
    expect(storedMembers()).toHaveLength(1);
  });

  /* A double-submitted accept: the member row already exists, which is this
   * account already being in this household. */
  it("answers already_in_household when the member row appears first", async () => {
    await seedPendingInviteFor(SUB_B);
    dynamo.interleaveBeforeTransact(() => {
      dynamo.seed(memberRecord({ memberSub: SUB_B, displayName: "Sam" }));
    });

    expect(await failureOf(() => accept())).toEqual({
      code: "already_in_household",
    });
  });

  /* REVIEW FINDING (36.4). The `META` guard pins `max_members` against change -
   * it does NOT compare the member count to it. Without an explicit check an
   * invite that outlived its household's filling up would be accepted and the
   * household would end up over its cap with no transaction ever cancelled. */
  it("refuses an accept that would put the household over max_members", async () => {
    await seedPendingInviteFor(SUB_C);
    // Both slots are already taken by live members; the invite is a third party.
    dynamo.seed(
      memberRecord({
        memberSub: SUB_B,
        displayName: "Sam",
        joinedAt: "2026-12-01T11:00:00.000Z",
      }),
    );

    expect(await failureOf(() => accept({ sub: SUB_C }))).toEqual({
      code: "household_full",
    });
    expect(dynamo.transactions).toHaveLength(0);
    expect(storedMembers()).toHaveLength(2);
  });

  /* REVIEW FINDING (36.4). A `removed` tombstone must not make a household
   * unrejoinable: `attribute_not_exists(pk)` alone cancelled on it, and the
   * cancellation was reported as `already_in_household` - which is false,
   * because the pointer that claim describes was deleted on removal. */
  it("lets a removed member rejoin, overwriting their tombstone", async () => {
    await seedPendingInviteFor(SUB_B);
    dynamo.seed(
      memberRecord({
        memberSub: SUB_B,
        displayName: "Sam",
        status: "removed",
        removedAt: "2026-12-01T12:00:00.000Z",
        removalReason: "left",
      }),
    );

    const me = await accept({ displayName: "Sam again" });

    expect(me.membership!.member_sub).toBe(SUB_B);
    const rejoined = me.membership!.members.find(
      (member) => member.member_sub === SUB_B,
    );
    expect(rejoined?.status).toBe("active");
    expect(rejoined?.display_name).toBe("Sam again");
    expect(rejoined?.removed_at).toBeNull();
  });
});

describe("an invite is removed by its invitee or by a member", () => {
  async function seedPendingInvite(email = PARTNER_EMAIL) {
    const hmac = await hashInviteEmail(email);
    dynamo
      .seed(entitlementRecord({ sub: SUB_A }))
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex" }))
      .seed(inviteRecord({ inviteeEmailHmac: hmac }))
      .seed(inviteePointerRecord({ inviteeEmailHmac: hmac }));
    return hmac;
  }

  it("declines, removing both records and recording an event", async () => {
    const hmac = await seedPendingInvite();
    cognito.withVerifiedEmail(SUB_B, PARTNER_EMAIL);

    const me = await handleDeclineInvite({
      sub: SUB_B,
      requestId: "req-test",
      inviteId: INVITE_ID,
    });

    expect(storedInvites()).toEqual([]);
    expect(
      dynamo.itemAt({ pk: `INVITEE#${hmac}`, sk: `INVITE#${INVITE_ID}` }),
    ).toBeUndefined();
    expect(storedEvents().map((event) => event.action)).toEqual([
      "invite_declined",
    ]);
    // The decliner is still in no household, and their list is now empty.
    expect(me).toEqual({ membership: null, pending_invites: [] });
  });

  /* Declining must not need a plan, or a lapsed user could not clear an invite
   * they never wanted. */
  it("declines without any entitlement record", async () => {
    await seedPendingInvite();
    cognito.withVerifiedEmail(SUB_C, PARTNER_EMAIL);

    await handleDeclineInvite({
      sub: SUB_C,
      requestId: "req-test",
      inviteId: INVITE_ID,
    });
    expect(storedInvites()).toEqual([]);
  });

  it("revokes as a member, removing both records and recording an event", async () => {
    const hmac = await seedPendingInvite();

    const me = await handleRevokeInvite({
      sub: SUB_A,
      requestId: "req-test",
      inviteId: INVITE_ID,
    });

    expect(storedInvites()).toEqual([]);
    expect(
      dynamo.itemAt({ pk: `INVITEE#${hmac}`, sk: `INVITE#${INVITE_ID}` }),
    ).toBeUndefined();
    expect(storedEvents().map((event) => event.action)).toEqual([
      "invite_revoked",
    ]);
    expect(me.membership!.member_sub).toBe(SUB_A);
  });

  /* Revoking is privacy-protective cleanup: a lapsed household must still be able
   * to withdraw an invitation it no longer wants outstanding. */
  it("lets a member in grace revoke", async () => {
    await seedPendingInvite();
    dynamo.seed(
      memberRecord({
        memberSub: SUB_A,
        displayName: "Alex",
        status: "grace",
        graceEndsAt: "2026-12-09T12:00:00.000Z",
      }),
    );

    await handleRevokeInvite({
      sub: SUB_A,
      requestId: "req-test",
      inviteId: INVITE_ID,
    });
    expect(storedInvites()).toEqual([]);
  });

  it("refuses a revoke from a non-member", async () => {
    await seedPendingInvite();

    expect(
      await failureOf(() =>
        handleRevokeInvite({
          sub: SUB_C,
          requestId: "req-test",
          inviteId: INVITE_ID,
        }),
      ),
    ).toEqual({ code: "not_member" });
    expect(storedInvites()).toHaveLength(1);
  });

  /* A member of ANOTHER household holds no invite with this id, so the lookup in
   * their own partition finds nothing. */
  it("refuses a revoke of another household's invite", async () => {
    await seedPendingInvite();
    dynamo
      .seed(membershipRecord({ sub: SUB_C, householdId: HOUSEHOLD_ID }))
      .seed(metaRecord())
      .seed(memberRecord({ memberSub: SUB_C, displayName: "Casey" }));

    // SUB_C is a member of a DIFFERENT household in this seeding, so the invite
    // id is not in their partition.
    const failure = await failureOf(() =>
      handleRevokeInvite({
        sub: SUB_C,
        requestId: "req-test",
        inviteId: OTHER_INVITE_ID,
      }),
    );
    expect(failure).toEqual({ code: "invite_not_found" });
  });

  it("refuses a revoke of an id nobody issued", async () => {
    await seedPendingInvite();

    expect(
      await failureOf(() =>
        handleRevokeInvite({
          sub: SUB_A,
          requestId: "req-test",
          inviteId: OTHER_INVITE_ID,
        }),
      ),
    ).toEqual({ code: "invite_not_found" });
  });

  it("refuses a decline of an invite that is not the caller's", async () => {
    await seedPendingInvite();
    cognito.withVerifiedEmail(SUB_C, "someone.else@example.com");

    expect(
      await failureOf(() =>
        handleDeclineInvite({
          sub: SUB_C,
          requestId: "req-test",
          inviteId: INVITE_ID,
        }),
      ),
    ).toEqual({ code: "invite_not_found" });
    expect(storedInvites()).toHaveLength(1);
  });

  /* The slot an invite occupied is free again the moment it is removed (FR-8). */
  it("frees the slot, so a member may invite again", async () => {
    await seedPendingInvite();

    await handleRevokeInvite({
      sub: SUB_A,
      requestId: "req-test",
      inviteId: INVITE_ID,
    });

    await expect(invite("third@example.com")).resolves.toMatchObject({
      household_id: HOUSEHOLD_ID,
    });
  });
});

import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

import {
  HOUSEHOLD_ACCESS_LEVELS,
  HOUSEHOLD_BODY_MAX_BYTES,
  HOUSEHOLD_CLIENT_ONLY_ERROR_CODES,
  HOUSEHOLD_CREDENTIALS_DURATION_SECONDS,
  HOUSEHOLD_DEFAULT_MAX_MEMBERS,
  HOUSEHOLD_ERROR_CODES,
  HOUSEHOLD_ERROR_HTTP_STATUS,
  HOUSEHOLD_GATEWAY_RESPONSES,
  HOUSEHOLD_GRACE_DAYS,
  HOUSEHOLD_INBOX_FORMAT_VERSION,
  HOUSEHOLD_INBOX_MESSAGE_KINDS,
  HOUSEHOLD_INVITE_CREATIONS_PER_USER_PER_DAY,
  HOUSEHOLD_INVITE_TTL_DAYS,
  HOUSEHOLD_MAX_PENDING_INVITES,
  HOUSEHOLD_PROJECTION_FORMAT_VERSION,
  HOUSEHOLD_PROJECTION_ITEM_KINDS,
  HOUSEHOLD_RECOVERABLE_ERROR_CODES,
  HOUSEHOLD_STATUSES,
  MEMBER_REMOVAL_REASONS,
  MEMBER_STATUSES,
  householdMemberFor,
  householdProjectionItemAmountCents,
  isHouseholdErrorCode,
  isHouseholdErrorRecoverable,
  isHouseholdInboxMessageKind,
  toHouseholdErrorCode,
  type AcceptInviteRequest,
  type CreateHouseholdRequest,
  type CreateInviteRequest,
  type CredentialsResponse,
  type Household,
  type HouseholdError,
  type HouseholdErrorCode,
  type HouseholdErrorResponse,
  type HouseholdGatewayResponseType,
  type HouseholdMe,
  type HouseholdMembership,
  type HouseholdProjectionItem,
  type HouseholdProjectionV1,
  type Invite,
  type Member,
  type RenameHouseholdRequest,
} from "./household";

const HERE = dirname(fileURLToPath(import.meta.url));

/* `Record<keyof T, true>` is the compile-time lock, exactly as `account.test.ts` uses it: adding a
 * member to the interface makes the literal miss a key, removing one makes it excess. The sorted
 * key list it returns is then compared against the shared fixtures — the same bytes the Rust
 * mirror's tests round-trip — so TS, the fixture and Rust cannot drift apart. */
function keysOf<T>(coverage: Record<keyof T, true>): string[] {
  return Object.keys(coverage).sort();
}

const HOUSEHOLD_KEYS = keysOf<Household>({
  household_id: true,
  name: true,
  status: true,
  max_members: true,
  version: true,
  created_at: true,
});

const MEMBER_KEYS = keysOf<Member>({
  member_sub: true,
  display_name: true,
  status: true,
  joined_at: true,
  grace_ends_at: true,
  removed_at: true,
  removal_reason: true,
});

const MEMBERSHIP_KEYS = keysOf<HouseholdMembership>({
  household: true,
  member_sub: true,
  members: true,
});

const ME_KEYS = keysOf<HouseholdMe>({
  membership: true,
  pending_invites: true,
});

const INVITE_KEYS = keysOf<Invite>({
  invite_id: true,
  household_id: true,
  household_name: true,
  inviter_display_name: true,
  email: true,
  created_at: true,
  expires_at: true,
});

const CREDENTIALS_KEYS = keysOf<CredentialsResponse>({
  access: true,
  access_key_id: true,
  secret_access_key: true,
  session_token: true,
  expires_at: true,
  bucket: true,
  region: true,
  prefix: true,
});

const CREATE_HOUSEHOLD_KEYS = keysOf<CreateHouseholdRequest>({
  name: true,
  display_name: true,
});

const RENAME_HOUSEHOLD_KEYS = keysOf<RenameHouseholdRequest>({ name: true });
const CREATE_INVITE_KEYS = keysOf<CreateInviteRequest>({ email: true });
const ACCEPT_INVITE_KEYS = keysOf<AcceptInviteRequest>({
  display_name: true,
});

const PROJECTION_KEYS = keysOf<HouseholdProjectionV1>({
  format_version: true,
  member_sub: true,
  household_id: true,
  generated_at: true,
  items: true,
});

const PROJECTION_ITEM_KEYS = keysOf<HouseholdProjectionItem>({
  source_uuid: true,
  kind: true,
  name: true,
  item_type: true,
  institution: true,
  currency: true,
  balance_cents: true,
  value_cents: true,
  as_of: true,
});

const ERROR_KEYS = keysOf<HouseholdError>({
  code: true,
  message: true,
  request_id: true,
});

const ERROR_RESPONSE_KEYS = keysOf<HouseholdErrorResponse>({ error: true });

/* Spelled out rather than derived from the array, so a code added to or removed from HD-12's
 * union fails here and has to be acknowledged deliberately. */
const ERROR_CODE_COVERAGE: Record<HouseholdErrorCode, true> = {
  not_member: true,
  already_in_household: true,
  household_full: true,
  invite_not_found: true,
  invite_expired: true,
  invite_email_mismatch: true,
  premium_required: true,
  household_read_only: true,
  household_requires_sync: true,
  household_unsupported_operation: true,
  rate_limited: true,
};

type RawRecord = Record<string, unknown>;

const RAW = JSON.parse(
  readFileSync(join(HERE, "household.fixtures.json"), "utf8"),
) as RawRecord;

function fixture(name: string): RawRecord {
  const value = RAW[name];
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new Error(`household.fixtures.json is missing the ${name} object`);
  }
  return value as RawRecord;
}

function fixtureList(name: string): RawRecord[] {
  const value = RAW[name];
  if (!Array.isArray(value)) {
    throw new Error(`household.fixtures.json is missing the ${name} array`);
  }
  return value as RawRecord[];
}

function keys(value: RawRecord): string[] {
  return Object.keys(value).sort();
}

describe("household contract: closed unions (HD-12)", () => {
  it("lists exactly the eleven HD-12 error codes, in HD-12's order", () => {
    expect([...HOUSEHOLD_ERROR_CODES]).toEqual([
      "not_member",
      "already_in_household",
      "household_full",
      "invite_not_found",
      "invite_expired",
      "invite_email_mismatch",
      "premium_required",
      "household_read_only",
      "household_requires_sync",
      "household_unsupported_operation",
      "rate_limited",
    ]);
    expect([...HOUSEHOLD_ERROR_CODES].sort()).toEqual(
      Object.keys(ERROR_CODE_COVERAGE).sort(),
    );
    expect(new Set(HOUSEHOLD_ERROR_CODES).size).toBe(
      HOUSEHOLD_ERROR_CODES.length,
    );
  });

  it("keeps the other vocabularies closed and unique", () => {
    expect([...HOUSEHOLD_STATUSES]).toEqual(["active", "archived"]);
    expect([...MEMBER_STATUSES]).toEqual(["active", "grace", "removed"]);
    expect([...MEMBER_REMOVAL_REASONS]).toEqual([
      "left",
      "removed_by_member",
      "lapsed",
    ]);
    expect([...HOUSEHOLD_ACCESS_LEVELS]).toEqual(["read_write", "read_only"]);
    expect([...HOUSEHOLD_PROJECTION_ITEM_KINDS]).toEqual([
      "account",
      "passive_asset",
    ]);
    expect([...HOUSEHOLD_INBOX_MESSAGE_KINDS]).toEqual([
      "assign_upsert",
      "assign_remove",
      "move_bundle",
    ]);
  });

  it("gives every service-emitted code an HTTP status, and the client-only codes none", () => {
    const withStatus = Object.keys(HOUSEHOLD_ERROR_HTTP_STATUS).sort();
    const clientOnly = [...HOUSEHOLD_CLIENT_ONLY_ERROR_CODES];
    expect(withStatus).toEqual(
      HOUSEHOLD_ERROR_CODES.filter(
        (code) => !clientOnly.includes(code as never),
      )
        .map(String)
        .sort(),
    );
    for (const code of clientOnly) {
      expect(withStatus).not.toContain(code);
    }
    // A plan limitation is never a 401: reading it as one sends the user to sign in again
    // for something signing in cannot fix (billing AD-12).
    expect(HOUSEHOLD_ERROR_HTTP_STATUS.premium_required).toBe(403);
    expect(HOUSEHOLD_ERROR_HTTP_STATUS.invite_expired).toBe(410);
    expect(HOUSEHOLD_ERROR_HTTP_STATUS.rate_limited).toBe(429);
    for (const status of Object.values(HOUSEHOLD_ERROR_HTTP_STATUS)) {
      expect(status).toBeGreaterThanOrEqual(400);
      expect(status).toBeLessThan(500);
    }
  });

  it("maps an unknown or non-string code to null rather than to a neighbour", () => {
    expect(toHouseholdErrorCode("household_exploded")).toBeNull();
    expect(toHouseholdErrorCode(undefined)).toBeNull();
    expect(toHouseholdErrorCode(42)).toBeNull();
    expect(toHouseholdErrorCode("unavailable")).toBeNull();
    for (const code of HOUSEHOLD_ERROR_CODES) {
      expect(toHouseholdErrorCode(code)).toBe(code);
      expect(isHouseholdErrorCode(code)).toBe(true);
    }
    expect(isHouseholdErrorCode("not_member ")).toBe(false);
  });

  it("recovers from rate limiting only", () => {
    expect([...HOUSEHOLD_RECOVERABLE_ERROR_CODES]).toEqual(["rate_limited"]);
    for (const code of HOUSEHOLD_ERROR_CODES) {
      expect(isHouseholdErrorRecoverable(code)).toBe(code === "rate_limited");
    }
  });

  it("covers every GatewayResponse type, naming a code only where the union has one", () => {
    const required: Record<HouseholdGatewayResponseType, true> = {
      UNAUTHORIZED: true,
      ACCESS_DENIED: true,
      EXPIRED_TOKEN: true,
      MISSING_AUTHENTICATION_TOKEN: true,
      THROTTLED: true,
      REQUEST_TOO_LARGE: true,
      DEFAULT_4XX: true,
      DEFAULT_5XX: true,
    };
    expect(Object.keys(HOUSEHOLD_GATEWAY_RESPONSES).sort()).toEqual(
      Object.keys(required).sort(),
    );
    expect(HOUSEHOLD_GATEWAY_RESPONSES.THROTTLED.code).toBe("rate_limited");
    // Everything else is a failure the closed union cannot name, so it carries no code at all.
    for (const [name, response] of Object.entries(
      HOUSEHOLD_GATEWAY_RESPONSES,
    )) {
      if (name === "THROTTLED") continue;
      expect(response.code).toBeNull();
    }
    expect(HOUSEHOLD_GATEWAY_RESPONSES.ACCESS_DENIED.status).toBe(403);
  });

  it("classifies an inbox message kind", () => {
    for (const kind of HOUSEHOLD_INBOX_MESSAGE_KINDS) {
      expect(isHouseholdInboxMessageKind(kind)).toBe(true);
    }
    expect(isHouseholdInboxMessageKind("assign")).toBe(false);
    expect(isHouseholdInboxMessageKind(null)).toBe(false);
  });
});

describe("household contract: policy numbers", () => {
  it("pins the numbers the service enforces (FR-8, D-G, HD-3, HD-9)", () => {
    expect(HOUSEHOLD_DEFAULT_MAX_MEMBERS).toBe(2);
    expect(HOUSEHOLD_INVITE_TTL_DAYS).toBe(7);
    expect(HOUSEHOLD_MAX_PENDING_INVITES).toBe(3);
    expect(HOUSEHOLD_INVITE_CREATIONS_PER_USER_PER_DAY).toBe(10);
    expect(HOUSEHOLD_GRACE_DAYS).toBe(7);
    expect(HOUSEHOLD_BODY_MAX_BYTES).toBe(4096);
    // STS's own minimum. A shorter session is impossible, which is what bounds how long a
    // removed member keeps reading (FR-42).
    expect(HOUSEHOLD_CREDENTIALS_DURATION_SECONDS).toBe(900);
  });

  it("freezes both payload format versions at v1", () => {
    expect(HOUSEHOLD_PROJECTION_FORMAT_VERSION).toBe(1);
    expect(HOUSEHOLD_INBOX_FORMAT_VERSION).toBe(1);
  });
});

describe("household contract: shared fixtures (also round-tripped by the Rust mirror)", () => {
  it("shapes /me exactly as the interfaces declare", () => {
    for (const name of ["me_no_household", "me_member", "me_invitee"]) {
      expect(keys(fixture(name))).toEqual(ME_KEYS);
    }

    const membership = fixture("me_member").membership as RawRecord;
    expect(keys(membership)).toEqual(MEMBERSHIP_KEYS);
    expect(keys(membership.household as RawRecord)).toEqual(HOUSEHOLD_KEYS);
    for (const member of membership.members as RawRecord[]) {
      expect(keys(member)).toEqual(MEMBER_KEYS);
    }

    const invitee = fixture("me_invitee");
    expect(invitee.membership).toBeNull();
    for (const invite of invitee.pending_invites as RawRecord[]) {
      expect(keys(invite)).toEqual(INVITE_KEYS);
    }

    // Not belonging to a household is an ordinary 200, never an error (36.3).
    expect(fixture("me_no_household")).toEqual({
      membership: null,
      pending_invites: [],
    });
  });

  it("shapes households, members, invites and credentials exactly as declared", () => {
    for (const name of ["household", "household_archived"]) {
      expect(keys(fixture(name))).toEqual(HOUSEHOLD_KEYS);
    }
    for (const name of ["member_active", "member_grace", "member_removed"]) {
      expect(keys(fixture(name))).toEqual(MEMBER_KEYS);
    }
    for (const name of ["invite_for_member", "invite_for_invitee"]) {
      expect(keys(fixture(name))).toEqual(INVITE_KEYS);
    }
    for (const name of ["credentials_read_write", "credentials_read_only"]) {
      expect(keys(fixture(name))).toEqual(CREDENTIALS_KEYS);
    }
    expect(keys(fixture("create_household_request"))).toEqual(
      CREATE_HOUSEHOLD_KEYS,
    );
    expect(keys(fixture("rename_household_request"))).toEqual(
      RENAME_HOUSEHOLD_KEYS,
    );
    expect(keys(fixture("create_invite_request"))).toEqual(CREATE_INVITE_KEYS);
    expect(keys(fixture("accept_invite_request"))).toEqual(ACCEPT_INVITE_KEYS);
  });

  it("holds each member status with its own timestamps, and nothing else", () => {
    const grace = fixture("member_grace") as unknown as Member;
    expect(grace.status).toBe("grace");
    expect(grace.grace_ends_at).not.toBeNull();
    expect(grace.removed_at).toBeNull();
    expect(grace.removal_reason).toBeNull();

    const removed = fixture("member_removed") as unknown as Member;
    expect(removed.status).toBe("removed");
    expect(removed.removed_at).not.toBeNull();
    expect(MEMBER_REMOVAL_REASONS).toContain(removed.removal_reason);
    expect(removed.grace_ends_at).toBeNull();

    const active = fixture("member_active") as unknown as Member;
    expect(active.grace_ends_at).toBeNull();
    expect(active.removed_at).toBeNull();
    expect(active.removal_reason).toBeNull();
  });

  it("returns the caller's own row from the membership, never a second copy of it", () => {
    const membership = fixture("me_member")
      .membership as unknown as HouseholdMembership;
    const me = householdMemberFor(membership);
    expect(me?.member_sub).toBe(membership.member_sub);
    expect(me?.display_name).toBe("Ada");
    expect(
      membership.members.filter(
        (member) => member.member_sub === membership.member_sub,
      ),
    ).toHaveLength(1);

    expect(
      householdMemberFor({ ...membership, member_sub: "someone-else" }),
    ).toBeNull();
  });

  it("carries an address only on an invite a member of the inviting household reads", () => {
    expect((fixture("invite_for_member") as unknown as Invite).email).toBe(
      "charles@example.com",
    );
    // An invitee knows their own address; putting it back on the wire would be an email the
    // response does not need (NFR-5).
    expect((fixture("invite_for_invitee") as unknown as Invite).email).toBeNull();
    const pending = fixture("me_invitee")
      .pending_invites as unknown as Invite[];
    for (const invite of pending) expect(invite.email).toBeNull();
  });

  it("vends a prefix-scoped session whose access matches the fixture name", () => {
    for (const name of ["credentials_read_write", "credentials_read_only"]) {
      const credentials = fixture(name) as unknown as CredentialsResponse;
      expect(HOUSEHOLD_ACCESS_LEVELS).toContain(credentials.access);
      expect(credentials.prefix).toMatch(/^hh\/[0-9a-f-]+\/$/);
      expect(credentials.prefix.endsWith("/")).toBe(true);
      expect(credentials.access_key_id.length).toBeGreaterThan(0);
    }
    expect(
      (fixture("credentials_read_write") as unknown as CredentialsResponse)
        .access,
    ).toBe("read_write");
    expect(
      (fixture("credentials_read_only") as unknown as CredentialsResponse)
        .access,
    ).toBe("read_only");
  });

  it("shapes the v1 projection, with exactly one money member per item kind", () => {
    for (const name of ["projection", "projection_empty"]) {
      const projection = fixture(name);
      expect(keys(projection)).toEqual(PROJECTION_KEYS);
      expect(projection.format_version).toBe(
        HOUSEHOLD_PROJECTION_FORMAT_VERSION,
      );
      for (const raw of projection.items as RawRecord[]) {
        expect(keys(raw)).toEqual(PROJECTION_ITEM_KEYS);
        const item = raw as unknown as HouseholdProjectionItem;
        expect(HOUSEHOLD_PROJECTION_ITEM_KINDS).toContain(item.kind);
        if (item.kind === "account") {
          expect(typeof item.balance_cents).toBe("number");
          expect(item.value_cents).toBeNull();
          expect(item.currency).not.toBeNull();
        } else {
          expect(typeof item.value_cents).toBe("number");
          expect(item.balance_cents).toBeNull();
          expect(item.institution).toBeNull();
          expect(item.currency).toBeNull();
        }
        // Money is integer cents everywhere, projections included (spine conventions).
        expect(householdProjectionItemAmountCents(item)).toBe(
          Math.trunc(householdProjectionItemAmountCents(item) ?? 0),
        );
      }
    }

    const items = fixture("projection").items as unknown as
      HouseholdProjectionItem[];
    // A liability is just an account whose type is a liability type: the projection takes no
    // position on it, so a negative balance is ordinary.
    expect(items.map(householdProjectionItemAmountCents)).toEqual([
      412300, -87450, 42500000,
    ]);
  });

  it("reports null, not zero, for an item that contradicts its own kind", () => {
    const broken: HouseholdProjectionItem = {
      ...(fixture("projection").items as unknown as HouseholdProjectionItem[])[0],
      balance_cents: null,
    };
    expect(householdProjectionItemAmountCents(broken)).toBeNull();
  });

  it("carries one error envelope per service-emitted code, and no client-only one", () => {
    const envelopes = fixtureList("errors");
    const codes = envelopes.map(
      (envelope) => (envelope.error as RawRecord).code,
    );
    const serviceCodes = HOUSEHOLD_ERROR_CODES.filter(
      (code) =>
        !(HOUSEHOLD_CLIENT_ONLY_ERROR_CODES as readonly string[]).includes(
          code,
        ),
    );
    expect(new Set(codes)).toEqual(new Set(serviceCodes));
    expect(codes).toHaveLength(serviceCodes.length);

    for (const envelope of envelopes) {
      expect(keys(envelope)).toEqual(ERROR_RESPONSE_KEYS);
      const error = envelope.error as RawRecord;
      expect(keys(error)).toEqual(ERROR_KEYS);
      expect(typeof error.message).toBe("string");
      expect(typeof error.request_id).toBe("string");
      expect(isHouseholdErrorCode(error.code)).toBe(true);
      // `message` is a fixed English support sentence: it may never carry a value from the
      // request, so the fixtures must not contain one either (NFR-5).
      expect(error.message).not.toMatch(/@|example\.com|Ada|Charles|hh\//);
    }
  });
});

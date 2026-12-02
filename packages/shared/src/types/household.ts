/**
 * The household wire contract (household HD-12), shared by the household Lambda
 * (`@nixus/api-household`) and, through a Rust mirror with parity tests, the desktop
 * (`apps/desktop/src-tauri/src/household/client.rs`).
 *
 * snake_case on every wire; absent is `null`, never `""` and never omitted. Evolution is additive
 * only: a client ignores unknown response members, and maps an unknown error code to `null` rather
 * than to a neighbouring one (see `toHouseholdErrorCode`). The unions are closed so a new literal
 * fails compilation on every side.
 *
 * Three rules in here are load-bearing:
 *
 * 1. **`HOUSEHOLD_ERROR_CODES` is closed at exactly the eleven codes HD-12 enumerates.** A failure
 *    this vocabulary cannot name is NOT squeezed into a neighbouring code — it carries no envelope
 *    at all and the caller reports it through its existing transport or auth path. That is what
 *    keeps "the household said no, and here is why" distinguishable from "the request never
 *    landed".
 * 2. **Membership never appears twice.** `HouseholdMembership` carries one member list and the
 *    caller's own `member_sub` as an index into it, so a response cannot describe the same member
 *    two ways (`householdMemberFor`).
 * 3. **The credential response is the only member carrying a secret**, so the Rust mirror of it is
 *    deliberately not serializable outside tests and has a redacted `Debug`.
 *
 * The shared fixtures in `household.fixtures.json` are the parity anchor: this file's tests pin
 * every interface's member list against them, and `household/client.rs`'s tests round-trip the
 * same bytes through the Rust structs. A member added, removed or renamed on either side fails on
 * the other.
 */

/* ------------------------------------------------------------------------------------------- *
 * Household and membership
 * ------------------------------------------------------------------------------------------- */

/**
 * `META.status`. `archived` is terminal: the last member left, no further credentials are ever
 * issued for it, and its log and snapshots are kept rather than deleted (HD-9, FR-40).
 */
export const HOUSEHOLD_STATUSES = ["active", "archived"] as const;
export type HouseholdStatus = (typeof HOUSEHOLD_STATUSES)[number];

/**
 * A member's lifecycle state, owned by the server (HD-9). `grace` is a paying-partner-protecting
 * read-only week, not an error, and `removed` is kept as a tombstone so a departure is auditable
 * and so a returning client can tell "removed" from "never a member".
 */
export const MEMBER_STATUSES = ["active", "grace", "removed"] as const;
export type MemberStatus = (typeof MEMBER_STATUSES)[number];

/**
 * Why a member stopped being one. `lapsed` is the only one no human chose, which is exactly why
 * the remaining member's copy must be able to tell it apart from a voluntary departure (37.3).
 */
export const MEMBER_REMOVAL_REASONS = [
  "left",
  "removed_by_member",
  "lapsed",
] as const;
export type MemberRemovalReason = (typeof MEMBER_REMOVAL_REASONS)[number];

/**
 * The `max_members` a new household is created with. It crosses the wire as a NUMBER a client
 * reads rather than a constant it assumes, because raising it is the whole plan for N > 2: the
 * server flips `META.max_members` and no client needs a release (spine, Deferred).
 */
export const HOUSEHOLD_DEFAULT_MAX_MEMBERS = 2;

export const HOUSEHOLD_NAME_MAX_LENGTH = 60;
export const MEMBER_DISPLAY_NAME_MAX_LENGTH = 40;

/** `HOUSEHOLD#<hid>/META`. `version` guards every membership transaction (HD-5). */
export interface Household {
  readonly household_id: string;
  readonly name: string;
  readonly status: HouseholdStatus;
  readonly max_members: number;
  /** Server-owned, incremented by every membership transaction. */
  readonly version: number;
  /** RFC 3339 UTC. */
  readonly created_at: string;
}

/**
 * `HOUSEHOLD#<hid>/MEMBER#<sub>`.
 *
 * `display_name` is the member's own choice, taken at create or accept time, and is the only name
 * attribution ever renders — the household never carries an email, and `member_sub` is an opaque
 * key, never shown.
 */
export interface Member {
  readonly member_sub: string;
  readonly display_name: string;
  readonly status: MemberStatus;
  /** RFC 3339 UTC. */
  readonly joined_at: string;
  /** RFC 3339 UTC. Non-null exactly while `status` is `grace` (HD-9's 7-day window). */
  readonly grace_ends_at: string | null;
  /** RFC 3339 UTC. Non-null exactly while `status` is `removed`. */
  readonly removed_at: string | null;
  /** Non-null exactly while `status` is `removed`. */
  readonly removal_reason: MemberRemovalReason | null;
}

/**
 * The caller's membership.
 *
 * `member_sub` indexes `members` rather than repeating the caller's own row, so the response has
 * no way to describe one member twice. Read it through `householdMemberFor`.
 */
export interface HouseholdMembership {
  readonly household: Household;
  /** The caller's own `member_sub`. Always present in `members`. */
  readonly member_sub: string;
  /** Every member, `removed` tombstones included, ordered by `joined_at` ascending. */
  readonly members: readonly Member[];
}

/**
 * An invitation, as the inviter's household sees it and as the invitee sees it.
 *
 * `email` is non-null ONLY on an invite returned to a member of the inviting household (the
 * pending list of mockup `12-set-invite`, which shows the address so the inviter can tell their
 * partner by hand). It is `null` on an invitee-facing invite: an invitee already knows their own
 * address, so returning it would put an email on a wire that does not need one (NFR-5).
 */
export interface Invite {
  readonly invite_id: string;
  readonly household_id: string;
  readonly household_name: string;
  readonly inviter_display_name: string;
  readonly email: string | null;
  /** RFC 3339 UTC. */
  readonly created_at: string;
  /** RFC 3339 UTC. The stored item's TTL matches it (`HOUSEHOLD_INVITE_TTL_DAYS`). */
  readonly expires_at: string;
}

/**
 * `GET /v1/household/me` — the one question the desktop asks on load (HD-5).
 *
 * A user in no household gets `{ membership: null, pending_invites: [] }` with HTTP 200: not
 * belonging to a household is an ordinary state, never an error.
 */
export interface HouseholdMe {
  readonly membership: HouseholdMembership | null;
  /** Invites addressed to the caller's verified email, resolved server-side by HMAC (FR-7). */
  readonly pending_invites: readonly Invite[];
}

/** The caller's own member row, or `null` if a response ever contradicted itself. */
export function householdMemberFor(
  membership: HouseholdMembership,
): Member | null {
  return (
    membership.members.find(
      (member) => member.member_sub === membership.member_sub,
    ) ?? null
  );
}

/* ------------------------------------------------------------------------------------------- *
 * Requests
 * ------------------------------------------------------------------------------------------- */

/** `POST /v1/household`. The starting-budget choice is local to the desktop and never sent. */
export interface CreateHouseholdRequest {
  readonly name: string;
  readonly display_name: string;
}

/** `PATCH /v1/household` — rename, member-only (36.10). */
export interface RenameHouseholdRequest {
  readonly name: string;
}

/**
 * `POST /v1/household/invites`. The address is normalised (`lower(trim(email))`) and stored only
 * as `HMAC-SHA256(key, …)`; the response is byte-identical whether or not it names an account
 * (FR-7), so an invite is never an account-existence oracle.
 */
export interface CreateInviteRequest {
  readonly email: string;
}

/** `POST /v1/household/invites/{id}/accept`. */
export interface AcceptInviteRequest {
  readonly display_name: string;
}

/* ------------------------------------------------------------------------------------------- *
 * Brokered storage credentials
 * ------------------------------------------------------------------------------------------- */

/**
 * What the brokered session may do (HD-3). A `grace` member gets `read_only`, which the desktop
 * maps to `household_read_only` and enforces at `ActiveDataset::write` — never capturing a change
 * into a log that could never be published (HD-9).
 */
export const HOUSEHOLD_ACCESS_LEVELS = ["read_write", "read_only"] as const;
export type HouseholdAccess = (typeof HOUSEHOLD_ACCESS_LEVELS)[number];

/** STS's floor, and therefore the session length (HD-3): a removed member loses access within it. */
export const HOUSEHOLD_CREDENTIALS_DURATION_SECONDS = 900;

/**
 * `POST /v1/household/credentials`.
 *
 * The only shape in this contract that carries a secret. It is never persisted, never logged and
 * never reachable from `ai/`; the Rust mirror has a redacted `Debug` and gains `Serialize` only
 * under `cfg(test)`, so no code path can serialise one into a file or a log line.
 *
 * `prefix` is authoritative: the desktop builds every object key under it rather than composing
 * `hh/<hid>/` itself, so one server-side change of layout cannot leave a client writing outside
 * what the session policy allows.
 */
export interface CredentialsResponse {
  readonly access: HouseholdAccess;
  readonly access_key_id: string;
  readonly secret_access_key: string;
  readonly session_token: string;
  /** RFC 3339 UTC, `HOUSEHOLD_CREDENTIALS_DURATION_SECONDS` ahead of the grant. */
  readonly expires_at: string;
  readonly bucket: string;
  readonly region: string;
  /** Trailing slash included, e.g. `hh/<hid>/`. */
  readonly prefix: string;
}

/* ------------------------------------------------------------------------------------------- *
 * Server-side policy numbers
 * ------------------------------------------------------------------------------------------- */

/** Invite lifetime (FR-8). The stored item's TTL attribute is derived from it. */
export const HOUSEHOLD_INVITE_TTL_DAYS = 7;
/** Pending invites one household may hold at once (36.4). */
export const HOUSEHOLD_MAX_PENDING_INVITES = 3;
/** Invites one user may create per day before `rate_limited` (36.4, D-G). */
export const HOUSEHOLD_INVITE_CREATIONS_PER_USER_PER_DAY = 10;
/** The read-only window a lapsed member gets before removal (FR-41, HD-9). */
export const HOUSEHOLD_GRACE_DAYS = 7;
/** Request-body ceiling on every household route, in bytes. */
export const HOUSEHOLD_BODY_MAX_BYTES = 4 * 1024;

/* ------------------------------------------------------------------------------------------- *
 * Errors
 * ------------------------------------------------------------------------------------------- */

/**
 * The closed error union (HD-12), in HD-12's own order.
 *
 * Closed at exactly these eleven. A failure none of them names — a malformed body, an unexpected
 * server fault, an API Gateway rejection, a missing scope — deliberately has NO member here and NO
 * envelope on the wire: the caller reads the HTTP status and reports it through the path it
 * already has (a missing household scope is `reauthentication_required` at the call site, as
 * `billing_client.rs` does for its own scope; an outage is a transport failure). Squeezing those
 * into, say, `household_unsupported_operation` would tell a user their household cannot do
 * something when the truth is that nobody asked it yet.
 *
 * Extending this union is a deliberate, coordinated release on both the TS and the Rust side —
 * the parity test fails until the mirror matches.
 */
export const HOUSEHOLD_ERROR_CODES = [
  /** The caller is in no household, is not in THIS one, or was removed from it. */
  "not_member",
  "already_in_household",
  "household_full",
  "invite_not_found",
  "invite_expired",
  "invite_email_mismatch",
  /**
   * The caller's plan does not include `household_net_worth`. Named for the capability, never a
   * tier (billing AD-12): the copy a surface shows must not tell a paying subscriber they are not
   * premium.
   */
  "premium_required",
  /** The caller's household access is read-only: a `grace` member, or an archived household. */
  "household_read_only",
  /** Client-only: multi-device sync is off or frozen, so a household cannot be joined or left. */
  "household_requires_sync",
  /** Client-only: wipe, restore, import and dataset copy are refused on a household dataset. */
  "household_unsupported_operation",
  "rate_limited",
] as const;
export type HouseholdErrorCode = (typeof HOUSEHOLD_ERROR_CODES)[number];

/**
 * The two codes the household API never emits: both are refusals the desktop makes locally,
 * before any request (FR-3, FR-4, 36.8), which is why they carry no HTTP status below.
 */
export const HOUSEHOLD_CLIENT_ONLY_ERROR_CODES = [
  "household_requires_sync",
  "household_unsupported_operation",
] as const;
export type HouseholdClientOnlyErrorCode =
  (typeof HOUSEHOLD_CLIENT_ONLY_ERROR_CODES)[number];
export type HouseholdServiceErrorCode = Exclude<
  HouseholdErrorCode,
  HouseholdClientOnlyErrorCode
>;

/**
 * The envelope every household refusal is stated in. Flat on purpose: no code carries a member of
 * its own, so a surface resolves its EN/FR copy from `code` alone and `message` — a fixed English
 * support sentence — is never rendered and never carries a submitted value, an email, a display
 * name or an object key (NFR-5).
 *
 * `code` is the SERVICE half of the union: the two client-only codes describe a refusal the
 * desktop makes before any request, so a dispatcher that tried to put one on the wire is a
 * compile error rather than a confusing response.
 */
export interface HouseholdError {
  readonly code: HouseholdServiceErrorCode;
  readonly message: string;
  readonly request_id: string;
}

export interface HouseholdErrorResponse {
  readonly error: HouseholdError;
}

/**
 * The HTTP status each service-emitted code is returned with.
 *
 * `premium_required` is 403 and never 401, so no client reads a plan limitation as an expired
 * session (billing AD-12). `invite_expired` is 410 rather than 404: the invite existed, which is
 * what lets the UI say "that invitation expired" instead of "we cannot find it".
 */
export const HOUSEHOLD_ERROR_HTTP_STATUS = {
  not_member: 403,
  already_in_household: 409,
  household_full: 409,
  invite_not_found: 404,
  invite_expired: 410,
  invite_email_mismatch: 403,
  premium_required: 403,
  household_read_only: 403,
  rate_limited: 429,
} as const satisfies Record<HouseholdServiceErrorCode, number>;

/**
 * Whether re-sending the same request unchanged could plausibly succeed. It is declared here, in
 * the contract, rather than derived by each side, because it becomes `AppError::Household`'s
 * `recoverable` on the desktop and a retry decision in the client: two independent derivations
 * would eventually disagree about the same refusal.
 *
 * Only `rate_limited` recovers on its own. Every other code describes a state a user has to
 * change — pay, be invited, leave, renew, turn sync on — so offering a retry would be a lie.
 */
export const HOUSEHOLD_RECOVERABLE_ERROR_CODES = ["rate_limited"] as const;

export function isHouseholdErrorCode(
  value: unknown,
): value is HouseholdErrorCode {
  return (
    typeof value === "string" &&
    (HOUSEHOLD_ERROR_CODES as readonly string[]).includes(value)
  );
}

/**
 * Maps a wire code onto the closed union, or `null` for one this build has never heard of.
 *
 * `null` rather than a nearest neighbour, which is where every other contract in the repo
 * degrades to `unavailable`: this union has no "something went wrong" member, and every code it
 * does have makes a specific claim about the household or the plan. Reporting an unknown refusal
 * as `not_member` would tell someone they had been removed, and as `premium_required` would send a
 * paying subscriber to the pricing page. The caller still knows the failure is a household one —
 * the envelope type is preserved — and renders its own household-shaped fallback.
 */
export function toHouseholdErrorCode(
  value: unknown,
): HouseholdErrorCode | null {
  return isHouseholdErrorCode(value) ? value : null;
}

export function isHouseholdErrorRecoverable(code: HouseholdErrorCode): boolean {
  return (HOUSEHOLD_RECOVERABLE_ERROR_CODES as readonly string[]).includes(
    code,
  );
}

/**
 * Every API Gateway–owned rejection on the household API, mapped the way billing's and the
 * account API's are (billing AD-13).
 *
 * `code: null` is the point: these are the failures the closed union cannot name, so the gateway
 * returns a status and no envelope, and the client reclassifies. `ACCESS_DENIED` is the
 * insufficient-scope 403, which the desktop reads as `reauthentication_required` because a token
 * refresh cannot add a scope a session was never granted.
 */
export const HOUSEHOLD_GATEWAY_RESPONSES = {
  UNAUTHORIZED: { status: 401, code: null },
  ACCESS_DENIED: { status: 403, code: null },
  EXPIRED_TOKEN: { status: 401, code: null },
  MISSING_AUTHENTICATION_TOKEN: { status: 401, code: null },
  THROTTLED: { status: 429, code: "rate_limited" },
  REQUEST_TOO_LARGE: { status: 413, code: null },
  DEFAULT_4XX: { status: null, code: null },
  DEFAULT_5XX: { status: 503, code: null },
} as const satisfies Record<
  string,
  { readonly status: number | null; readonly code: HouseholdErrorCode | null }
>;
export type HouseholdGatewayResponseType =
  keyof typeof HOUSEHOLD_GATEWAY_RESPONSES;

/* ------------------------------------------------------------------------------------------- *
 * Shared-item projection, format v1
 * ------------------------------------------------------------------------------------------- */

/**
 * `hh/<hid>/members/<sub>/shared` payload (HD-8).
 *
 * This object never reaches the household service or any TypeScript surface: it is written by one
 * member's desktop in personal context and read by the other member's desktop. It is declared
 * here anyway, with the same parity test as the rest, because it is a format two independently
 * released desktop builds have to agree on — exactly the drift the contract exists to prevent.
 * The byte framing around it (sync header + zstd) and the golden tests belong to Story 38.2.
 */
export const HOUSEHOLD_PROJECTION_FORMAT_VERSION = 1;

/**
 * What a shared item is. `account` covers assets AND liabilities, because a debt in Nixus is an
 * account whose `item_type` is one of the liability types — the reader derives that, so the
 * projection never has to take a position on what counts as a debt.
 */
export const HOUSEHOLD_PROJECTION_ITEM_KINDS = [
  "account",
  "passive_asset",
] as const;
export type HouseholdProjectionItemKind =
  (typeof HOUSEHOLD_PROJECTION_ITEM_KINDS)[number];

/**
 * One shared account or asset, as its owner's desktop last computed it.
 *
 * Flat with one money member per kind rather than a discriminated union: the publisher recomputes
 * both local tables into one array, the reader sums it, and a flat record round-trips through
 * serde with exact member equality — which is what makes the parity test able to fail on a single
 * renamed member. `householdProjectionItemAmountCents` is the only place the kind-to-money rule
 * lives.
 *
 * `item_type` rather than `type` so the Rust mirror needs no raw identifier; it carries the local
 * `account_type` or `asset_type` verbatim.
 */
export interface HouseholdProjectionItem {
  /** The owner's local row uuid. With `member_sub` and kind it derives the household row's UUIDv5. */
  readonly source_uuid: string;
  readonly kind: HouseholdProjectionItemKind;
  readonly name: string;
  readonly item_type: string;
  /** `null` on a `passive_asset`, which has no institution. */
  readonly institution: string | null;
  /** ISO 4217, `null` on a `passive_asset`: `value_cents` is already in the base currency (D-F). */
  readonly currency: string | null;
  /** Non-null exactly on an `account`. */
  readonly balance_cents: number | null;
  /** Non-null exactly on a `passive_asset`. */
  readonly value_cents: number | null;
  /** RFC 3339 UTC. When the owner's data last changed, so a stale cache can say how stale (UX-DR9). */
  readonly as_of: string;
}

export interface HouseholdProjectionV1 {
  readonly format_version: typeof HOUSEHOLD_PROJECTION_FORMAT_VERSION;
  readonly member_sub: string;
  readonly household_id: string;
  /** RFC 3339 UTC. When this projection was computed, which is not when any item changed. */
  readonly generated_at: string;
  readonly items: readonly HouseholdProjectionItem[];
}

/**
 * The item's contribution in cents, or `null` when the record contradicts its own kind.
 *
 * `null` rather than `0`: a shared item whose money member is missing is a bug on the writer's
 * side, and silently counting it as nothing would quietly understate a household's net worth.
 */
export function householdProjectionItemAmountCents(
  item: HouseholdProjectionItem,
): number | null {
  if (item.kind === "account") return item.balance_cents;
  return item.value_cents;
}

/* ------------------------------------------------------------------------------------------- *
 * Inbox, format v1
 * ------------------------------------------------------------------------------------------- */

/**
 * The immutable messages one member's desktop delivers to the household through
 * `hh/<hid>/inbox/<sub>/<seq>` (HD-8, FR-27).
 *
 * Only the KIND vocabulary is frozen here, because only it is settled: these three names are what
 * `household_outbox` rows carry (Story 39.1) and what the UUIDv5 row identity is derived from.
 * The payload shapes are not declared in this contract — Stories 39.1, 39.2 and 39.4 own them
 * together with their golden tests, and `move_bundle` in particular carries whole rows whose
 * member names no story has fixed yet. Writing them down here would freeze invented names into
 * the one file that is supposed to be the agreed truth.
 */
export const HOUSEHOLD_INBOX_FORMAT_VERSION = 1;

export const HOUSEHOLD_INBOX_MESSAGE_KINDS = [
  /** A personal expense added to the household budget, and every later edit of it (FR-24). */
  "assign_upsert",
  /** "Remove from household budget": deletes the household copy, restorable 30 days (FR-26). */
  "assign_remove",
  /** An account or asset moved in with its history, two-phase (FR-29..FR-32). */
  "move_bundle",
] as const;
export type HouseholdInboxMessageKind =
  (typeof HOUSEHOLD_INBOX_MESSAGE_KINDS)[number];

export function isHouseholdInboxMessageKind(
  value: unknown,
): value is HouseholdInboxMessageKind {
  return (
    typeof value === "string" &&
    (HOUSEHOLD_INBOX_MESSAGE_KINDS as readonly string[]).includes(value)
  );
}

# Story 36.2 — Household wire contract and error envelope

**Cited:** HD-12 (contract, errors, logs), plan Epic H1, HD-3 (brokered credentials), HD-5
(`GET /me`), HD-8 (projection v1 / inbox kinds), HD-9 (grace, removal reasons), NFR-5, NFR-8.
Precedents followed: `packages/shared/src/types/{account,billing}.ts` + their fixtures,
`src-tauri/src/account_contract.rs`, `billing_client.rs`'s TS-source readers.

## Plan (all done)

1. `packages/shared/src/types/household.ts` — `HouseholdMe`, `HouseholdMembership`, `Household`,
   `Member`, `Invite`, `CredentialsResponse`, the four request bodies, `HouseholdError`(+response),
   the closed `HOUSEHOLD_ERROR_CODES` (11, HD-12 order), the status map, gateway responses, policy
   numbers, projection v1 types, inbox v1 kinds. Re-exported from the `@nixus/shared` root.
2. `packages/shared/src/types/household.fixtures.json` — one fully-populated instance per shape;
   the parity hinge both sides read.
3. `household.test.ts` (18 tests) — `Record<keyof T, true>` member locks compared against the
   fixtures, union/status/recoverability/gateway coverage, invariants.
4. `src-tauri/src/household/{mod.rs,client.rs}` — the Rust mirror + 16 parity tests.
5. `error.rs` — `AppError::Household { code, message, recoverable }` → `{"type":"household",…}`.
6. `src/lib/appError.ts` — `HouseholdError`, `isHouseholdError`, `parseAppError` branch.

## Parity mechanism (the approach, recorded as asked)

Three locks around ONE shared fixture file, so neither side can move alone:

- **Member sets.** Rust deserializes each fixture and asserts the re-serialized value equals the
  fixture EXACTLY. A member Rust gained appears in the output and not the fixture; one it lost or
  renamed fails to deserialize (proved: `missing field 'joined_at'`). TypeScript pins the same
  fixture against `Record<keyof T, true>` literals, so a TS rename is a *compile* error plus a
  fixture mismatch (both proved by mutation).
- **Vocabularies.** `client.rs` parses `household.ts` itself (`ts_array`, the reader
  `account_contract.rs`/`billing_client.rs` use) and asserts the error union matches **in order**,
  plus the six other unions and ten policy numbers (`ts_number`). Proved: adding one Rust code
  fails 7 tests.
- **Service/client split.** The HTTP status map is parsed out of the TS source and must equal
  `ERROR_CODES` minus `CLIENT_ONLY_ERROR_CODES` on the Rust side.

## Auto-decisions

- **Inbox v1: kinds frozen, payloads deferred.** HD-8/38.2 enumerate projection v1's members
  exactly, so it is in. Inbox payloads are not: only the three kind names are settled (39.1), while
  `move_bundle`'s body is specified at "rows with source uuids + category mapping" granularity,
  whose member names 39.1/39.4 own together with their golden tests. Inventing them here would
  freeze guesses into the agreed-truth file. `HOUSEHOLD_INBOX_MESSAGE_KINDS` +
  `HOUSEHOLD_INBOX_FORMAT_VERSION` ship now.
- **Union stays at exactly 11.** No `validation`/`unauthorized`/`unavailable` member. A failure the
  union cannot name carries NO envelope: the client reads the status and uses its existing
  transport/auth path (missing scope → `reauthentication_required` at the call site, per the 36.1
  ledger line). `HOUSEHOLD_GATEWAY_RESPONSES` therefore maps every entry but `THROTTLED` to
  `code: null`. 36.3 extends the union additively if its dispatcher needs to state one.
- **Unknown code → `null`, not a neighbour.** Unlike billing/account (`unavailable`), this union
  has no neutral member; degrading would claim removal or a plan gap. The error still reports as
  `household`, so nothing renders the generic message.
- **`recoverable` is contract-derived** (`HOUSEHOLD_RECOVERABLE_ERROR_CODES` = `rate_limited`
  only), mirrored by `household::client::is_recoverable`, and `parseAppError` overrides the
  envelope's flag for a known code.
- **No locale keys in this story.** The 36.1 guard retires `settings.aboutLimitSingleUser` the
  moment a `household.*` key exists; the EN/FR map (`householdMessageKey`) therefore lands with the
  first household UI story (36.8/36.10), which must also update that claim in en+fr.
- **Membership carries no duplicate.** `HouseholdMembership = { household, member_sub, members }`
  with `member_sub` indexing `members` (`householdMemberFor` / `member_for_caller`), so a response
  cannot describe one member two ways.
- **Credentials cannot be serialized in production.** `HouseholdCredentialsWire` derives
  `Serialize` only under `cfg(test)` and has a redacted `Debug` (the `VendedCredentials`
  guarantee); `Invite.email` is non-null only for a member of the inviting household.
- **Rust mirror lives in `household/client.rs`** (spine HD-12 wording) under
  `src-tauri/src/household/` (story wording); `#![allow(dead_code)]` scoped to the module with the
  reason, since H1 ships before its 36.3/36.6/36.8 callers.
- Flat projection item (`balance_cents`/`value_cents` nullable, `item_type` not `type`) rather than
  a tagged union: exact serde round-trip is what makes the parity test sharp.

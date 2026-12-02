# Story 36.6 — Sync scope: one engine, two kinds of mailbox

HD-2 (scope seam), HD-3 (brokered household session), HD-6 (installs carry a `member_sub`, read
by 36.7), AD-6 (prefix layout), AD-7 (pin + identity-pool vend), AD-14 (gated vend).

## Plan (built)

1. **`sync/scope.rs`** — `SyncScope::Account { identity_id } | Household { household_id }`, the
   only place the two mailboxes differ. Supplies three of HD-2's four items:
   - `prefix_root()` → `acct/<id>/` | `hh/<hid>/`;
   - `ScopeCredentialSource` (trait) with `IdentityPoolCredentialSource` (the existing pinned
     vend, **through `SyncGate::vend`**) and `HouseholdCredentialSource` (the brokered session);
   - `owner_claim()` / `verify_owner_object()` — user-pool `sub` vs `household:<hid>`.
   HD-2's fourth item, the registry overlay, is Story 36.7's.
2. **`household/client.rs`** — the HTTP half: base URL, route table, call-time Bearer token from
   `commands/auth.rs` checked against `HOUSEHOLD_SCOPE`, one refresh-and-retry on `401` only,
   `POST /v1/household/credentials`. Still the only file naming the household API.
3. **`household/credentials.rs`** — the in-memory holder of the brokered session: coalesced
   re-broker, refresh once 80 % of the session's own lifetime has elapsed, redacted `Debug`,
   no `Serialize`/`rusqlite`/`std::fs`/keyring.
4. **`sync/tests_scope_guard.rs`** — CI source guard: no file under `sync/**` except `scope.rs`
   may name a scope variant (qualified, braced or glob-imported).

## Auto-decisions (unattended; no human asked)

- **The pin refusal is the *same value* in both scopes.** A household `owner` naming another
  household returns `AuthError::PinMismatch { field: OwnerSub }` — the account path's own error —
  so `SyncFault::code() == "account_mismatch"` and the manager's existing mapping gives state
  `error` and the persisted `OwnerMismatch` freeze with no new wiring. A household-specific
  variant would have had to be threaded through `code()`, `retryable()`, `recoverable()` and the
  state match to arrive at the same place, and until it was would arrive somewhere else. The test
  asserts equality with the account fault, so they cannot diverge later.
- **A household `owner` pins the household, not its creator** (`household:<hid>`, prefixed so it
  can never collide with a user-pool `sub`). Pinning a person would make the second member's
  first sync look exactly like the refusal this check exists to produce.
- **The identity-pool source calls `SyncGate::vend`, never `current_pinned`.** AD-14 covers the
  vend itself, and `tests_gate_boundary.rs` caught the first draft doing it directly.
  `ScopeCredentialError::Account` therefore carries `GatedError`, not `AuthError`.
- **The refresh margin is a fraction of the session's lifetime (80 %), not a fixed number of
  seconds.** HD-3's session is 900 s; personal sync's 300 s margin would be a third of it, and a
  later duration change would silently invalidate a hard-coded one. 720 s of 900 s, pinned by a
  test at 719/720.
- **`POST /credentials` sends `{}`.** The contract has no request type — membership, status and
  entitlement are all read from the token's subject — and a well-formed empty object is what the
  36.5 dispatcher's body parse can read either way. Recorded in the ledger for 36.5.
- **Both sides of the prefix are checked.** The broker's `prefix` is authoritative, but it must
  equal the scope's `prefix_root()`, so a broker answering with another household's prefix is a
  refusal rather than a cross-household write. Same check on the vend's `identity_id`.
- **Statuses without an envelope only yield a code when the contract maps one unambiguously**
  (404/410/429). A bare `403` yields `code: None`: three codes share it and guessing one would
  claim something about the plan or the membership the server did not say.
- **`ScopeCredentialError` keeps the two vocabularies apart** (`GatedError` vs
  `CredentialsError`): an identity pool is not a membership broker, and flattening them would
  force one to be reported as the other.
- **Dead code is marked item by item** (`// First caller: Story 36.7.`), per `sync/mod.rs`'s rule,
  rather than with a subtree-wide allow.

## Gates run (once, per the speed policy)

`cargo test sync::` → 593 passed (includes both simulator cases and the new guard);
`cargo test household::` → 31; `cargo test cloud_link::` → 2 (networked-module allowlist);
`cargo clippy --all-targets -- -D warnings` → clean; `cargo fmt --check` → clean.
Personal sync behaviour is unchanged: no existing sync file was edited except `mod.rs`
(two module lines) and `tests_auth_boundary.rs` (two new guards).

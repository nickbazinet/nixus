---
title: 'Implementation Plan — Nixus Household'
date: 2026-12-02
spine: ARCHITECTURE-SPINE.md
prd: ../../prds/prd-household-2026-12-02/prd.md
status: draft
---

# Implementation Plan — Nixus Household

The binding rules are in [ARCHITECTURE-SPINE.md](ARCHITECTURE-SPINE.md) (HD-1 to HD-13). This plan
orders the work. **Stories exist:** [`../../epics-household.md`](../../epics-household.md) (Epics 36–40; mapping in its frontmatter). **Visual contract:** [`../../ux-designs/ux-household-2026-12-02/README.md`](../../ux-designs/ux-household-2026-12-02/README.md).

Two properties shape the order: **isolation is proven before any user data is shared** (the broker
and its isolation matrix land before the desktop can reach `hh/*`), and **nothing deletes personal
data until the two-phase move is simulator-proven**.

## Order

```
Phase 0 ──► H1 ──┬─► H2 ──► H3 ───────────────┐
                 │                             ├─► H6 ──► H7 ──► H8 ──► H9
                 └─► H4 ──► H5 ────────────────┘
```

- H1 (contract) gates everything.
- H2 (service) and H4 (sync scope) run in parallel — disjoint trees (`apps/api-household`, `infra/**` vs `src-tauri/src/sync/**`).
- H5 (desktop lifecycle + switcher) needs H2's endpoints and H4's scope.
- H3 (lapse) needs H2; it must be done before any beta user can lapse.
- H6 (shared items + common net worth) and H7 (inbox: assign + move) need H5. H7 is the riskiest epic.
- H8 polishes module scope + AI; H9 is release.

Rough size (one dev, focused): Phase 0 ½ wk · H1 ½ wk · H2 2 wk · H3 1 wk · H4 2 wk · H5 2 wk · H6 1½ wk · H7 2½ wk · H8 1 wk · H9 1 wk ≈ **14 weeks**, ~9 with H2∥H4 and H3∥H5.

## Phase 0 — Prerequisites (owner)

- Confirm PRD §9 defaults (D-A … D-G).
- Stripe: confirm `household_net_worth` is in **both** Classic and Advance Product metadata (fixtures already do; verify live).
- Cognito: add `nixus-api/household` to the `nixus-api` resource server (read current scopes, merge, submit full list); add to `COGNITO_SCOPES`. Existing sessions lack it → `reauthentication_required` on first household call (expected; copy for it in H5).
- SSM `SecureString` for the invite-email HMAC key.
- OIDC deploy bootstrap for `nixus-household` (api-bedrock/billing precedent; no static keys).
- Supersession notes in the documents listed in PRD §8 **before** code lands (so doc-grep guards don't fail on arrival).
- **Exit:** scope live, Stripe verified, bootstrap role exists, docs annotated.

## Epic H1 — Contract

- `packages/shared/src/types/household.ts`: `HouseholdMe`, `Household`, `Member` (`status active|grace|removed`), `Invite`, `CredentialsResponse` (`access: read_write|read_only`, `expires_at`, `prefix`), projection v1 and inbox v1 payload types, closed `HouseholdErrorCode` union (HD-12).
- Rust mirror (`household/client.rs` types) + parity test both ways.
- `AppError::Household { code, message, recoverable }`; frontend narrowing in `src/lib/appError.ts`.
- **Depends on:** Phase 0.

## Epic H2 — Household service (`apps/api-household`, stack `nixus-household`)

- **Template:** Regional REST API, Cognito authorizer requiring `nixus-api/household` on all routes; `ApiMapping` `v1/household`; `HouseholdTable` (PITR, Retain, TTL on invites); `HouseholdMemberRole` (trust: the Lambda role only, `sts:TagSession`; permissions conditioned on `${aws:PrincipalTag/household_id}` / `member_sub`, HD-3); Lambda role: table RW, billing table **read** (canonical path), `cognito-idp:AdminGetUser` on the pool, `sts:AssumeRole` on the member role, `s3:PutObject` on `hh/*/owner`, `s3:DeleteObject` on `hh/*/members/*` and `hh/*/inbox/*`; throttles; 14-day logs; alarms; $10 budget.
- `infra/sync/template.yaml`: **export** bucket ARN only. Template test: identity-pool role never names `hh/`.
- **Routes:** `GET /me` · `POST /` (create) · `POST /invites` · `DELETE /invites/{id}` · `POST /invites/{id}/accept` · `POST /invites/{id}/decline` · `POST /leave` · `DELETE /members/{sub}` · `POST /credentials`.
- `lib/table.ts` sole key composer; transactional create/accept/leave/remove with `max_members` + `version` checks (HD-5); HMAC email lookup; same response on invite whether or not an account exists; per-user rate limits (D-G).
- `lib/sts.ts`: session policy builder (pure function, unit-tested against IAM policy simulator fixtures), 900 s.
- Logging allow-list serializer + "no personal data" test (api-account precedent).
- CI `household-ci.yml`: PR verify, deploy on `master` via `production`.
- **Gates:** HD-13 isolation matrix (live, scripted like `infra/sync/live-two-account-test.py`); one-household-per-user race test; cap race test (two concurrent accepts into a 1-slot household).
- **Depends on:** H1.

## Epic H3 — Lapse lifecycle

- Billing webhook: emit `entitlement.changed` to EventBridge after commit (additive, best-effort; billing tests assert failure to emit never fails the webhook).
- `functions/lifecycle.ts`: event consumer (active→grace, grace→active), daily sweep (re-check + remove past grace), removal transaction + projection/inbox deletion, last-member archive (HD-9).
- `credentials` returns `read_only` for `grace`.
- **Gates:** lifecycle tests incl. "removed with no client ever calling"; event-lost case caught by sweep; regain-within-grace.
- **Depends on:** H2.

## Epic H4 — Sync scope (desktop, `src-tauri/src/sync/**`)

- `sync/scope.rs`: `SyncScope` (prefix root, credential source trait, pin, registry overlay) — HD-2.
- Credential source trait extracted from `sync/auth.rs`; identity-pool implementation unchanged; household implementation stubbed against H1 types (real client in H5).
- Pin: `owner` = `household:<hid>` verification; mismatch → `error` like today.
- Roster entries `{install, member_sub}` in household scope (HD-6).
- Registry overlay: chat LocalOnly, config allow-list, `net_worth_snapshots` natural key by date (HD-7); per-scope classification tests.
- Read-only mode: `ActiveDataset::write` refuses with `household_read_only` when the scope reports read-only.
- Simulator: household scope, 2 members × 2 installs.
- CI source guard: no scope matching outside `scope.rs`.
- **Depends on:** H1.

## Epic H5 — Desktop household lifecycle and switcher

- `DatasetKind::Household { household_id }`, `datasets.json` migration (additive), `authorize_selection` rule (HD-1); refuse wipe/restore/import/copy on household datasets.
- `household/client.rs` (HTTP, call-time token from `commands/auth.rs`), `household/credentials.rs` (in-memory, refresh at 80 %).
- `household/lifecycle.rs`: create (new dataset + starting budget choice FR-15; first device publishes snapshot), accept (bootstrap from `snap/LATEST`), second-computer discovery on sign-in (FR-10), leave/removed → local copy (HD-10), idempotent.
- Commands: `household_status`, `household_create`, `household_invite`, `household_revoke_invite`, `household_accept`, `household_decline`, `household_leave`, `household_remove_member`; event `household:status`.
- Block disabling personal sync while a member (D-A).
- Frontend: `hooks/useHousehold.ts`, `queryKeys.household.*`; header **Personal | Household** switcher (always-mounted → update every Playwright spec's mock); `/settings/household` (create, invite, members, pending invites, leave/remove, grace banner); invite-received card on Home; nav filtering by dataset kind (FR-12).
- **Depends on:** H2, H4.

## Epic H6 — Shared items and common net worth

- Migration: `share_with_household` on `accounts`, `passive_assets` (synced LWW); registry updates.
- `household/projection.rs` (format v1, golden tests); `household/publisher.rs` projection loop (debounced, hash-compare, CAS PUT).
- Household side: fetch partners' projections on household open + each sync cycle → `household_contribution_cache`; purge non-members.
- Household net worth: `db/net_worth.rs` gains contribution inclusion **only when scope is household** (passed in by the command, `db/` stays dataset-unaware); three-section breakdown; snapshot breakdown includes per-member totals.
- UI: share toggle + "Shared with household" badge on account/asset rows and forms; household Net worth page sections; personal Home **Household summary** card from a LocalOnly cache written on switch-out (FR-37).
- **Depends on:** H5.

## Epic H7 — Inbox: assigned expenses and moves (highest risk)

- `household_outbox` (LocalOnly, personal DB) written in the user action's transaction; publisher drains to `inbox/<sub>/<seq>`; ack watcher.
- `household_links` (personal DB, synced across own computers): `source_expense_uuid → household_id, status`.
- `household/ingest.rs`: inbox → captured writes with UUIDv5 identities at explicit insert sites; ack write; idempotent re-ingest.
- **Assign** (FR-25/26): add/edit/remove messages; category picker; badges; delete-original prompt.
- **Move** (FR-29..32): bundle builder (account + expenses + income + recurring templates + stock holdings; asset + holdings), category mapping, cross-ledger transfer conversion (FR-31), review screen with the personal-net-worth consequence (D-B), two-phase delete after ack.
- **Duplicate prompt** (FR-33): match heuristic on household open; "remove my personal copy" = captured delete.
- **Gates:** simulator cases (double ingest, reordered/duplicated inbox, crash between phases, move while partner edits the moved account) — 0 loss, 0 duplicates at quiescence.
- **Depends on:** H5 (H6 not required; can run in parallel with H6 if staffed).

## Epic H8 — Module scope and AI

- Projects in household (FR-11): verify contributions/earmarks reference only household accounts; budget-category↔project link.
- AI: household-scope tool additions for contributions (HD-11); chat private (already by overlay); Home widgets shared; prompt copy "You're viewing Household".
- "Changed by <member>" cue (HD-6).
- **Depends on:** H6, H7.

## Epic H9 — Release

- Privacy Policy, Terms, README, `settings.aboutLimitSingleUser` EN/FR, pricing page copy (web `en.ts`/`fr.ts`), account app if it lists plan features.
- Full Playwright suite green with the switcher mocked everywhere; isolation matrix re-run against production.
- Runbook `docs/runbooks/household-operations.md`: support erasure, manual removal, archived households, reading `EVENT#` history.
- Beta flag: household UI hidden unless `household_net_worth` present (already true by gate) + internal cohort first.
- `docs/project-context.md`: add household rules (dataset kind, scope guard, publish-not-replicate, Playwright mock rule).
- **Depends on:** all.

## Top risks

| Risk | Mitigation |
| --- | --- |
| Two-phase move edge cases lose or double data | Simulator gate before any delete path ships; deletes are restorable 30 days |
| STS session-policy bug widens access | Defence in depth via principal-tag conditions on the role itself; live isolation matrix is release-blocking |
| Household freshness feels stale (sync only while open) | Projections and inbox are view-independent; ≤10 s catch-up on open; revisit second actor post-beta |
| Existing sessions lack the new scope | Reauth prompt copy; scope added in Phase 0 before the desktop ships calls |
| Partner data on a lapsed member's disk after removal | Accepted by design — they keep a copy of the *household* ledger (FR-39); partner's projections are purged from their cache |
| Billing event not delivered | Daily sweep re-reads entitlements |

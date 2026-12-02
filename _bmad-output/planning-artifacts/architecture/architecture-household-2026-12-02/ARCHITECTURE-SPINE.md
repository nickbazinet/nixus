---
name: 'Nixus Household'
type: architecture-spine
purpose: build-substrate
altitude: feature
paradigm: 'A co-owned household dataset replicated by the existing sync engine under a membership-brokered prefix, plus single-writer published projections from each personal ledger'
scope: 'Two Nixus Cloud members share a household ledger, shared personal items, a shared budget and common net worth — PRD prd-household-2026-12-02'
status: draft
created: '2026-12-02'
updated: '2026-12-02'
binds: [FR-1..FR-44, NFR-1..NFR-8]
sources:
  - ../../prds/prd-household-2026-12-02/prd.md
  - ../architecture-multi-device-sync-2026-10-13/ARCHITECTURE-SPINE.md
  - ../architecture-billing-2026-11-18/ARCHITECTURE-SPINE.md
  - ../architecture-cloud-profile-billing-2026-11-17/ARCHITECTURE-SPINE.md
  - ../architecture-nixus-2026-08-18/ARCHITECTURE-SPINE.md
companions:
  - IMPLEMENTATION-PLAN.md
---

# Architecture Spine — Nixus Household

## Design Paradigm

**A household is just another dataset, with a different key to the mailbox.** The sync engine is
already a multi-writer merge engine (HLC per-field LWW, balance set+delta, tombstones, N-install
convergence simulator). Two members' computers are, to that engine, simply more installs writing
to one log. What is new is *who may hold the key*: the personal prefix is keyed by Cognito identity
and needs no server, but household access depends on **membership and on the other person's
subscription**, which no IAM policy variable can express. So access to the household prefix is
brokered by a small membership service; the data path stays device ↔ S3.

What the partner may see from a **personal** ledger is never replicated from it. The owning device
**publishes a read-only projection** (shared items) and **delivers one-way messages** (assigned
expenses, moves) into household space. The personal ledger itself never leaves its owner's prefix.

```text
Device (member A)                                   AWS
┌──────────────────────────────┐
│ Personal dataset (cloud)      │──sync (identity pool)──► s3://nixus-sync/acct/<identity-id>/   (unchanged)
│   share flags, outbox ────────┼──publisher─────────────► s3://nixus-sync/hh/<hid>/members/<sub>/shared
│                               │                         s3://nixus-sync/hh/<hid>/inbox/<sub>/<seq>
│ Household dataset (new kind)  │──sync (brokered creds)─► s3://nixus-sync/hh/<hid>/{owner,roster,head,log,snap,blob}
└──────────────────────────────┘                    ▲
          │  access token (nixus-api/household)     │ STS AssumeRole + session policy (15 min)
          └──────────────► nixus-household API ─────┘──reads──► billing ENTITLEMENT (canonical read)
                           (membership, invites,              ◄── EventBridge: entitlement.changed
                            credentials, lifecycle)
```

```text
apps/api-household/                    # new SAM stack `nixus-household`, mapped at v1/household
  src/functions/api.ts                 # single entry, route dispatch (bedrock/billing precedent)
  src/functions/lifecycle.ts           # EventBridge consumer + daily sweep
  src/handlers/{me,household,invites,members,credentials}.ts
  src/lib/{table,entitlement,identity,sts,s3-pin,errors,validation,logging}.ts
apps/desktop/src-tauri/src/
  household/
    mod.rs          # public surface: HouseholdHandle, HouseholdStatus
    client.rs       # nixus-household HTTP client (only file that names the API)
    credentials.rs  # brokered credential source for the sync ObjectStore (in-memory only)
    lifecycle.rs    # create/join/discover/leave/removed → dataset operations
    publisher.rs    # personal-side: shared-item projection + outbox drain
    ingest.rs       # household-side: inbox → household ledger via captured writes
    projection.rs   # projection format (frozen, versioned)
  sync/scope.rs     # NEW: SyncScope { Account | Household } — prefix root, pin, registry overlay
  commands/household.rs
  db/household.rs   # share flags, outbox, links, contribution cache
packages/shared/src/types/household.ts # wire contract + closed error union
```

## Inherited Invariants

| Inherited | From | Binds here |
| --- | --- | --- |
| AD-1 One dataset = one directory + one SQLite file; `db/` never dataset-aware | Local Profiles (2026-08-18) | The household ledger is a **separate dataset file**; no `household_id` column in any data table |
| AD-6 One active dataset; hot-swap emits `dataset:switched` | Local Profiles | Household view **is** activating the household dataset (FR-35/36). No ATTACH, no second view connection |
| AD-12 Cloud dataset authorized by Cognito `sub` | Local Profiles | A household dataset is bound to the local member's `sub` **and** a `household_id`; it opens only for that `sub` |
| sync AD-1..AD-5, AD-11, AD-12 merge/apply/identity/FK rules | Multi-device sync | Reused **unchanged** for the household scope |
| sync AD-6 object layout and CAS rules | Multi-device sync | Same layout under `hh/<household-id>/`; `roster` entries gain `member_sub` in household scope only (HD-6) |
| sync AD-7 identity-pool credentials, `acct/${sub}/*` | Multi-device sync | Untouched. The identity-pool role must never gain `hh/*` (HD-3 gate) |
| sync AD-14 gate before every network op | Multi-device sync | Household scope gates on `household_net_worth` **and** `multi_device_sync` locally, and the broker enforces server-side (HD-4) |
| sync AD-17 sync infrastructure is compute-free | Multi-device sync | **Declared departure, scoped (HD-3):** the `nixus-sync` stack stays compute-free; household compute lives in a **separate** stack and sits only in the credential path, never the data path |
| billing AD-1 capabilities only, tiers are labels | Billing | Every household gate reads `household_net_worth`; no code tests a tier |
| billing AD-4 one canonical entitlement read path | Billing | The broker reads `ENTITLEMENT` through that path (api-bedrock precedent), never caches it as its own truth |
| billing AD-10 device-run gates on signed statement; no broker in the sync path | Billing | **Declared departure, scoped (HD-4):** cross-user data access must be gated server-side, because a patched client would otherwise read *another person's* data — the accepted residual risk of billing AD-10 ("own data, own prefix") does not hold here |
| billing AD-11 downgrade at period end; nothing deleted by billing events | Billing | Grace and removal (HD-9). **One declared exception:** the lapsed member's *published projection* of their own personal items is deleted on removal (privacy-protective; their source data is untouched) |
| profile AD-11 one writer per entity | Cloud profile | The household table has exactly one writer: the `nixus-household` Lambda |
| AD-16 Sync never blocks; `AppError::Sync` | Multi-device sync | New `AppError::Household { code, message, recoverable }`, narrowed on the frontend like `Sync` |

## Invariants & Rules

### HD-1 — The household ledger is a new dataset kind, not new tables

- **Binds:** FR-11, FR-13, FR-35
- **Prevents:** A `household_id`/`owner` column threaded through 30 tables; `db/` becoming tenancy-aware; a second merge engine.
- **Rule:** `DatasetKind` gains `Household { household_id }`. `Dataset.cognito_sub` is the **local member's** `sub`. Same migrations, same `db/` code, same pages. `authorize_selection` opens a household dataset only if `cognito_sub == current_subject()` **and** the member status (HD-5) is not `removed`. Danger-zone wipe, backup **restore/import**, and dataset copy are refused for household datasets (`household_unsupported_operation`); backup **export** is allowed.

### HD-2 — Sync gains a scope; the engine does not fork

- **Binds:** FR-10, FR-13, FR-36, NFR-2
- **Prevents:** Copy-pasting the sync actor; household-specific merge semantics drifting from personal.
- **Rule:** `sync/scope.rs` defines `SyncScope::Account { identity_id } | Household { household_id }`, derived from the active dataset's kind. The scope supplies exactly four things: (1) prefix root (`acct/<id>/` vs `hh/<hid>/`); (2) the credential source (identity pool vs `household::credentials`); (3) the pin check (`owner` holds the user-pool `sub` vs `household:<hid>`); (4) a **registry overlay** (HD-7). Everything else — capture, apply, segment, snapshot, retention, simulator — is scope-agnostic. A source guard fails CI if `sync/**` outside `scope.rs` matches on the scope variant.

### HD-3 — Household access is brokered; the data path stays direct

- **Binds:** FR-2, FR-42, NFR-1
- **Prevents:** A server in the read/write path; long-lived household credentials; the personal identity-pool role reaching household data; membership revocation that never takes effect.
- **Rule:**
  - `POST /v1/household/credentials` (access token, scope `nixus-api/household`) checks membership + member status + entitlement, then `sts:AssumeRole` into `HouseholdMemberRole` with a **session policy** scoped to `arn:…:nixus-sync-…/hh/<hid>/*` (and `s3:ListBucket` with `s3:prefix = hh/<hid>/`). Duration **900 s** (the STS minimum), so revocation lags at most 15 minutes. `read_write` for `active`, `GetObject`/`ListBucket` only for `grace` (HD-9).
  - Session tags `household_id`, `member_sub`; the role's permission policy additionally conditions every statement on `s3:prefix`/resource matching `hh/${aws:PrincipalTag/household_id}/*`, so a broker bug in the session policy alone cannot widen access.
  - Within `hh/<hid>/`, `members/<sub>/` and `inbox/<sub>/` are writable only when `<sub>` = `${aws:PrincipalTag/member_sub}` (single-writer projections and inboxes, HD-8).
  - Credentials live only in memory on the device and are never persisted, logged, or reachable from `ai/`.
  - Same bucket as personal sync (one bucket, one budget, one lifecycle policy). `nixus-sync` exports the bucket ARN; `nixus-household` imports it. The identity-pool role in `infra/sync/template.yaml` is unchanged and a template test asserts it never names `hh/`.

### HD-4 — Gating: server-side for access, device-side for UX

- **Binds:** FR-1..FR-4
- **Prevents:** A patched client reading a partner's data after a lapse; tier names in code; a household that starts without sync.
- **Rule:** The broker refuses `credentials`, `create`, `invite`, `accept` unless the caller's entitlement grants `household_net_worth` (canonical read, billing AD-4) — refusal is `premium_required` (HTTP 403, billing AD-12 meaning "your plan does not include this capability"). The desktop additionally checks the signed statement (billing AD-9) for `household_net_worth` and `multi_device_sync` and checks personal sync `link_state` is linked and not frozen before offering create/accept (FR-3) — a **UX** precondition, not a security boundary. Disabling personal sync while a member is refused with `household_requires_sync` (D-A).

### HD-5 — Membership lives in one table with one writer

- **Binds:** FR-5..FR-10, FR-38..FR-41
- **Prevents:** A user in two households; a household over its cap; two writers to membership.
- **Rule:** `HouseholdTable` (PITR, `Retain`), keys composed only in `lib/table.ts`:
  - `HOUSEHOLD#<hid> / META` — name, `max_members` (2), `status active|archived`, `version`.
  - `HOUSEHOLD#<hid> / MEMBER#<sub>` — display name, `joined_at`, `status active|grace|removed`, `grace_ends_at`.
  - `USER#<sub> / MEMBERSHIP` — `household_id`; created with `attribute_not_exists` ⇒ one household per user.
  - `HOUSEHOLD#<hid> / INVITE#<iid>` and `INVITEE#<hmac(email)> / INVITE#<iid>` — inviter, expiry (TTL), status.
  - `HOUSEHOLD#<hid> / EVENT#<ts>#<id>` — membership audit (subs, action, reason; no PII).
  - Create, accept, leave and removal are each **one `TransactWriteItems`** that also condition-checks `META.version` and the member count against `max_members`.
  - The invitee email is resolved server-side via `cognito-idp:AdminGetUser(sub)` (verified email only); stored and looked up only as `HMAC-SHA256(server_key, lower(trim(email)))` (key in SSM `SecureString`). Invite creation returns the same response whether or not the address has an account (FR-7).
  - The household id is a server-generated UUIDv4. On create, the broker writes `hh/<hid>/owner` (`If-None-Match: *`, content `household:<hid>`) — the only S3 write the Lambda may make besides projection deletion (HD-9).

### HD-6 — Members are installs; attribution is a roster fact

- **Binds:** FR-14
- **Prevents:** A wire-format change to every message; "changed on another device" being wrong when the other device is another person.
- **Rule:** In household scope, a `roster` entry is `{ install, member_sub }`. The "changed by" cue resolves `sync_field_state.install → member_sub → display name` (from `GET /me`). Attribution is trusted within the household (any member could misattribute only to their own household); it is display-only and never an authorization input.

### HD-7 — A registry overlay keeps private things private inside the household

- **Binds:** FR-16, FR-12
- **Prevents:** Your AI chats replicating to your partner; per-computer config leaking; snapshot double-counting.
- **Rule:** `SyncScope::Household` overlays `registry.rs`: `chat_conversations`, `chat_messages` → `LocalOnly`; `config` → `Synced` only for an **allow-list** of household keys (default deny, the inverse of the personal deny-list); new tables `household_contribution_cache` → `LocalOnly`. `net_worth_snapshots` in household scope takes a **natural-key identity** UUIDv5 over `(snapshot_date)` (FR-23; also closes the sync spine's deferred "no per-date uniqueness" risk for this scope). Classification tests run per scope; an unclassified table fails both.

### HD-8 — Personal → household is publish or deliver, never replicate

- **Binds:** FR-17..FR-20, FR-24..FR-33, NFR-2
- **Prevents:** The partner holding any part of the personal ledger; a second connection to the household file while personal is active; lost assignments or moves; duplicates when two computers ingest the same message.
- **Rule:**
  - **Share flags** are a new `share_with_household INTEGER NOT NULL DEFAULT 0` column on `accounts` and `passive_assets` (synced LWW across the member's own computers).
  - **Projection (publish):** `household::publisher` runs in the personal context, recomputes the shared-item projection from local tables on change (debounced 30 s), and if its hash changed `PUT`s `hh/<hid>/members/<sub>/shared` (header + zstd JSON, `projection.rs` format v1: items with `source_uuid`, kind, name, type, institution, currency, balance/value cents, `as_of`). Single writer per member; the member's own computers race benignly under `If-Match` CAS — the content is derived from converged data.
  - **Outbox (deliver):** "Add to household budget", its edit/remove, and "Move to household" are written as rows in a `LocalOnly` `household_outbox` table **in the same transaction as the user action**, then uploaded as immutable `hh/<hid>/inbox/<sub>/<seq>` objects. Durable offline (FR-27).
  - **Ingest:** in household context, `household::ingest` reads each member's new inbox objects and applies them through **ordinary captured writes** (so they replicate). Every ingested row's identity is **UUIDv5 over `(member_sub, source uuid, kind)`**, mapped explicitly at the insert site (sync AD-2 natural-key rule) — two computers ingesting the same message create one row. After commit it writes an immutable `hh/<hid>/acks/<sub>/<seq>`.
  - **Move is two-phase:** the publisher deletes the personal originals (captured deletes, restorable 30 days) **only after** observing the ack. A crash between phases yields a temporary duplicate, never a loss. Category mapping is computed at move time and carried in the bundle.
  - Inbox and ack objects are deleted 30 days after ack by the publisher that wrote them.
  - The partner's projections are cached in `household_contribution_cache` (LocalOnly) for offline household view, and purged for any `member_sub` not in the current member list.

### HD-9 — Lapse is a server-side state machine with a 7-day grace

- **Binds:** FR-41, FR-42
- **Prevents:** Removal depending on the lapsed user ever opening the app; the paying partner being punished; billing code learning about households.
- **Rule:**
  - The billing webhook, after its existing `ENTITLEMENT` transaction commits, emits `nixus.billing / entitlement.changed { sub, capabilities, version }` to EventBridge (best-effort, additive; billing stays unaware of households).
  - `lifecycle.ts` consumes it: capability lost on an `active` member → `grace`, `grace_ends_at = now + 7 d`; capability regained on a `grace` member → `active`.
  - A **daily sweep** (EventBridge schedule) re-reads entitlements of all `active`/`grace` members (missed-event safety net) and removes members past `grace_ends_at`.
  - Removal (and voluntary leave) = one transaction: member `removed`, `USER#…/MEMBERSHIP` deleted, `EVENT#` written; then delete `hh/<hid>/members/<sub>/*` and `inbox/<sub>/*` (the declared billing-AD-11 exception). Household log/snapshots are **never** deleted. Last member removed → `META.status = archived`.
  - `credentials` for a `grace` member are read-only (HD-3); the desktop maps this to `household_read_only` and blocks writes at `ActiveDataset::write` for that dataset (no capture into a log that can never publish).

### HD-10 — Leaving produces a local copy, deterministically

- **Binds:** FR-39, FR-40
- **Prevents:** A departing member losing the shared history; a stale household file continuing to try to sync; partial conversion.
- **Rule:** On voluntary leave, or when `GET /me` / `credentials` returns `not_member`, `household::lifecycle` performs one guarded file operation (sync AD-9 swap guard): close the sync connection, copy the household dataset to a new `Local` dataset labelled "Household copy — <date>", clear its sync tables (sync AD-15 unlink semantics), register it, then delete the household dataset directory. If the household view was active, the copy becomes active. Idempotent: re-running after a crash finds either the copy or the original and completes.

### HD-11 — AI reads whatever is active, plus projections — and nothing else

- **Binds:** FR-43, FR-44
- **Prevents:** A household AI tool reaching into the personal file; new AI routing.
- **Rule:** AI tools already read the active dataset. In household scope, `get_net_worth`/`get_accounts` tools additionally include `household_contribution_cache` items, labelled by member. No tool opens another dataset. Routing stays in `ai/backend.rs`; hosted eligibility is the caller's own `hosted_ai`.

### HD-12 — Contract, errors, and logs

- **Binds:** NFR-5, NFR-8
- **Rule:** `packages/shared/src/types/household.ts` holds the wire types and the **closed** error union: `not_member`, `already_in_household`, `household_full`, `invite_not_found`, `invite_expired`, `invite_email_mismatch`, `premium_required`, `household_read_only`, `household_requires_sync`, `household_unsupported_operation`, `rate_limited`. Rust mirror in `household/client.rs` with a parity test. Lambda logging is an allow-list serializer (billing AD-14 pattern): sub, route, status, latency, error code only — never email, display name, household name, or object keys beyond `hid`.

### HD-13 — Verification gates (release-blocking)

- Isolation matrix (live, two households, three users): non-member denied; H1 member denied H2; grace member denied writes; removed member denied after 900 s; identity-pool role denied `hh/*`; member A denied writes to `members/B/*` and `inbox/B/*`.
- Convergence simulator: household scope with 2 members × 2 computers, concurrent edits, duplicated/reordered inbox objects, double ingest, crash between move phases — 0 lost or duplicated rows at quiescence.
- Lifecycle tests: event-driven grace, regain within grace, sweep removal without any client, last-member archive.
- Per-scope registry classification tests; `sync/**` scope source guard.
- Playwright: switcher, create/invite/accept, share toggle, assign, move review, lapse banner, leave → copy. **The header switcher is always-mounted and calls `invoke` on load: every existing spec's mock must handle `household_status`** (project-context testing rule).

## Consistency Conventions

| Concern | Convention |
| --- | --- |
| Naming | Rust `household/*`; commands `household_*`; event `household:status`; tables `household_*`; API `/v1/household/*`; query keys `["household", …]` |
| IDs | `household_id` UUIDv4 (server); ingested rows UUIDv5 `(member_sub, source uuid, kind)`; household snapshots UUIDv5 `(snapshot_date)` |
| Money | `i64` cents, `_cents` suffix, in projection and inbox formats too |
| Formats | Object bytes = sync header (magic, version, `enc_scheme=0`, schema_version, hash) + zstd payload; projection and inbox payload formats versioned and frozen in golden tests |
| Errors | `AppError::Household { code, message, recoverable }` |

## Stack (additions only)

| Name | Version / note |
| --- | --- |
| `apps/api-household` | Node 22 ARM64, single Lambda + lifecycle Lambda, SAM, `BuildMethod: makefile` (pnpm `workspace:*`) |
| AWS SDK v3 | `client-dynamodb`, `client-sts`, `client-s3`, `client-cognito-identity-provider`, `client-ssm` |
| EventBridge | default bus rule on `source = nixus.billing`; schedule rule daily |
| Cognito | new scope `nixus-api/household` on the existing resource server (console change, merged into the full list) |
| Desktop | no new crates; reuses `aws-sdk-s3`, `uhlc`, `uuid` v5, `zstd`, `reqwest` |

## Deferred

- N > 2 members (flip `max_members`; UX for >2 sections); roles.
- Ownership splits feeding personal net worth.
- Background sync of the household ledger while personal view is active (needs a second sync actor; contradicts Local Profiles AD-6).
- Email notifications (SES), push.
- Household → personal move; merging two personal ledgers.
- Client-side encryption (household key wrapping per member would be the design; `enc_scheme` byte reserved).
- Statement import into household accounts.

---
stepsCompleted: [1, 2, 3, 4]
status: final
workflowMode: autonomous (owner instruction 2026-12-02: "create all epics and stories autonomously"; menu gates auto-continued)
inputDocuments:
  - _bmad-output/planning-artifacts/prds/prd-household-2026-12-02/prd.md
  - _bmad-output/planning-artifacts/architecture/architecture-household-2026-12-02/ARCHITECTURE-SPINE.md
  - _bmad-output/planning-artifacts/architecture/architecture-household-2026-12-02/IMPLEMENTATION-PLAN.md
  - _bmad-output/planning-artifacts/ux-designs/ux-household-2026-12-02/mockups/household.html
  - _bmad-output/planning-artifacts/ux-designs/ux-household-2026-12-02/README.md
  - docs/project-context.md
epicNumbering: 'Epics 36–40 (continues the project sequence after Epic 35). Mapping to the implementation plan: 36 ⇐ Phase 0 + H1 + H2 + H4 + H5; 37 ⇐ H3 + leave/remove; 38 ⇐ H6; 39 ⇐ H7; 40 ⇐ H8 + H9.'
---

# Nixus - Epic Breakdown: Household

## Overview

This document provides the complete epic and story breakdown for the Nixus **Household** feature, decomposing the requirements from the PRD, the UX mockups, and the Architecture spine into implementable stories. Every story names the requirements it fulfils (FR-n / NFR-n from the PRD, HD-n from the spine, UX-DR-n below) and, where a screen exists, the mockup it must match.

**Mockups are the visual contract.** Open `_bmad-output/planning-artifacts/ux-designs/ux-household-2026-12-02/mockups/household.html#<screen-id>` (works offline) or the static PNG in `mockups/screens/`. The screen index is `ux-designs/ux-household-2026-12-02/README.md`.

## Requirements Inventory

### Functional Requirements

FR-1: Household requires the `household_net_worth` capability (Classic and every higher tier); gates read capabilities, never tiers.
FR-2: Every member must hold the capability; create, invite, accept and household data access are refused server-side without it.
FR-3: Every member must have personal sync switched on (linked, not frozen); create and accept are refused client-side otherwise.
FR-4: While a member, turning personal sync off is blocked ("Leave the household first").
FR-5: An eligible user not in a household can create one, naming it and choosing their display name.
FR-6: A member invites by email; no email is sent; the invitee sees the invite in-app when signed in with a matching verified email.
FR-7: Creating an invite never reveals whether the address has a Nixus account.
FR-8: Invites expire after 7 days, can be revoked by any member, can be declined; max 3 pending; cap counts members + pending invites.
FR-9: Accepting requires FR-1–FR-3 and no other household; on accept the ledger downloads and opens in Household view.
FR-10: A member's other computers discover the household after sign-in and download it in the background without a prompt.
FR-11: Household view supports Home, Accounts (incl. liabilities), Assets (incl. stock holdings), Net worth, Budget, Transactions, Income, Recurring and Projects with the same behaviour as personal.
FR-12: Not in household view v1: Retirement, Emergency fund, Car/Maintenance, Insights, Import, Danger zone, backup restore/import into the household; nav hides them.
FR-13: Both members have full read/write; concurrent edits merge with existing sync rules; no merge dialogs.
FR-14: Partner changes are attributed ("Changed by Alex") wherever the "changed on another device" cue appears.
FR-15: Creation offers a starting budget: empty, Canadian starter, or a copy of my personal categories (targets, no transactions).
FR-16: AI chat conversations in household view are private to each member; Home widgets in household view are shared.
FR-17: Each personal account, asset and liability has a "Share with household" toggle, off by default.
FR-18: The partner sees shared items itemized and read-only (name, type, institution, balance/value, currency, "as of"), never transactions, notes or history.
FR-19: A shared item's balance updates for the partner within about one sync interval while the sharer is running and online, regardless of view.
FR-20: Turning sharing off removes the item from the partner's view on their next refresh.
FR-21: Personal net worth is unchanged by household membership.
FR-22: Household net worth = household-ledger assets − liabilities + each member's shared items; shown as Joint / Member A shares / Member B shares with subtotals.
FR-23: Household net worth history is one snapshot per date in the household ledger, with per-section breakdown.
FR-24: Shared-budget spending = household-ledger transactions + assigned expenses.
FR-25: "Add to household budget" copies a personal expense into the household ledger (no account, "From <Member>", category suggested by name); the original shows "In household budget".
FR-26: Editing the original updates the copy; "Remove from household budget" deletes the copy; deleting the original prompts remove-both or keep-copy.
FR-27: Assignments made offline are queued durably and delivered when online.
FR-28: Settle-up / splitting are out of scope.
FR-29: "Move to household" moves an account (transactions, income, recurring templates, stock holdings) or asset (holdings, value) with its history.
FR-30: A review screen shows counts, category mapping (by name; unmatched created) and the personal-net-worth consequence.
FR-31: Transfers between the moved account and a personal account become ordinary income/expense on each side.
FR-32: Moves are never lossy: the personal copy is removed only after the household has the records; removals restorable 30 days.
FR-33: Duplicate prompt for the partner when a household account looks like one they track personally; nothing removed automatically.
FR-34: Household → personal move is out of scope.
FR-35: A Personal | Household switcher in the header (members only), using the existing profile hot-swap.
FR-36: The household ledger syncs while Household view is open; shared-item publishing and assignment delivery run regardless of view.
FR-37: Personal Home shows a Household summary card "as of" the last time household was open on this computer.
FR-38: A member can leave at any time; any member can remove the other; both confirm.
FR-39: On leave/removal the departing member keeps a full private local copy; the remaining member keeps the live household; the departing member's shared items disappear and their published copies are deleted.
FR-40: A one-member household stays active; the last member leaving archives it (cloud copy retained; support erasure).
FR-41: On losing the capability: 7-day grace where the lapsed member is read-only, the partner unaffected, both see banners; regaining restores; day 7 removes.
FR-42: Removal is server-enforced even if the lapsed member's app never runs; data access ends within 15 minutes.
FR-43: In household view the AI reads the household ledger and members' shared items, never the partner's personal ledger.
FR-44: Hosted AI eligibility stays per member; BYO precedence unchanged; statement import hidden in household view.

### NonFunctional Requirements

NFR-1: Isolation release gate — non-members, other households and removed members (after 15 min) can never read or write a household's data; a partner can never read the other's personal prefix.
NFR-2: No lost data — moves, assignments, leave/removal and concurrent edits on multiple computers lose nothing (simulator, 0 failures).
NFR-3: Local-first — no household action blocks the UI on the network; household view works offline.
NFR-4: Personal → Household switch usable in ≤ 1 s from disk; partner changes appear ≤ 10 s after opening when online.
NFR-5: Privacy — server stores only membership metadata; no email, display name or financial value in any log; Privacy Policy and Terms updated before launch.
NFR-6: Cost < $0.05 per active household per month at beta scale.
NFR-7: All new strings EN/FR.
NFR-8: Household service outages never block launch or the personal ledger.

### Additional Requirements

- **No starter template** — brownfield monorepo; follow `docs/project-context.md` rules (cents as `i64`/`_cents`, `#[tauri::command(rename_all = "snake_case")]`, `Result<T, AppError>`, SQL only in `db/`, audit log on every mutation, `queryKeys` in `lib/constants.ts`, i18n everywhere, zero warnings).
- **New stack `nixus-household`** (`apps/api-household`), SAM, Node 22 ARM64, single API Lambda + lifecycle Lambda, `BuildMethod: makefile`, mapped at `v1/household`, Cognito scope `nixus-api/household`, own GitHub OIDC deploy workflow; local deploy prohibited (HD-3, HD-5).
- `HouseholdTable` keys composed only in `lib/table.ts`; create/accept/leave/remove are single `TransactWriteItems` with `max_members` and `version` checks; one household per user via `USER#<sub>/MEMBERSHIP` conditional create (HD-5).
- Invite email resolved by `cognito-idp:AdminGetUser`, stored/looked up only as HMAC-SHA256 with an SSM `SecureString` key (HD-5).
- Brokered S3 credentials: `sts:AssumeRole` into `HouseholdMemberRole`, session policy scoped to `hh/<hid>/*`, 900 s, session tags `household_id`/`member_sub`, role policy conditioned on principal tags; read-only for grace members (HD-3, HD-9).
- Same bucket as personal sync; `infra/sync/template.yaml` exports the bucket ARN only; a template test asserts the identity-pool role never names `hh/` (HD-3).
- `sync/scope.rs` (`SyncScope::Account | Household`) supplies prefix root, credential source, pin, registry overlay; CI guard forbids scope matching elsewhere in `sync/**` (HD-2).
- `DatasetKind::Household { household_id }`; wipe/restore/import/copy refused for household datasets (HD-1).
- Registry overlay in household scope: chat tables LocalOnly, `config` allow-list, `net_worth_snapshots` UUIDv5 by `snapshot_date`, `household_contribution_cache` LocalOnly (HD-7).
- Roster entries `{install, member_sub}` in household scope for attribution (HD-6).
- Personal → household traffic is publish (projection at `members/<sub>/shared`) or deliver (outbox → `inbox/<sub>/<seq>` → ingest with UUIDv5 over `(member_sub, source uuid, kind)` → `acks/<sub>/<seq>`); moves two-phase (HD-8).
- Billing webhook emits `nixus.billing / entitlement.changed` to EventBridge (additive, best-effort); lifecycle Lambda consumes it + daily sweep (HD-9).
- `AppError::Household { code, message, recoverable }` + closed error union in `packages/shared/src/types/household.ts` with Rust parity test (HD-12).
- Allow-list logging serializer in the Lambda; "no personal data" test (HD-12, NFR-5).
- Release gates (HD-13): live isolation matrix, household-scope convergence simulator, lifecycle tests, per-scope registry classification tests, Playwright suite (every existing spec's Tauri mock must handle the always-mounted switcher's `household_status`).
- Owner prerequisites (Phase 0): Cognito scope added to the resource server and `COGNITO_SCOPES` (`commands/auth.rs:74`); SSM HMAC key; OIDC bootstrap; Stripe metadata verified for Classic + Advance; supersession notes in the docs listed in PRD §8.

### UX Design Requirements

UX-DR1: **Context switcher** — header segmented control "Me | <household name>" (avatar + label, house icon), visible only to members; selected state uses `--brand-soft`/`--brand-ink`; green dot while household sync is active; keyboard operable as a radio group (`role="radiogroup"`, arrow keys), focus ring per tokens. Mockup: all household screens.
UX-DR2: **Household view marker** — eyebrow prefixed with a house icon + household name ("OUR HOME · WEALTH"), header shows both member avatars stacked, search placeholder "Search the household or ask AI…". No change to app colours; brand stays reserved for actions.
UX-DR3: **Household nav scoping** — in household view: destination tabs Today / Spending / Wealth (no Insights), Wealth sub-tabs without "Where to put your money", rail without the Car icon.
UX-DR4: **Member attribution** — "by <Name>" suffix on row metadata ("Updated 2 hours ago by Émilie"), `From <Name>` / `From you` chip with the member avatar (xs) on assigned expenses, "Moved in by <Name> · today" chip, "Last added" row on project cards.
UX-DR5: **Shared-item badge (personal view)** — `Shared with household` chip (brand-soft, house icon) next to the item name.
UX-DR6: **View-only shared rows (household view)** — group titled "Shared by <Name>" with a `View only` chip + member avatar; rows show a lock icon (`aria-label="View only"`) instead of the `···` menu; amount not underlined; sub-line "As of <relative time>". "Shared by you" group links back "Edit it in Me → Accounts".
UX-DR7: **Row menu additions (personal view)** — "Share with household" with inline toggle and helper "<Partner> sees the name and balance"; "Move to household…" with helper "With its history. It leaves your net worth". Same on assets and liability accounts.
UX-DR8: **Household Accounts stat cards** — Joint accounts / Joint debts / Shared by members (per-member avatar split) / Shared debts; primary action "Add a joint account"; no Import button.
UX-DR9: **Household Assets** — sections Joint · <type>, Shared by <Name>, Shared by you; "Everything together" donut with a `By type | By who` segmented toggle; segments by rank order with 1px card dividers (tokens rule 3).
UX-DR10: **Household Net worth** — unchanged hero chart; caption "One snapshot per day for the whole household…"; three section cards (Joint / Your shares / <Name>'s shares) each with subtotal and rows; "Choose what you share →" link; "As of" line on the partner card; info card "Your personal net worth doesn't change".
UX-DR11: **Household Projects** — "Set aside in <joint account>" row, "Last added" attribution row, empty card "New shared project — funded from a joint account".
UX-DR12: **Household Budget** — subtitle "Joint spending plus anything one of you added from a personal card"; Spent card sub "… · $X added by members"; new segmented filter `Everyone | Joint only | Added by members`; expanded category rows show the paying card and `From <Name>` chip.
UX-DR13: **Household Today** — three stats (Household net worth, Budget left, Shared projects), "What changed since you last looked" feed (avatar, sentence, relative time, `From <Name>` chip), "Who brings what" split bar + legend; "Household settings" button.
UX-DR14: **Personal Today household card** — stacked avatars, household name, "As of <time> · <Name> made changes since then", household net worth + budget left, primary "Open <household> →".
UX-DR15: **Settings › Household (ineligible)** — hero "Share your finances with your partner", checklist rows (plan, sync, partner needs the same) each with status icon and its own fix action (`See plans`, `Turn on sync` disabled until plan granted).
UX-DR16: **Create household dialog** — fields Household name, Your name in the household (prefilled from cloud profile, hint), radio cards for starting budget (copy mine — default / Canadian starter / empty); footer reassurance "Creating doesn't share anything from your personal ledger."
UX-DR17: **Invite card** — email field + "Send invite"; pending row with address, "Invited today · expires <date> · Nixus doesn't send an email — let <Name> know.", Revoke; replaced by "Household is full" at cap.
UX-DR18: **Invite received** — glass callout on Today "<Name> invited you to join "<household>"" with Review / Decline; Join dialog with three facts (what you'll share / what stays private / if you leave later), name field, eligibility checklist, Decline / Join household.
UX-DR19: **Household settings (member)** — household header (name, members count, Rename, Open), member rows (avatar, name, since, shares N items, last seen, status chip, `···` → "Remove <Name>… She keeps a private copy"), "What you share" card, "What <Name> can see" privacy card (✓/✗ list), "Leave <household>" card with outlined danger button.
UX-DR20: **Add to household budget dialog** — expense summary card, household category select with `Same name` chip, three facts (what partner sees / no household account changes / stays linked), offline note, Add to household; transactions list shows `In household budget` chip.
UX-DR21: **Move review dialog** — item summary, three count tiles, category mapping table with `Same name` / `New in <household>` chips, caution banner "Your personal net worth goes down by $X", facts for transfer conversion and "Nothing is lost", Move to <household>; post-confirm toasts and a "Moving…" chip.
UX-DR22: **Duplicate prompt** — glass callout on household Accounts: "Is this the same account you track personally?" with Yes — remove my personal copy / No, they're different / Decide later; footnote about 30-day undo.
UX-DR23: **Grace banners** — lapsed member: caution banner with end date, Renew plan (primary) and What happens?; write actions shown disabled with a lock + tooltip "View only until you renew". Partner: glass info banner, dismissible, no billing reason disclosed.
UX-DR24: **Leave dialog** — four facts (private copy named "<household> — copy, <date>", shared items stop showing, personal ledger untouched, coming back); destructive button in `--over`; no typed confirmation. Removed-member notice "You're no longer in <household>. We saved a copy as a new profile." with Open the copy; profile picker badge "Household copy".
UX-DR25: **Accessibility & i18n** — every new string in `en.json`/`fr.json` (parity tests), banners `role="status"`, dialogs focus-trapped with return focus, lock icons labelled, avatars have the member name as accessible name, no information conveyed by colour alone, no 10/11 px text (tokens rule).

### FR Coverage Map

FR-1: Epic 36 — capability gate (contract + server + client)
FR-2: Epic 36 — server-side refusal on create/invite/accept/credentials
FR-3: Epic 36 — sync-on precondition on create/accept
FR-4: Epic 37 — block turning personal sync off while a member
FR-5: Epic 36 — create household
FR-6: Epic 36 — invite by email, in-app only
FR-7: Epic 36 — non-enumerating invite response
FR-8: Epic 36 — invite expiry, revoke, decline, caps
FR-9: Epic 36 — accept and bootstrap
FR-10: Epic 36 — second-computer discovery
FR-11: Epic 36 (core pages in household view); Epic 40 (Projects specifics)
FR-12: Epic 36 — nav scoping and refused operations
FR-13: Epic 36 — co-editing through the existing merge engine
FR-14: Epic 36 (roster attribution + row "by <Name>"); Epic 40 (Today feed)
FR-15: Epic 36 — starting budget choice
FR-16: Epic 36 — chats private, widgets shared (registry overlay)
FR-17: Epic 38 — share toggle
FR-18: Epic 38 — view-only shared items
FR-19: Epic 38 — view-independent publishing
FR-20: Epic 38 — unshare removes
FR-21: Epic 38 — personal net worth unchanged
FR-22: Epic 38 — common net worth sections
FR-23: Epic 38 — one snapshot per date
FR-24: Epic 39 — shared budget sources
FR-25: Epic 39 — add to household budget
FR-26: Epic 39 — edit/remove/delete-original behaviour
FR-27: Epic 39 — durable offline outbox
FR-28: Out of scope — no story (recorded in Epic 39 notes)
FR-29: Epic 39 — move with history
FR-30: Epic 39 — move review screen
FR-31: Epic 39 — transfer conversion
FR-32: Epic 39 — two-phase, never lossy
FR-33: Epic 39 — duplicate prompt
FR-34: Out of scope — no story (leave-with-copy covers it, Epic 37)
FR-35: Epic 36 — switcher
FR-36: Epic 36 (sync while open); Epic 38/39 (background publish/deliver)
FR-37: Epic 38 — personal Today household card
FR-38: Epic 37 — leave and remove
FR-39: Epic 37 — local copy on departure; projection cleanup
FR-40: Epic 37 — single-member and archive
FR-41: Epic 37 — grace lifecycle and banners
FR-42: Epic 37 — server-enforced removal, 15-minute bound
FR-43: Epic 40 — AI household scope
FR-44: Epic 36 (import hidden); Epic 40 (AI eligibility unchanged, verified)

## Epic List

### Epic 36: Form a household and share a joint ledger
Two eligible Nixus Cloud users create a household, invite each other, and both read and edit one co-owned ledger — joint accounts, debts, assets, budget, transactions, income and recurring — switching between "Me" and the household in one click, with every partner change attributed. This alone delivers shared bank accounts and a shared budget.
**FRs covered:** FR-1, FR-2, FR-3, FR-5, FR-6, FR-7, FR-8, FR-9, FR-10, FR-11, FR-12, FR-13, FR-14, FR-15, FR-16, FR-35, FR-36, FR-44 (import hidden); NFR-1, NFR-3, NFR-4, NFR-5, NFR-7, NFR-8.

### Epic 37: Leave, remove, and plan lapse — safely
Members can leave or remove each other and always keep a private copy; if a plan ends, the lapsed member gets a 7-day read-only grace while the partner is unaffected, then is removed by the server even if their app never runs again.
**FRs covered:** FR-4, FR-38, FR-39, FR-40, FR-41, FR-42; NFR-1, NFR-2, NFR-5.

### Epic 38: Common net worth with shared personal items
Each member chooses which personal accounts and assets to show; the partner sees them view-only and up to date, and the household gets one common net worth (Joint / your shares / partner's shares) with history — while personal net worth stays untouched.
**FRs covered:** FR-17, FR-18, FR-19, FR-20, FR-21, FR-22, FR-23, FR-36 (publishing), FR-37; NFR-2, NFR-3.

### Epic 39: Bring spending and accounts into the household
Members add personal expenses to the shared budget, move existing joint accounts and assets into the household with their history, and clean up the duplicate copy the partner was tracking — with nothing ever lost.
**FRs covered:** FR-24, FR-25, FR-26, FR-27, FR-29, FR-30, FR-31, FR-32, FR-33, FR-36 (delivery); NFR-2, NFR-3. (FR-28, FR-34 out of scope by decision.)

### Epic 40: Household Today, shared projects, AI, and launch
The household gets its own Today page with a "what changed" feed, shared savings projects, and an AI assistant that understands household data; disclosures, docs and release gates ship it to the beta cohort.
**FRs covered:** FR-11 (Projects), FR-14 (Today feed), FR-43, FR-44; NFR-1, NFR-5, NFR-6, NFR-7.

**Dependency flow:** 36 → 37 → 38 → 39 → 40. Each epic stands on the previous ones only. Epic 37 is sequenced before any user data is shared from personal ledgers (38/39) because lapse removal must be enforceable before beta. **File-churn check:** 36 owns the service stack, sync scope and switcher; 37 adds lifecycle files and the billing event; 38 owns share flags/publisher/net worth; 39 owns outbox/ingest/move; 40 owns Today/AI/docs. Overlap on `apps/api-household/src/handlers/*` between 36 and 37 is deliberate (membership vs lifecycle) and was kept split so lapse safety can be reviewed on its own.

---

## Epic 36: Form a household and share a joint ledger

Two eligible members create a household, invite and accept, and co-edit one ledger that syncs between their computers through brokered credentials, with a header switcher and attribution.

### Story 36.1: Record the household scope change and provision prerequisites

As the product owner,
I want the earlier "no household sharing" decisions formally superseded and the cloud prerequisites in place,
So that no doc-grep guard or missing scope blocks household work when it lands.

**Acceptance Criteria:**

**Given** the documents listed in PRD §8 (product brief 2026-10-13 L92/L185, sync SPEC L71, EXPERIENCE.md L39 + decision log, `architecture-user-profile.md` L88, billing INVESTIGATION D5)
**When** this story is done
**Then** each carries a dated supersession note linking the household PRD and spine, and no original text is rewritten
**And** any existing test or guard that greps for "household" wording (e.g. `privacy-claims-i18n.test.ts` keys) is reviewed and still passes.

**Given** the Cognito `nixus-api` resource server
**When** the scope `nixus-api/household` is added by reading current scopes, merging, and submitting the full list
**Then** `ai.invoke`, `profile`, `billing` and `household` all exist
**And** `COGNITO_SCOPES` in `apps/desktop/src-tauri/src/commands/auth.rs` requests it, with a test asserting the exact scope string.

**Given** Stripe Product metadata for Classic and Advance
**When** verified
**Then** both list `household_net_worth` (recorded in `docs/runbooks/billing-operations.md`).

**Given** AWS
**When** prerequisites are provisioned
**Then** an SSM `SecureString` for the invite-email HMAC key exists and an OIDC bootstrap role for stack `nixus-household` exists (no static keys), both documented in a new `docs/runbooks/household-operations.md` skeleton.

### Story 36.2: Household wire contract and error envelope

As a developer,
I want one closed wire contract for household data shared by the desktop and the service,
So that every surface speaks the same types and errors (HD-12).

**Acceptance Criteria:**

**Given** `packages/shared/src/types/household.ts`
**When** created
**Then** it exports `HouseholdMe`, `Household`, `Member` (`status: "active" | "grace" | "removed"`), `Invite`, `CredentialsResponse` (`access: "read_write" | "read_only"`, `expires_at`, `prefix`), and the closed `HouseholdErrorCode` union: `not_member`, `already_in_household`, `household_full`, `invite_not_found`, `invite_expired`, `invite_email_mismatch`, `premium_required`, `household_read_only`, `household_requires_sync`, `household_unsupported_operation`, `rate_limited`
**And** it is re-exported from the `@nixus/shared` root.

**Given** the Rust desktop
**When** the mirror types are added under `src-tauri/src/household/` with serde snake_case
**Then** a parity test fails if either side adds, removes or renames a field or error code.

**Given** `error.rs`
**When** `AppError::Household { code, message, recoverable }` is added
**Then** it serializes as `{ "type": "household", ... }` and `src/lib/appError.ts` narrows it so no household error renders as a generic message
**And** there are zero new compiler warnings.

### Story 36.3: Household service stack and "who am I in a household"

As a signed-in user,
I want the app to ask the household service whether I belong to a household,
So that the desktop knows what to show me (HD-5).

**Acceptance Criteria:**

**Given** a new `apps/api-household` SAM app (stack `nixus-household`, Node 22 ARM64, `BuildMethod: makefile`, single `functions/api.ts` dispatcher)
**When** deployed by its own `household-ci.yml` workflow via GitHub OIDC on `master`
**Then** a regional REST API is mapped at `v1/household` with a Cognito authorizer requiring `nixus-api/household` on every route, plus throttles, 14-day log retention, 5xx/throttle alarms and a $10 budget
**And** local deploy is impossible (no long-lived keys referenced; only `sam:validate`/`sam:build` scripts).

**Given** `HouseholdTable` (PITR, `DeletionPolicy: Retain`, TTL attribute)
**When** keys are composed
**Then** they are composed only in `lib/table.ts` (`HOUSEHOLD#<hid>/META|MEMBER#|INVITE#|EVENT#`, `USER#<sub>/MEMBERSHIP`, `INVITEE#<hmac>/INVITE#`), enforced by a test.

**Given** `GET /v1/household/me` with a valid token for a user in no household
**When** called
**Then** it returns `{ membership: null, pending_invites: [] }` with HTTP 200.

**Given** the logging module
**When** any handler logs
**Then** only sub, route, status, latency and error code are emitted via an allow-list serializer, and a "no personal data" test fails if an email, display name or household name could reach a log line (NFR-5).

### Story 36.4: Create a household and manage invitations (service)

As an eligible user,
I want to create a household and invite my partner by email,
So that we can start sharing (FR-2, FR-5–FR-9, FR-40 single-member rule).

**Acceptance Criteria:**

**Given** a caller whose entitlement (canonical billing read, billing AD-4) grants `household_net_worth` and who has no membership
**When** `POST /v1/household` `{ name, display_name }`
**Then** one `TransactWriteItems` creates `META` (`max_members: 2`, `status: active`, `version: 1`), the caller's `MEMBER#` (`active`), `USER#<sub>/MEMBERSHIP` (conditional `attribute_not_exists`) and an `EVENT#`
**And** the Lambda writes `hh/<hid>/owner` with `If-None-Match: *` containing `household:<hid>`.

**Given** a caller without the capability
**When** any of create / invite / accept is called
**Then** the response is HTTP 403 `premium_required` and nothing is written (FR-2).

**Given** a member
**When** `POST /invites { email }`
**Then** the server stores the invite under `HMAC-SHA256(key, lower(trim(email)))` with 7-day TTL, refuses when members + pending ≥ `max_members` (`household_full`) or pending ≥ 3, rate-limits 10 creations/user/day (`rate_limited`)
**And** the response body and status are identical whether or not the address belongs to an account (FR-7).

**Given** an invitee signed in
**When** `GET /me`
**Then** pending invites are found by HMAC of the verified email from `cognito-idp:AdminGetUser(sub)` and include inviter display name and household name.

**Given** an invitee with the capability and no membership
**When** `POST /invites/{id}/accept { display_name }`
**Then** membership, member row, invite deletion and `EVENT#` happen in one transaction with a `max_members` condition check
**And** expired → `invite_expired`; email mismatch → `invite_email_mismatch`; already a member elsewhere → `already_in_household`.

**Given** any member
**When** `DELETE /invites/{id}` or the invitee calls `/decline`
**Then** the invite is removed and an `EVENT#` recorded.

**Given** two concurrent accepts into a household with one free slot
**When** both run
**Then** exactly one succeeds (test).

### Story 36.5: Brokered household storage credentials and isolation gate

As a household member,
I want short-lived storage credentials limited to my household,
So that only members can ever read our shared data (FR-2, FR-42, NFR-1, HD-3).

**Acceptance Criteria:**

**Given** `HouseholdMemberRole` (trust: Lambda role only, `sts:TagSession`) and the sync bucket ARN exported by `infra/sync/template.yaml`
**When** an active member calls `POST /v1/household/credentials`
**Then** the Lambda assumes the role for 900 s with session tags `household_id`, `member_sub` and a session policy allowing Get/Put/Delete on `hh/<hid>/*` and `s3:ListBucket` with `s3:prefix` `hh/<hid>/`
**And** the role's own policy additionally conditions every statement on `${aws:PrincipalTag/household_id}`, and writes under `members/<x>/` and `inbox/<x>/` only when `<x>` = `${aws:PrincipalTag/member_sub}`.

**Given** a member whose status is `grace` (seeded directly in the table for this story's tests; the lifecycle that sets it arrives in Epic 37)
**When** credentials are requested
**Then** the session policy grants Get/List only and the response says `access: "read_only"`.

**Given** a non-member, a removed member, or a caller without the capability
**When** credentials are requested
**Then** the response is 403 (`not_member` / `premium_required`) and no STS call is made.

**Given** the infrastructure templates
**When** template tests run
**Then** they assert the identity-pool authenticated role never names `hh/` and the household role never names `acct/`.

**Given** a scripted live isolation matrix (pattern of `infra/sync/live-two-account-test.py`) with households H1, H2 and three users
**When** run in CI against the deployed stack
**Then** it proves: non-member denied; H1 member denied on H2; identity-pool role denied `hh/*`; member A denied writes to `members/B/*` and `inbox/B/*`
**And** the script is marked release-blocking in the runbook, and is structured so Epic 37 can add the removed-member and grace-member cases.

### Story 36.6: Sync scope — one engine, two kinds of mailbox

As a developer,
I want the sync engine to run against either my account prefix or a household prefix,
So that households reuse the proven merge engine without forking it (HD-2).

**Acceptance Criteria:**

**Given** `src-tauri/src/sync/scope.rs`
**When** `SyncScope::Account { identity_id } | Household { household_id }` is introduced
**Then** it alone supplies prefix root (`acct/<id>/` or `hh/<hid>/`), the credential source (trait with the existing identity-pool implementation and a household implementation; this story creates `household/client.rs` — the only file that names the household API, call-time token from `commands/auth.rs` — and `household/credentials.rs` calling `POST /credentials` from 36.5), and the pin check (`owner` = user-pool sub, or `household:<hid>`)
**And** a CI source guard fails if any other file under `sync/**` matches on the scope variant.

**Given** a personal cloud dataset
**When** the full existing sync test suite and convergence simulator run
**Then** they pass unchanged (no behaviour change for personal sync).

**Given** the household credential source
**When** credentials are within 20 % of expiry
**Then** they are refreshed in memory; they are never persisted, logged, or reachable from `ai/`.

**Given** a household `owner` object that does not read `household:<hid>`
**When** sync starts
**Then** sync refuses with state `error` exactly like the existing account-pin mismatch.

### Story 36.7: Household-scope merge rules, attribution and read-only guard

As a household member,
I want my chats to stay private, partner edits attributed, and writes blocked when access is read-only,
So that sharing a ledger never leaks or loses anything (FR-13, FR-14, FR-16, HD-6, HD-7, HD-9).

**Acceptance Criteria:**

**Given** the household scope
**When** the registry overlay applies
**Then** `chat_conversations` and `chat_messages` are `LocalOnly`, `config` is synced only for an explicit allow-list (default deny), `home_widgets` stays synced, and `net_worth_snapshots` takes identity UUIDv5 over `(snapshot_date)`
**And** classification tests run per scope and fail on any unclassified table or FK edge in either scope.

**Given** a household roster
**When** an install registers
**Then** its entry is `{ install, member_sub }`, and a function resolves `sync_field_state.install → member_sub` for display (never for authorization).

**Given** the household dataset is in read-only mode
**When** any command calls `ActiveDataset::write`
**Then** it returns `AppError::Household { code: "household_read_only" }` and nothing is captured into `sync_log`.

**Given** the N-replica convergence simulator
**When** run in household scope with 2 members × 2 installs, concurrent edits, duplicated/reordered segments and concurrent delete/edit
**Then** all replicas converge with 0 lost rows (NFR-2) and the simulator is a CI gate.

### Story 36.8: Create, join and discover a household on the desktop

As an eligible member,
I want creating or accepting a household to give me the shared ledger on every computer I use,
So that we can start co-editing immediately (FR-3, FR-5, FR-9, FR-10, FR-15, HD-1).

**Acceptance Criteria:**

**Given** `DatasetKind::Household { household_id }` added to `models` and `datasets.json` (additive migration)
**When** `authorize_selection` evaluates a household dataset
**Then** it opens only if `cognito_sub == current_subject()` and membership is not `removed`
**And** danger-zone wipe, backup restore/import and dataset copy on a household dataset return `household_unsupported_operation`; backup export still works.

**Given** personal sync linked and not frozen and the capability present (signed statement)
**When** `household_create { name, display_name, starting_budget: "copy_mine" | "canadian_starter" | "empty" }` succeeds server-side
**Then** a new household dataset is created locally, seeded per the choice (copy = categories + groups + targets, no transactions), and its first snapshot uploads in the background
**And** if sync is off or frozen the command returns `household_requires_sync` before any server call (FR-3).

**Given** an accepted invite
**When** `household_accept` succeeds
**Then** the dataset bootstraps from `snap/LATEST` + tail and becomes active (opens in Household view).

**Given** a member signs in on another computer
**When** `GET /me` reports a membership with no local household dataset
**Then** the dataset is created and bootstrapped in the background with no prompt (FR-10).

**Given** commands `household_status`, `household_create`, `household_invite`, `household_revoke_invite`, `household_accept`, `household_decline`
**When** registered in `lib.rs`
**Then** each uses `#[tauri::command(rename_all = "snake_case")]`, returns `Result<T, AppError>`, writes audit entries for local mutations, and emits `household:status`
**And** a household-service outage leaves the personal ledger and launch unaffected (NFR-8).

### Story 36.9: Switch between Me and the household

As a member,
I want a header switcher between my personal view and the household,
So that I can move between them instantly (FR-12, FR-35, FR-36, NFR-4, UX-DR1, UX-DR2, UX-DR3, UX-DR25).

**Acceptance Criteria:**

**Given** a member (any status except removed)
**When** the app shell renders
**Then** the header shows the `Me | <household name>` switcher matching mockups `01-hh-today` / `07-p-today`; non-members see no switcher.

**Given** the switcher
**When** the user selects the household
**Then** the existing dataset hot-swap activates the household dataset, all household-sensitive query keys are removed (not invalidated), and usable data renders from disk in ≤ 1 s
**And** sync starts for the household dataset and the green sync dot shows while it runs; selecting "Me" swaps back.

**Given** household view
**When** navigation renders
**Then** Insights, the Car rail icon, "Where to put your money", Retirement, Emergency fund, Import and Danger zone are hidden; direct navigation to a hidden route redirects to household Today (FR-12)
**And** eyebrows show the house icon + household name, the header shows both avatars, and search reads "Search the household or ask AI…".

**Given** the switcher is always mounted and calls `household_status` on load
**When** the Playwright suite runs
**Then** every existing spec's Tauri mock handles `household_status` (returning "not a member") and the full suite passes; a new `household-switcher.spec.ts` covers switching both ways and keyboard operation (radio group, arrows, visible focus).

### Story 36.10: Household settings — eligibility, create, invite, join

As a user,
I want a Household page in Settings to see what I need, create a household, invite my partner and accept an invite,
So that forming a household is self-serve (FR-1, FR-3, FR-5–FR-9, FR-15, UX-DR15, UX-DR16, UX-DR17, UX-DR18, UX-DR19, UX-DR25).

**Acceptance Criteria:**

**Given** a user missing the capability or sync
**When** they open Settings › Household
**Then** they see the checklist from mockup `10-set-ineligible` with `See plans` (opens the existing plans link-out) and `Turn on sync` (disabled until the capability is granted); copy names the capability, never a tier as an error.

**Given** an eligible user with no household
**When** they choose Create
**Then** the dialog from mockup `11-set-create` collects name, display name (prefilled from the cloud profile) and starting budget (default "copy my categories"), and on success lands on the invite card (`12-set-invite`).

**Given** a member with a free slot
**When** they send an invite
**Then** the pending row shows address, expiry and "Nixus doesn't send an email — let <Name> know." with Revoke; at cap the card reads "Household is full".

**Given** an invitee with a pending invite
**When** they open Today
**Then** the glass callout from mockup `13-invite-received` shows with Review / Decline; Review opens the Join dialog with the three facts, name field and live eligibility checklist; ineligible → the primary button becomes `See plans`.

**Given** a member
**When** they open Settings › Household
**Then** the household header and member rows render per mockup `14-set-member` (Rename, Open household, status chips); Rename updates `META.name` via a new `PATCH /v1/household` (member-only).

**Given** every new string
**When** locale parity tests run
**Then** EN and FR are complete (NFR-7) and hooks use `queryKeys.household.*` from `lib/constants.ts`.

### Story 36.11: Existing money pages work as the joint ledger

As a member,
I want Accounts, Assets, Budget, Transactions, Income and Recurring to work in household view with joint wording and partner attribution,
So that we manage shared bank accounts and a shared budget together (FR-11, FR-13, FR-14, FR-44, UX-DR4, UX-DR8, UX-DR12).

**Acceptance Criteria:**

**Given** household view
**When** Accounts renders
**Then** stat cards read Joint accounts / Joint debts, the primary action is "Add a joint account", and Import a statement is absent (mockup `02-hh-accounts`, joint sections only — shared sections arrive in Epic 38).

**Given** a row last changed from a partner's install
**When** it renders on Accounts, Assets, Transactions, Income or Recurring
**Then** its metadata reads "Updated <time> by <Name>" (or "by you"), resolved through the roster attribution (36.7).

**Given** household view Budget
**When** it renders
**Then** the subtitle reads "Joint spending plus anything one of you added from a personal card", the Add transactions menu offers manual entry and paste but not statement import (FR-44), and all existing budget behaviour (month nav, groups, edit) works unchanged.

**Given** both members edit the same transaction on two computers while one is offline
**When** both sync
**Then** the result follows existing field-level last-change-wins with no dialog (FR-13), verified by a Playwright test using two mocked replicas or a Rust integration test.

---

## Epic 37: Leave, remove, and plan lapse — safely

Members can depart with a private copy, and lapsed members are moved through a server-enforced 7-day read-only grace to removal.

### Story 37.1: Leave or remove a member (service)

As a member,
I want to leave the household or remove the other member,
So that membership always reflects reality (FR-38, FR-39, FR-40).

**Acceptance Criteria:**

**Given** an active or grace member
**When** `POST /v1/household/leave`
**Then** one transaction sets the member `removed`, deletes `USER#<sub>/MEMBERSHIP`, records `EVENT#` (`reason: left`), and then the Lambda deletes `hh/<hid>/members/<sub>/*` and `hh/<hid>/inbox/<sub>/*`; household log/snapshots are never deleted.

**Given** a member
**When** `DELETE /v1/household/members/{sub}` targets the other member
**Then** the same removal runs with `reason: removed_by_member`; removing yourself through this route is refused.

**Given** the last member leaves
**When** the transaction runs
**Then** `META.status` becomes `archived` and no further credentials are issued for that household (FR-40).

**Given** a removed member
**When** they call `/credentials` or `/me`
**Then** `/credentials` returns 403 `not_member` and `/me` reports no membership
**And** the live isolation matrix (36.5) gains a "removed member denied after credential expiry (≤ 900 s)" case that passes against the deployed stack (FR-42).

### Story 37.2: Keep a private copy when I leave or am removed

As a departing member,
I want to keep everything we had as my own private profile,
So that leaving never costs me our shared history (FR-39, HD-10, UX-DR24).

**Acceptance Criteria:**

**Given** a voluntary leave, or `/me`/`/credentials` reporting `not_member`
**When** `household::lifecycle` runs
**Then** under the existing file-swap guard it closes the sync connection, copies the household dataset into a new `Local` dataset labelled "<household> — copy, <date>", clears its sync tables (unlink semantics), registers it, and deletes the household dataset directory.

**Given** the household view was active
**When** the conversion completes
**Then** the copy becomes the active profile and a notice reads "You're no longer in <household>. We saved a copy as a new profile." with Open the copy.

**Given** the process crashes mid-conversion
**When** the app restarts
**Then** the lifecycle detects either the original or the copy and completes idempotently, never leaving two live household datasets or zero copies.

**Given** the profile picker
**When** it lists datasets
**Then** a converted copy shows a "Household copy" badge; the copy is a normal local profile thereafter.

### Story 37.3: Leave and remove from Settings

As a member,
I want clear confirmations before leaving or removing,
So that I understand exactly what happens (FR-38, UX-DR19, UX-DR24).

**Acceptance Criteria:**

**Given** Settings › Household as a member
**When** they choose Leave household…
**Then** the dialog from mockup `19-leave` lists the four facts with the computed copy name and the member's currently shared items, and the destructive button uses `--over`.

**Given** the member row menu
**When** "Remove <Name>…" is chosen
**Then** a confirmation states that <Name> keeps a private copy and the remaining member keeps the household.

**Given** the remaining member after a departure
**When** they next open the household
**Then** a one-time note reads "<Name> left <household> on <date>." and the departed member's shared items no longer appear anywhere.

### Story 37.4: Billing announces entitlement changes

As the household service,
I want to be told when someone's capabilities change,
So that lapses are handled without billing knowing about households (HD-9).

**Acceptance Criteria:**

**Given** the billing webhook commits an `ENTITLEMENT` change
**When** the transaction succeeds
**Then** it puts `source: nixus.billing`, `detail-type: entitlement.changed`, `detail: { sub, capabilities, version }` on the default EventBridge bus
**And** a failure to emit is logged and alarmed but never fails or retries the webhook (test).

**Given** the billing stack IAM
**When** reviewed by template tests
**Then** the only new permission is `events:PutEvents` on the default bus; no billing file references household concepts.

### Story 37.5: Grace and removal lifecycle (service)

As a paying member,
I want my partner's lapse handled automatically with a fair grace period,
So that I'm never punished for their billing (FR-41, FR-42).

**Acceptance Criteria:**

**Given** an `entitlement.changed` event where an `active` member no longer has `household_net_worth`
**When** `functions/lifecycle.ts` consumes it
**Then** the member becomes `grace` with `grace_ends_at = now + 7 days` and an `EVENT#` is written.

**Given** a `grace` member regains the capability within grace
**When** the event arrives (or the sweep observes it)
**Then** the member returns to `active` with no data step.

**Given** a daily EventBridge schedule
**When** the sweep runs
**Then** it re-reads entitlements of all `active`/`grace` members (catching missed events) and removes every member past `grace_ends_at` via the 37.1 removal path (`reason: lapsed`), with no client involved.

**Given** lifecycle tests
**When** run
**Then** they cover: event-driven grace, regain within grace, missed event caught by the sweep, removal with no client ever calling, last-member archive, and idempotent re-delivery of the same event
**And** the live isolation matrix gains a "grace member denied writes, allowed reads" case.

### Story 37.6: Read-only grace experience on the desktop

As a lapsed member,
I want to still see our household for a week and know how to keep it,
So that a payment hiccup doesn't surprise me (FR-41, UX-DR23).

**Acceptance Criteria:**

**Given** `/credentials` returns `access: read_only`
**When** the household dataset is active
**Then** the scope is read-only (36.7 guard), every write affordance renders disabled with a lock and tooltip "View only until you renew", and the caution banner from mockup `17-grace-lapsed` shows with the exact end date, Renew plan (primary) and What happens?.

**Given** the partner of a grace member
**When** they open the household
**Then** the dismissible glass banner from mockup `18-grace-partner` shows without disclosing why the plan ended, and the partner's access is unchanged.

**Given** the lapsed member renews
**When** the next `/credentials` returns `read_write`
**Then** the banner disappears and editing resumes without restart.

### Story 37.7: Keep sync on while in a household

As a member,
I want to be told why I can't turn sync off,
So that I don't accidentally break the household (FR-4, D-A).

**Acceptance Criteria:**

**Given** an active or grace member
**When** they try `sync_disable` from Settings › Sync
**Then** the command returns `household_requires_sync` and the UI shows the toggle disabled with "Leave the household first" and a link to Settings › Household.

**Given** a non-member
**When** they disable sync
**Then** behaviour is unchanged.

---

## Epic 38: Common net worth with shared personal items

Members choose personal items to show; the partner sees them view-only; the household gets one common net worth with history; personal net worth is untouched.

### Story 38.1: Choose which personal accounts and assets to share

As a member,
I want a "Share with household" toggle on my accounts, debts and assets,
So that I decide exactly what my partner sees (FR-17, UX-DR5, UX-DR7).

**Acceptance Criteria:**

**Given** a migration
**When** applied
**Then** `accounts` and `passive_assets` gain `share_with_household INTEGER NOT NULL DEFAULT 0` (synced LWW, classified in the registry for both scopes) and existing rows default to not shared.

**Given** personal view as a member
**When** a row menu opens on an account, liability account or asset
**Then** it shows "Share with household" with an inline toggle and helper "<Partner> sees the name and balance" (mockup `08-p-accounts`); the edit forms expose the same toggle; non-members never see it.

**Given** an item is shared
**When** lists render
**Then** the `Shared with household` chip appears next to its name, and Settings › Household "What you share" lists it with its value.

**Given** a toggle change
**When** saved
**Then** an audit entry is written and only `share_with_household` changes.

### Story 38.2: Publish my shared items to the household

As a member,
I want my shared balances to reach my partner even when I'm not in household view,
So that our common net worth stays current (FR-19, FR-20, FR-36, HD-8).

**Acceptance Criteria:**

**Given** `household/projection.rs` format v1 (header + zstd JSON: items with `source_uuid`, kind, name, type, institution, currency, `balance_cents`/`value_cents`, `as_of`)
**When** golden tests run
**Then** the byte layout is frozen and money is integer cents.

**Given** a member in personal view, online, with household credentials
**When** any shared item's value, name or share flag changes
**Then** within 30 s (debounced) the publisher recomputes the projection from local tables and, if its hash changed, `PUT`s `hh/<hid>/members/<sub>/shared` with `If-Match` CAS; unchanged hashes cause no upload.

**Given** an item is unshared
**When** the next publish runs
**Then** it is absent from the projection (FR-20).

**Given** the member has two computers
**When** both publish
**Then** CAS conflicts retry and the final object reflects converged personal data.

**Given** the network is down or the household service is unavailable
**When** publishing is due
**Then** it retries later without blocking the UI or launch (NFR-3, NFR-8).

### Story 38.3: See what my partner shares, view-only

As a member,
I want my partner's shared accounts, debts and assets in the household, clearly view-only and dated,
So that I see our whole picture without touching their books (FR-18, FR-20, UX-DR6, UX-DR8, UX-DR9).

**Acceptance Criteria:**

**Given** household view opens and on each sync cycle
**When** partners' projections are fetched
**Then** they are stored in `household_contribution_cache` (LocalOnly, household scope) and rows for any `member_sub` not in the current member list are purged.

**Given** household Accounts
**When** it renders
**Then** it shows "Shared by <Name>" (View only chip, lock instead of menu, "As of <time>") and "Shared by you" (link "Edit it in Me → Accounts") groups, and the Shared by members / Shared debts stat cards with per-member split (mockup `02-hh-accounts`).

**Given** household Assets
**When** it renders
**Then** shared assets appear under "Shared by <Name>" / "Shared by you" with lock and "as of", stock holdings inside a shared account are not itemized, and the "Everything together" donut offers `By type | By who` (mockup `03-hh-assets`).

**Given** offline household view
**When** it renders
**Then** cached shared items display with their honest "as of" age.

### Story 38.4: Household net worth and history

As a member,
I want one common net worth split into joint and each member's shares, with history,
So that we can track our progress together (FR-21, FR-22, FR-23, UX-DR10).

**Acceptance Criteria:**

**Given** household view Net worth
**When** computed
**Then** total = household accounts + assets − liabilities + Σ members' shared items (net), and the page shows the three section cards with subtotals that sum to the hero total (mockup `04-hh-networth`)
**And** `db/net_worth.rs` stays dataset-unaware: contributions are passed in by the command only in household scope.

**Given** two members record a snapshot on the same date on different computers
**When** both sync
**Then** exactly one `net_worth_snapshots` row exists for that date (UUIDv5 identity from 36.7), and its `breakdown_json` holds joint and per-member totals.

**Given** the same user's personal Net worth
**When** viewed before and after joining, sharing or receiving shares
**Then** it is unchanged, and the household page shows the "Your personal net worth doesn't change" card (FR-21).

### Story 38.5: Household summary on my personal Today

As a member in personal view,
I want a glance at the household without switching,
So that I stay aware of our shared state (FR-37, UX-DR14).

**Acceptance Criteria:**

**Given** a member leaves household view
**When** the swap happens
**Then** household net worth and budget-left-this-month are cached in a LocalOnly personal table with a timestamp.

**Given** personal Today
**When** it renders for a member
**Then** the card from mockup `07-p-today` shows both avatars, household name, "As of <time>", the two figures and "Open <household> →" (switches view)
**And** if a cheap head poll shows partner changes since the cache, the line adds "<Name> made changes since then".

**Given** a member who has never opened the household on this computer
**When** Today renders
**Then** the card shows "Open <household> to see your shared numbers" instead of figures.

---

## Epic 39: Bring spending and accounts into the household

Members add personal expenses to the shared budget, move joint items in with history, and resolve duplicates — losslessly.

*FR-28 (settle-up/splitting) and FR-34 (household → personal move) are out of scope by owner decision; no stories.*

### Story 39.1: Deliver personal items into the household reliably

As a member,
I want anything I send to the household to arrive exactly once, even if I'm offline or my app quits,
So that the shared ledger is trustworthy (FR-27, FR-32, NFR-2, HD-8).

**Acceptance Criteria:**

**Given** a `LocalOnly` `household_outbox` table in the personal dataset
**When** a feature enqueues a message (`assign_upsert`, `assign_remove`, `move_bundle`)
**Then** the row is written in the same transaction as the user action and survives restart.

**Given** pending outbox rows and household credentials
**When** online
**Then** the publisher uploads each as immutable `hh/<hid>/inbox/<sub>/<seq>` (`If-None-Match: *`, header + zstd, format v1 with golden tests).

**Given** household view on any member's computer
**When** `household::ingest` runs each sync cycle
**Then** it applies new inbox messages through ordinary captured writes with row identity UUIDv5 over `(member_sub, source uuid, kind)` mapped at explicit insert sites, then writes `hh/<hid>/acks/<sub>/<seq>`.

**Given** two computers ingest the same message, or a message is delivered twice or out of order
**When** both sync
**Then** exactly one household row results (simulator cases added to the CI gate).

**Given** an ack is visible to the sender
**When** 30 days pass
**Then** the sender deletes its inbox and ack objects.

### Story 39.2: Add a personal expense to the household budget

As a member,
I want to put an expense I paid personally into our shared budget,
So that our budget reflects everything we spend together (FR-24, FR-25, FR-26, UX-DR20).

**Acceptance Criteria:**

**Given** a personal expense
**When** "Add to household budget" is chosen from its row menu (or a multi-select bulk action)
**Then** the dialog from mockup `09-p-transactions` shows the summary, a household category picker pre-selected by case-insensitive name match (`Same name` chip) using the last-known household categories, the three facts and the offline note.

**Given** confirmation
**When** saved
**Then** an `assign_upsert` is enqueued (39.1), a synced `household_links` row records the link, and the expense shows the `In household budget` chip; the household copy has no account, carries "From <Name>", and the chosen category.

**Given** an assigned original
**When** its amount, date, merchant or notes change
**Then** an `assign_upsert` with the same identity updates the household copy (recategorizing in the household does not touch the original).

**Given** "Remove from household budget"
**When** chosen
**Then** an `assign_remove` deletes the household copy (restorable 30 days) and the chip disappears.

**Given** an assigned original is deleted
**When** the user confirms the delete
**Then** a prompt offers "Remove both" / "Keep the household copy".

### Story 39.3: See member-added spending in the household budget

As a member,
I want to tell joint spending from what each of us added,
So that month-end reviews are clear (FR-24, UX-DR4, UX-DR12).

**Acceptance Criteria:**

**Given** household Budget
**When** it renders
**Then** Spent so far includes assigned expenses and its sub-line reads "…% of budget · $X added by members"; expanded categories show the paying card and the `From <Name>`/`From you` chip (mockup `06-hh-budget`).

**Given** the new `Everyone | Joint only | Added by members` filter
**When** a segment is selected
**Then** group/category totals and rows recompute for that subset; the selection persists per session.

### Story 39.4: Move an account or asset into the household with its history

As a member,
I want to move our joint account (or asset) from my ledger into the household with everything attached,
So that we stop tracking it twice (FR-29, FR-30, FR-31, FR-32, UX-DR21).

**Acceptance Criteria:**

**Given** a personal account, liability account or asset
**When** "Move to household…" is chosen
**Then** the review dialog from mockup `15-move-review` shows counts (transactions, income entries, recurring items; for assets, holdings), the category mapping (name match; unmatched marked `New in <household>`), the caution "Your personal net worth goes down by $X", and the transfer-conversion fact when applicable.

**Given** the account funds an active personal project
**When** the menu is opened
**Then** Move is disabled with a reason (mirrors story 31-5's delete block).

**Given** confirmation
**When** the bundle is built
**Then** it contains the item and its expenses, income entries, recurring templates and stock holdings with source uuids and the category mapping; transfers to accounts that stay personal are converted to an expense/income pair (FR-31); the bundle is enqueued as `move_bundle`; the personal row shows a "Moving…" chip.

**Given** the household ingests the bundle
**When** the sender observes the ack
**Then** the personal originals are deleted through ordinary captured deletes (restorable 30 days) and a toast confirms "<Item> is now in <household>"; until the ack, both copies exist and the personal one remains editable (edits after bundling are discarded with a warning shown in the chip tooltip).

**Given** crash, offline period or duplicate delivery between phases
**When** simulator cases run
**Then** the outcome is never a loss — at worst a temporary duplicate that resolves at ack (NFR-2).

### Story 39.5: "Is this the same account?" for the partner

As the partner,
I want to be offered to remove my personal copy of an account that was just moved in,
So that our household net worth isn't double-counted (FR-33, UX-DR22).

**Acceptance Criteria:**

**Given** a household account moved in by the partner
**When** the other member opens household Accounts and their personal ledger has an account with the same institution and type and a similar name or equal balance (matched on this computer from the personal dataset before the swap, cached LocalOnly)
**Then** the callout from mockup `16-duplicate` appears once per match.

**Given** "Yes — remove my personal copy"
**When** chosen
**Then** the personal account is deleted on next personal view via a captured delete (restorable 30 days) and the decision syncs to the member's other computers.

**Given** "No, they're different" or "Decide later"
**When** chosen
**Then** nothing is removed; "No" suppresses the prompt permanently for that pair, "Later" until next session.

---

## Epic 40: Household Today, shared projects, AI, and launch

The household gets its landing page, shared projects and AI awareness, and the feature ships with disclosures and release gates.

### Story 40.1: Household Today

As a member,
I want the household to open on a page showing where we stand and what my partner changed,
So that I'm caught up in seconds (FR-14, UX-DR13).

**Acceptance Criteria:**

**Given** household view Today
**When** it renders
**Then** it matches mockup `01-hh-today`: three stats (household net worth with month delta, budget left, shared projects), the "What changed since you last looked" feed and the "Who brings what" split bar with legend.

**Given** remote changes applied since this member last left household view on this computer
**When** the feed builds
**Then** it lists up to 10 human-readable entries (member, action, entity, amount, relative time) derived from applied sync messages via roster attribution, never from the partner's personal ledger; assigned expenses carry `From <Name>`.

**Given** no changes since last visit
**When** Today renders
**Then** the feed shows "Nothing new since <time>."

### Story 40.2: Shared savings projects

As a member,
I want to save toward shared goals funded from joint accounts,
So that we plan big purchases together (FR-11, UX-DR11).

**Acceptance Criteria:**

**Given** household Projects
**When** it renders
**Then** existing project cards, priority ordering and suggested monthly split work unchanged, plus "Set aside in <joint account>" and "Last added <Name> · $X · <date>" rows (mockup `05-hh-projects`).

**Given** creating or funding a project in household view
**When** choosing an account
**Then** only household-ledger accounts are offered; budget-category ↔ project links work as in personal.

**Given** both members reorder priorities concurrently
**When** synced
**Then** last change wins with no dialog.

### Story 40.3: AI that understands the household

As a member,
I want the assistant to answer questions about our household in household view,
So that I get insights on shared money without exposing private data (FR-16, FR-43, FR-44, HD-11).

**Acceptance Criteria:**

**Given** household view
**When** chat tools such as `get_net_worth` and `get_accounts` run
**Then** they read the household ledger plus `household_contribution_cache` items labelled by member, and no tool opens another dataset (test asserts the personal dataset path is never touched).

**Given** household view
**When** the system prompt is built
**Then** it states the user is viewing the household and names members by display name only.

**Given** a member's chat in household view
**When** the partner opens chat
**Then** they cannot see it (LocalOnly overlay, verified by an integration test).

**Given** hosted vs BYO routing
**When** an AI surface runs in household view
**Then** routing still goes through `ai/backend.rs` using the caller's own `hosted_ai` capability; statement import remains unreachable in household view.

### Story 40.4: Disclosure, documentation and copy

As a user,
I want Nixus to explain household sharing honestly before I use it,
So that I trust what is shared and stored (NFR-5, NFR-7).

**Acceptance Criteria:**

**Given** the web app
**When** Privacy Policy, Terms and the Classic/Advance pricing copy are updated in `src/content/{en,fr}.ts`
**Then** they state what household data is stored in Nixus Cloud, who can read it, what is deleted on departure, and the support erasure path; `verify:prerender` passes.

**Given** the desktop
**When** `settings.aboutLimitSingleUser` (EN/FR) and README's single-user limitation are updated
**Then** they describe household sharing accurately and the privacy-claims i18n test is updated, not deleted.

**Given** `docs/project-context.md`
**When** updated
**Then** it records the household rules: dataset kind, `SyncScope` guard, publish-not-replicate, no household-specific columns in data tables, and the Playwright mock rule for `household_status`.

**Given** `docs/runbooks/household-operations.md`
**When** completed
**Then** it covers manual removal, archived households, support erasure, reading `EVENT#` history, and running the isolation matrix.

### Story 40.5: Release gates and beta rollout

As the product owner,
I want every safety gate green before any beta couple uses Household,
So that no one's data is ever exposed or lost (NFR-1, NFR-2, NFR-6, HD-13).

**Acceptance Criteria:**

**Given** the production stacks
**When** the live isolation matrix (36.5) re-runs
**Then** every case passes and the run is recorded in the runbook.

**Given** CI
**When** the release pipeline runs
**Then** the household-scope simulator (incl. 39.1 and 39.4 cases), lifecycle tests, per-scope registry classification tests, scope source guard, the locale parity and accessibility specs (UX-DR25), and the full Playwright suite (incl. new household journeys: create → invite → accept, share toggle, assign, move review, grace banner, leave → copy) all pass.

**Given** the internal cohort
**When** enabled first (by granting Classic/Advance to internal accounts only)
**Then** after one week the AWS cost per active household is measured against NFR-6 and recorded before the beta cohort is invited.

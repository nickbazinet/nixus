---
title: Nixus Household
status: draft
created: 2026-12-02
updated: 2026-12-02
companions:
  - ../../architecture/architecture-household-2026-12-02/ARCHITECTURE-SPINE.md
  - ../../architecture/architecture-household-2026-12-02/IMPLEMENTATION-PLAN.md
  - ../../ux-designs/ux-household-2026-12-02/README.md
  - ../../epics-household.md
supersedes-scope-of:
  - _bmad-output/planning-artifacts/product-brief-nixus-2026-10-13.md (L92, L185 "household sharing out of scope")
  - _bmad-output/specs/spec-multi-device-sync/SPEC.md (L71 non-goal "household or partner sharing")
  - _bmad-output/planning-artifacts/ux-designs/ux-nixus-2026-08-01/EXPERIENCE.md (L39 "no household sharing")
---

# PRD: Nixus Household

## 0. Document Purpose

Defines **Household**: two Nixus Cloud users link their accounts and share a common view of their
finances (common net worth, shared assets, shared bank accounts, a shared budget and shared savings
projects) while each keeps a private personal ledger. This PRD is the hardened requirements and
scope. The architecture lives in the companion spine; the build order lives in the implementation
plan. Every decision below was either made by the owner on 2026-12-02 (marked **[OWNER]**) or is a
default proposed by this document (marked **[DEFAULT — confirm]**, indexed in §9).

This feature **reverses** a scope boundary that four earlier documents state explicitly ("the
product is single-user", "no household sharing"). Those documents get supersession notes (§8).

## 1. Vision

Couples manage money together but rarely *all* of it together. Today a Nixus couple runs two
disconnected ledgers, each tracking the same joint chequing account, each with a partial picture,
and no shared budget. Household gives them **one shared ledger for what they share, and a private
ledger for what they don't**, with a common net worth that combines the two on their terms.

Local-first is preserved: the household ledger is a normal Nixus dataset on each member's
computer. Every click reads and writes local SQLite; changes travel in the background through the
existing sync engine.

## 2. Target Users

- **Primary — the couple.** Two adults, each with their own Nixus Cloud account, each subscribed
  to a plan that includes household (Classic or above), each with sync on. They share at least one
  account (joint chequing, mortgage) and some expenses (groceries, rent).
- **Same user, multiple computers.** A member may use household on several computers, exactly like
  personal sync.

### Non-users (v1)

- Households of more than two people (families, roommates). The data model is N-ready; the limit
  is a server setting **[OWNER]**.
- Anyone without a plan granting `household_net_worth`, or without sync on **[OWNER]**.
- Advisors/accountants, read-only guests, children's accounts.
- Local-only (no cloud account) users.

## 3. Glossary

- **Member** — a Nixus Cloud account that belongs to a household. All members are equal; there is no
  owner/admin role.
- **Household** — the group (max 2 members in v1). A user belongs to at most one household.
- **Household ledger** — a co-owned Nixus dataset that every member reads and edits. It holds the
  **joint** items: joint accounts (incl. joint liabilities such as a mortgage), joint assets, the
  shared budget, shared projects, and household transactions.
- **Personal ledger** — the member's existing cloud dataset. Never readable by the other member.
- **Shared item** — a personal account, asset or liability the member has toggled "Share with
  household". The partner sees it **itemized and read-only** (name, type, balance/value)
  **[OWNER]**. Its transactions are never shared.
- **Common net worth** — joint items + every member's shared items.
- **Assigned expense** — a personal expense the member explicitly adds to the shared budget. It is
  **copied** into the household ledger with a link back to the original **[OWNER]**.
- **Move to household** — transfers a personal account/asset/liability *with its history* into the
  household ledger **[OWNER]**.
- **Household view / Personal view** — which ledger the app is currently showing. One at a time.
- **Grace period** — the 7 days after a member loses the household capability **[OWNER]**.

## 4. Features and Functional Requirements

### 4.1 Eligibility and gating

- **FR-1** Household requires the capability `household_net_worth`, granted by **Classic** and by
  every higher tier (Advance today) **[OWNER]**. Gates read the capability, never the tier
  (billing AD-1).
- **FR-2** **Every** member must hold the capability **[OWNER]**. Creating, inviting, accepting and
  obtaining household data access are refused server-side without it.
- **FR-3** Every member must have personal sync **switched on** (linked and not frozen), not merely be
  entitled to it **[OWNER]**. Create and accept are refused client-side if sync is off.
- **FR-4** While a member, turning personal sync off is blocked with an explanation ("Leave the
  household first") **[DEFAULT — confirm, D-A]**.

### 4.2 Forming a household

- **FR-5** Any eligible user who is not in a household can create one. They name it ("Our home")
  and choose the display name the partner will see.
- **FR-6** A member invites by **email address**. No email is sent in v1 **[OWNER]**; the invitee
  sees the pending invite in the app after signing in with an account whose **verified** email
  matches. The inviter is told to let their partner know.
- **FR-7** Creating an invite never reveals whether the address has a Nixus account (same response
  either way).
- **FR-8** An invite expires after 7 days, can be revoked by any member, and can be declined. At
  most 3 pending invites per household; the household cap (2) counts members plus pending invites.
- **FR-9** Accepting requires FR-1–FR-3 and that the invitee is in no other household. On accept,
  the household ledger downloads to the invitee's computer and opens in Household view.
- **FR-10** A member's other computers discover the household automatically after sign-in and
  download it in the background; no prompt.

### 4.3 Household ledger (co-owned)

- **FR-11** The household ledger supports, with the same pages and behaviour as personal: Home,
  Accounts (incl. liability accounts), Assets (incl. stock holdings), Net worth, Budget,
  Transactions, Income, Recurring, and **Projects** (incl. contributions and earmarks) **[OWNER]**.
- **FR-12** Not available in household view in v1: Retirement, Emergency fund, Car/Maintenance,
  Insights, Import (statement import), Danger zone, backup restore/import into the household.
  Navigation hides them in household view.
- **FR-13** Both members have full read/write on the household ledger. Concurrent edits merge with
  the existing sync rules (latest change wins per field; balances combine; deletes win and are
  restorable for 30 days). No merge dialogs.
- **FR-14** Changes made by the partner are attributed ("Changed by Alex") wherever the existing
  "changed on another device" cue appears.
- **FR-15** Household creation offers a starting budget: empty, the Canadian starter template, or
  **a copy of my personal budget categories** (targets copied, no transactions).
- **FR-16** Each member's AI chat conversations in household view are **private to that member**
  (never synced to the partner). Home widgets in household view are shared.

### 4.4 Shared items from the personal ledger

- **FR-17** Each personal account, asset and liability has a "Share with household" toggle, **off
  by default**.
- **FR-18** The partner sees each shared item itemized and read-only: name, type, institution,
  balance/value, currency, "as of" time. Never its transactions, notes, or history.
- **FR-19** A shared item's balance updates for the partner within about one sync interval while
  the sharing member's app is running and online, **regardless of which view they have open**.
- **FR-20** Turning sharing off removes the item from the partner's view on their next refresh.
- **FR-21** Personal net worth is **unchanged** by household membership **[OWNER]**: it never adds
  joint items or any share of them. (Ownership splits are v2.)

### 4.5 Common net worth

- **FR-22** Household net worth = household-ledger accounts and assets − household liabilities +
  each member's shared items (net). Shown with three sections: **Joint**, **<Member A> shares**,
  **<Member B> shares**, each with its own subtotal.
- **FR-23** Household net worth history is recorded as snapshots in the household ledger, one per
  date (two members recording on the same day produce one snapshot, not two), with the per-section
  breakdown.

### 4.6 Shared budget

- **FR-24** Spending against the shared budget = household-ledger transactions + assigned expenses
  **[OWNER]**.
- **FR-25** "Add to household budget" on a personal expense: the member picks a household category
  (suggested by name match); the expense is copied into the household ledger with no account
  (paid personally), marked "From <Member>". The personal expense shows an "In household budget"
  badge.
- **FR-26** Editing the original's amount, date, merchant or notes updates the household copy.
  "Remove from household budget" deletes the copy. Deleting the original prompts: also remove from
  household, or keep the copy.
- **FR-27** Assignments made offline are queued and delivered when online. Nothing is lost if the
  app quits in between.
- **FR-28** Settle-up / who-owes-whom and expense splitting are out of scope (§6).

### 4.7 Moving existing items into the household

- **FR-29** "Move to household" on a personal account, asset or liability moves it **with its
  history**: for an account, its transactions, income entries, recurring templates and stock
  holdings; for an asset, its holdings and value **[OWNER]**.
- **FR-30** Before confirming, a review screen shows: item count, the budget-category mapping
  (matched by name; unmatched categories are created in the household), and the consequence
  "This will no longer count in your personal net worth" (follows from FR-21).
- **FR-31** A transfer between the moved account and an account that stays personal becomes an
  ordinary income/expense on each side.
- **FR-32** The move is **never lossy**: the personal copy is removed only after the household has
  received the moved records; until then both exist. Removed personal records are restorable for 30
  days like any delete.
- **FR-33** **Duplicate handling:** when a household account looks like one the partner also tracks
  personally (same institution, type and similar name), the partner is offered "This is the same
  account — remove my personal copy" or "Keep tracking it personally". Nothing is removed
  automatically.
- **FR-34** Moving from household back to personal is out of scope for v1 (leaving keeps a full
  copy, §4.9).

### 4.8 Switching views

- **FR-35** A **Personal | Household** switcher sits in the app header for members. Switching is the
  existing fast profile hot-swap; the household view shows the partner's latest changes within a
  few seconds of opening it.
- **FR-36** The household ledger syncs **while Household view is open** **[OWNER]**. Shared-item
  publishing and assigned-expense delivery (§4.4, §4.6) run in the background regardless of view.
- **FR-37** Personal Home shows a **Household summary** card (household net worth, budget left this
  month) with "as of <time>" from the last time household was open on this computer.

### 4.9 Leaving, removal, lapse

- **FR-38** A member can **leave** at any time. Any member can **remove** the other
  **[DEFAULT — confirm, D-C]**. Both actions require confirmation.
- **FR-39** On leave or removal, the departing member keeps a **full private copy** of the household
  ledger as a new local profile ("Household copy — 2026-12-02"), no longer syncing **[OWNER]**. The
  remaining member keeps the live household. The departing member's shared items disappear from the
  household immediately and their published copies are deleted from the cloud.
- **FR-40** A household left with one member stays active; they can invite again. When the last
  member leaves, the household is archived (cloud copy retained, never deleted by a billing event;
  erasure on request via support) **[DEFAULT — confirm, D-D]**.
- **FR-41** **Lapse:** when a member loses `household_net_worth` (subscription ended at period end,
  per billing AD-11; Stripe dunning grace already applies before that) **[OWNER]**:
  - Days 0–7 (**grace**): the lapsed member's household access is **read-only**; the other member is
    unaffected **[OWNER]**. Both see a banner ("Alex's plan ended — household access ends on <date>").
  - Regaining the capability within grace restores full access with no data step.
  - At day 7: the lapsed member is **removed** (FR-39 applies: they keep a copy). Their personal sync
    is already frozen by billing AD-11.
- **FR-42** Removal is enforced by the server even if the lapsed member's app never runs again. Data
  access ends no later than 15 minutes after removal.

### 4.10 AI

- **FR-43** In household view, the AI assistant and AI surfaces read the household ledger and the
  members' shared items **[OWNER]**. They never read the partner's personal ledger (it is not on the
  computer). In personal view, they read only personal data, as today.
- **FR-44** Hosted AI eligibility stays per-member (`hosted_ai` capability, Advance). BYO precedence
  is unchanged. Statement import stays Bedrock-only and is hidden in household view for v1 (FR-12).

## 5. Non-Functional Requirements

- **NFR-1 Isolation (release gate).** A non-member can never read or write a household's cloud
  data; a member of household H1 can never read H2; a removed member loses access within 15 minutes;
  the partner can never read the other's personal prefix. Automated tests, release-blocking.
- **NFR-2 No lost data.** Moves, assignments, leave/removal and concurrent edits by two members on
  multiple computers lose nothing (convergence simulator extended to the household scope, 0 failures).
- **NFR-3 Local-first.** No household action blocks the UI on the network. Household view works
  offline; changes merge on reconnect.
- **NFR-4 Switch speed.** Personal → Household switch shows usable data in ≤ 1 s from local disk;
  partner changes appear ≤ 10 s after opening when online.
- **NFR-5 Privacy.** The server stores only membership metadata (sub, display name, household name,
  invite email as a keyed hash, timestamps). No log line contains an email, a display name or any
  financial value. Privacy Policy and Terms are updated before launch.
- **NFR-6 Cost.** Household adds < $0.05 per active household per month at beta scale.
- **NFR-7 i18n.** All new strings EN/FR (desktop i18next; account/web typed dictionaries).
- **NFR-8 Degradation.** Household service outages never block launch or the personal ledger;
  household view stays usable from local data with a clear "offline" state.

## 6. Out of Scope (v1)

- More than 2 members; roles/permissions; read-only guests; advisor access.
- Ownership percentages and including a share of joint items in personal net worth.
- Expense splitting, settle-up, IOUs between members.
- Moving items from household back to personal (other than leaving with a copy).
- Merging two existing personal ledgers into one household.
- Email notifications (invites, lapse warnings); push/real-time updates.
- Household in Retirement, Emergency fund, Car, Insights, Import.
- Multiple households per user; transferring a household.
- Client-side (end-to-end) encryption of household data (same as personal sync).

## 7. Success Metrics

| Outcome | Target |
| --- | --- |
| Cross-household / cross-user access incidents | 0 (release gate) |
| Lost-edit or lost-move incidents | 0 |
| Beta couples who form a household and use it weekly after 4 weeks | to be set after first cohort |
| Median time from invite to partner seeing the household | < 2 min of user effort |
| Support requests per household per month | trend down |

## 8. Documents to amend

Supersession notes (not rewrites) in: product brief 2026-10-13 L92/L185; sync SPEC L71; UX
EXPERIENCE.md L39 (+ decision log); `architecture-user-profile.md` L88 (tenancy asymmetry now has a
second tenant kind); billing INVESTIGATION D5 (capability now consumed; semantics broadened from
"net worth" to the whole household feature, wire name unchanged). Desktop string
`settings.aboutLimitSingleUser` (EN/FR), README "single-user" limitation, Privacy Policy, Terms,
pricing page copy for Classic/Advance ("Household: shared net worth, accounts and budget").

## 9. Open Decisions (all confirmed by the owner, 2026-12-02)

| # | Decision | Default |
| --- | --- | --- |
| D-A | Turning personal sync off while a member | Blocked until the member leaves |
| D-B | Moving a joint item drops it from personal net worth (consequence of FR-21) | Accepted, disclosed in the move review screen; ownership share is v2 |
| D-C | Can a member remove the other? | Yes, equal rights |
| D-D | Household with one member / zero members | One: stays active. Zero: archived, retained, support erasure |
| D-E | Chat privacy in household view | Chats private per member |
| D-F | Household currency | Same rules as personal (per-account currency, CAD totals) |
| D-G | Invite throttling | 3 pending per household, 10 invite creations per user per day |

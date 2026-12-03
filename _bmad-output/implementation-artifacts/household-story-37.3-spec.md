# Story 37.3 — Leave and remove from Settings (+ 37.7 in the same build)

Cited: FR-38, FR-39, FR-4, D-A, UX-DR19, UX-DR24, HD-9, HD-10. Mockups `19-leave`, `14-set-member`.
Backend already exists (37.1/37.2): `household_leave`, `household_remove_member`,
`household_dismiss_departure`, `HouseholdStatus.departure`, `Dataset.household_copy` on the wire.

## Plan (37.3, frontend only)

1. `lib/householdFormat.ts`: `householdCopyLabel(name, date)` + `localIsoDate()` — a TS mirror of
   `lifecycle::copy_label` (same ` — copy, ` join, same 80-char budget, same "the NAME gives way"
   truncation), so the dialog shows exactly the profile name the conversion will create.
2. `LeaveHouseholdDialog`: mockup `19-leave`'s four facts (private copy with the computed name,
   shared items stop showing, personal ledger untouched, coming back), `Cancel` + destructive
   `Leave household` (`variant="destructive"` = the `--over` tokens). No typed confirmation.
3. `HouseholdMemberPanel`: the other member's row gains a `···` menu with `Remove <Name>…`
   (`ProfileRowMenu`'s shape) → `RemoveMemberDialog` stating that <Name> keeps a private copy and
   the remaining member keeps the household; plus the mockup's `Leave <household>` footer row.
4. `HouseholdDepartureNotice`: mounted in `__root.tsx`, driven by `HouseholdStatus.departure`
   (37.2's marker, refreshed by `household:status`). "You're no longer in <household>. We saved a
   copy as a new profile." + `Open the copy` (selects the copy dataset) + dismiss →
   `household_dismiss_departure`.
5. `MemberLeftNote`: the remaining member's one-time `<Name> left <household> on <date>.`, derived
   from the roster's `removed` tombstone (`removed_at`), dismissible, dismissal persisted in
   `localStorage` keyed by household + member sub (`SetupIncompleteBanner`'s precedent).
6. `useDatasets.ts` `Dataset` gains `household_copy: boolean` (37.2 left it OPEN) and
   `ProfileRow` renders the UX-DR24 `Household copy` badge from it.
7. EN+FR copy under `household.*`, declared in `household-i18n.test.ts`'s exhaustive list.

## Auto-decisions (unattended)

- **The copy name is computed in TS, not fetched.** A command answering it would have to live in
  `commands/household.rs`, which another builder held for this window; `copy_label` is pure and
  the mirror is pinned by a vitest case per branch (plain, truncated, trimmed).
- **Shared items are a PROP, filled by 38.x.** The `household_shared` flags of 38.1 are not in the
  tree yet, so the fact renders the generic sentence ("items you share stop showing") until a
  caller passes names. The fact is never omitted: it is one of the mockup's four facts, and a
  departing member has to be told the partner loses sight of their items whether or not this build
  can enumerate them. Recorded in KNOWN ISSUES for 38.1/38.2 to wire.
- **The departure notice is an always-mounted shell component**, not a surface banner: the
  conversion can finish at launch before any surface has mounted, and the member may be anywhere.
- **The member-left note's dismissal is local (`localStorage`)**, not a backend flag: it is a fact
  about this screen on this computer, the roster tombstone is durable so the note can always be
  re-derived, and nothing in `household-state.json` may be written from a surface.
- `Remove <Name>…` is only offered for a LIVE other member, never for self (37.1/37.2 refuse
  self-removal client- and server-side) and never for a `removed` tombstone.

## Story 37.7 (same build, separate commit)

- `commands/sync.rs`: `refuse_disable_for_household` (pure, over the cached `HouseholdState`)
  refuses `household_requires_sync` for `active`/`grace`, passes for `removed` and for no state.
  Consulted from `sync_disable` BEFORE the actor is asked — local state only, never the network
  (FR-4/D-A: the answer must be the same offline).
- Settings › Sync gains the `Sync across my computers` row (rendered only while sync is enabled,
  so it is never a dead control): a household member sees it disabled with `Leave the household
  first` and a link to Settings › Household; anyone else gets the working `Turn off sync`.

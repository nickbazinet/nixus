# Story 36.9 — Switch between Me and the household (BUILDER spec)

Cited: FR-12, FR-35, FR-36, NFR-4, NFR-7, UX-DR1/2/3/25; HD-1 (one dataset per household), HD-9
(read-only), AD-6 (one hot-swap path), AD-16 (sync never blocks the UI). Mockups `01-hh-today`,
`07-p-today`.

## Plan

1. `lib/constants.ts`: `queryKeys.household = { all, status }` — one prefix, so 36.10's keys join a
   family one `removeQueries` sweeps.
2. `hooks/useHousehold.ts`:
   - `useHouseholdStatus()` — `household_status`, `staleTime: Infinity`, `retry: false`; answered
     from disk (NFR-8) so it never blocks a render. A failure degrades to "no household", never to
     an error surface: the switcher is always mounted.
   - `useHouseholdStatusEvents()` — the ONE `household:status` subscription (the sync-status rule:
     a second listener applies every transition twice). Called by the switcher only.
   - `useSwitchContext()` — wraps `selectDatasetMutationOptions` (AD-6: the picker's hot-swap path,
     `select_dataset` + `mark_picker_passed` + `clearProfileScopedState`, which REMOVES every cached
     entry rather than invalidating it) and re-seeds `household.status` + `activeDatasetId` from
     values already in hand, so the switcher itself does not flicker through a pending state.
   - `useHouseholdSwitcher()` — the view model: visible, context, name, sync dot, select, pending.
3. `lib/householdScope.ts`: `HOUSEHOLD_HIDDEN_ROUTE_PREFIXES`, `isHouseholdHiddenRoute`,
   `householdDestinations`, `householdSyncActive`, `personalDatasetIdOf`.
4. `components/household/HouseholdSwitcher.tsx` — `role="radiogroup"`, two `role="radio"` buttons,
   roving `tabIndex`, Left/Right/Up/Down + Home/End, `focusRing`, green `bg-good` dot on the
   household option while its sync is live. Plus `HouseholdHeaderAvatars` (both faces, mockup 01).
5. `components/household/HouseholdRouteGuard.tsx` — in household view a hidden route redirects to
   household Today (`/`, `replace`).
6. Scoping call sites: `TopBar` (switcher, avatars, placeholder), `PageHeader` (eyebrow),
   `AppSidebar` (Car), `DestinationNav` (Insights + Where to put your money + Retirement),
   `YourDataSettings` (Danger zone), `routes/index.tsx` (Emergency fund card), `__root.tsx` (guard).
7. i18n: `household.*` in en + fr, with `settings.aboutLimitSingleUser` rewritten in BOTH (the 36.1
   guard retires that claim the moment the first `household.*` key exists — deliberate, see ledger).
8. EVERY Playwright spec's Tauri mock answers `household_status` with "not a member" (mechanical,
   scripted); new `household-switcher.spec.ts` covers both directions + keyboard.

## Auto-decisions (unattended; no HALT, spec self-approved)

- **"Me" is derived, not stored.** No command answers "which dataset is my personal one", so
  `personalDatasetIdOf` reads the registry: the household entry's `cognito_sub`, then the most
  recently created `cloud-linked` entry for that sub (Rust's own `most_recent_for_sub` tie-break).
  Resolving to nothing leaves Me disabled rather than opening a guessed profile. Ledger: OPEN.
- **The second avatar is the household's monogram**, not the partner's face: no local command
  exposes the member list (`household_status` carries none, `GET /me` is not surfaced). 36.10 needs
  the roster for mockup `14-set-member`, so it lands the real second face there. Ledger: OPEN.
- `list_datasets` is fetched only `enabled: isMember`, so a non-member's shell adds exactly ONE
  invoke (`household_status`) and the mock audit stays one command wide.
- The sync dot reads the ACTIVE dataset's `sync_status` (there is one status per open dataset), so
  it is shown only on the household side while that ledger is open — exactly the two mockups.
- `removed` is not a member: no switcher (HD-10; 37.2 owns the local copy).
- No `householdMessageKey` map here: this story renders no service error. 36.10 owns it (36.2 line).
- Insights/Car/Import/Where-to-put-your-money are hidden AND redirected; Retirement and Emergency
  fund are hidden through their own entry points (the Insights child, the Today card, the
  Where-to-put-your-money panel). In-page Import CTAs on money surfaces are 36.11's. Ledger: OPEN.

# Story 40.4 — Disclosure, documentation and copy

Cited: NFR-5, NFR-7, FR-38..FR-42, PRD §4.9 / §6 / §8, HD-3 (broker, one bucket),
HD-5 (membership records, invite email as keyed hash), HD-8 (publish, not
replicate), HD-9 (lapse/grace/removal + object cleanup), HD-12 (allow-list logs).

## Plan

(a) `apps/web/src/content/**` — one commit, `apps/web` files ONLY, `[skip ci]`:
- `legal.en.ts` / `legal.fr.ts`: a **Nixus households** section in BOTH documents
  (Terms after "Optional Nixus Cloud storage"; Privacy after the same section).
  States: what is stored in Nixus Cloud (membership metadata = account ids,
  display name, household name, timestamps, audit trail; invite email ONLY as a
  keyed hash — HD-5/NFR-5; the household ledger itself stored like personal sync
  data, readable by the household's members), who can read it (the two members;
  never the partner's personal ledger; a shared item is one line — name, type,
  institution, balance — HD-8), what is deleted on departure (the departing
  member's published items + their inbox; they keep a private local copy; the
  household copy stays with the remaining member; last member out ⇒ archived,
  retained, never deleted by a billing event — FR-39/FR-40), the 7-day read-only
  grace + server-enforced removal (FR-41/FR-42), and the support erasure path.
- `en.ts` / `fr.ts`: Classic plan `features` now read
  "Household: shared net worth, accounts and budget" (fr: "Ménage : valeur
  nette, comptes et budget partagés"), the Classic teaser matches, and the
  compare-table row is "Household sharing" with a hint naming what is and is not
  shared. One new `privacy.flows` row ("Household sharing") — that table is the
  page's honest "what leaves your computer" list and household was absent from it.
- Gates: `pnpm --filter @nixus/web test` (the typed-dictionary parity +
  FR-typography + vocabulary suite) and `build` + `verify:prerender`.

(b) `README.md` single-user limitation. Desktop `settings.aboutLimitSingleUser`
EN/FR was already rewritten in 36.9 ("Sharing with a partner happens in a
separate household ledger, never inside your own profile.") and
`privacy-claims-i18n.test.ts` already passes on its post-household branch —
VERIFIED, not edited (editing it would churn a coherent guard).

(c) `docs/project-context.md`: the household rules (HD-1 dataset kind, HD-2
`SyncScope` guard, HD-8 publish-not-replicate, no household columns in data
tables, the `household_status` Playwright mock rule, inbox/outbox, the read-only
guard, AI reads only the active dataset).

(d) `docs/runbooks/household-operations.md`: a new §9 for what 36.1–37.5 did not
write — manual removal, archived households, support erasure, reading `EVENT#`
history, plus pointers to the existing §1 (owner prerequisites), §4 (isolation
matrix) and §5/§6 (lifecycle + DLQ alarms) rather than duplicating them.

## Auto-decisions (unattended)

1. **`apps/account` NOT edited.** It lists the *capabilities of the signed-in
   account's own plan* (`billing.capability.household_net_worth` →
   "Household net worth"), not a marketing plan-feature list. That label names
   the Stripe capability key, billing/account must not learn household concepts
   (37.4's rule), and an `apps/account/**` commit deploys `nixus-account` via
   `account-ci.yml`. So: no change, no deploy, no `[skip ci]` needed there.
2. The web commit carries `[skip ci]` and ONLY `apps/web/**`. `web-ci.yml`
   deploys production on `apps/web/**`, so this copy would otherwise ship before
   the owner releases household. OWNER ACTION recorded. **`[skip ci]` only skips
   THIS push**: any later push touching `apps/web/**` (or
   `packages/shared/**`/`pnpm-lock.yaml`) deploys the site *including this copy*.
3. Only three privacy "layers" cards exist and they are index-matched to
   `LAYER_STYLE` in `PrivacyPage.tsx`, so household is disclosed in the
   `flows` table (keyed by `situation`, safely extensible) and not as a 4th card.
4. The runbook is EXTENDED with §9 and a §10 index row; no existing section was
   rewritten (36.1/36.3/36.5/37.5 own them).

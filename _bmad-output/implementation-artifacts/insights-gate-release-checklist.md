# Insights on Classic — release checklist (owner)

Everything the agent could do is done and pushed: contract, docs, Rust gate, desktop gate, tests, and the
web patch. What remains is yours, **in this order**. HARD STOP before step 5: do not release the desktop
build before steps 1–4, or a paying Classic subscriber could be locked out of Insights (IG-3, NFR-1).

## 0. Approve the pending deploys (GitHub) — DONE 2026-12-03 (contract deployed; only a later script-only Billing CI run may still wait)

- [ ] GitHub → Actions → for the newest run of **Billing CI**, **Account CI**, **API Bedrock CI**,
      **Household CI** on `master`: *Review deployments* → approve `production`. (The `production`
      environment requires your review; the agent does not approve its own deploys.)
- [ ] Confirm `nixus-billing` and `nixus-account` deployed green. Until `nixus-billing` knows `insights`,
      Stripe must not list it (the server drops unknown names).

## 1. Stripe (live), Dashboard only — DONE 2026-12-03

- [ ] Product **Classic** → metadata `nixus_capabilities` = `household_net_worth,insights,multi_device_sync`
- [ ] Product **Advance** → metadata `nixus_capabilities` = `hosted_ai,household_net_worth,insights,multi_device_sync`

The field is **replaced**, not merged. The Advance trial Price shares the Advance Product.

## 2. Catalog check (runbook §3) — DONE, OK x5

```bash
set -euo pipefail
export BILLING_API_ENDPOINT=https://api.nixusapp.com/v1/billing REQUIRED_CAPABILITY=insights
curl -sS "${BILLING_API_ENDPOINT}/plans" | python3 -c '
import json, os, sys
required = os.environ["REQUIRED_CAPABILITY"]
plans = json.load(sys.stdin)["plans"]
missing = [p["lookup_key"] for p in plans if required not in p["capabilities"]]
for p in plans:
    print(p["tier"], p["lookup_key"], sorted(p["capabilities"]))
print()
print("MISSING" if missing else "OK", required, missing or "")
sys.exit(1 if missing else 0)
'
```

- [ ] Prints `OK insights` for all five lookup keys (the catalog cache lasts up to 5 minutes).

## 3. Reconverge existing records (AWS profile `temp`) — DONE: updated 2, admin_updated 6, re-run 0

```bash
export AWS_PROFILE=temp AWS_REGION=us-east-1
S=apps/api-billing/scripts/reconverge-entitlements.ts
A="--table=nixus-billing-billing --plans-endpoint=https://api.nixusapp.com/v1/billing"
node --experimental-strip-types $S $A            # dry run
node --experimental-strip-types $S $A --apply    # write
node --experimental-strip-types $S $A            # dry run again
```

- [ ] First dry run (measured 2026-12-03, after the Stripe edit): `would_update 2` (1 live Classic, 1 live
      Advance Stripe subscription), `admin_would_update 6` (Epic G backfill records), `skipped_unusable_key 0`,
      `scanned 13`, `paid 8`.
- [ ] `--apply`: `updated 2`, `admin_updated 6`, `skipped_version 0`, `failed 0`.
- [ ] Second dry run: `would_update 0`, `admin_would_update 0`.
- [ ] Record the counters in `docs/runbooks/billing-operations.md` §3a.

`--apply` refuses to run while any plan in `GET /plans` lacks `insights`.

## 4. Manual QA matrix (on a release-candidate desktop build, never on real data)

- [ ] **Local profile**: Insights tab visible, every sub-tab shows the locked page, "Create a Nixus Cloud
      account with this profile" opens the browser sign-up, Today / Home / Net worth unchanged, the YTD card
      opens the locked Year summary.
- [ ] **Free account → Checkout → unlock**: "Add Insights to my plan" opens Classic Checkout in the system
      browser; after paying and returning to the app, Insights unlocks in place (the entitlement is
      re-read on window focus and Rust revalidates at most once per 5 minutes, so allow a few minutes).
- [ ] **Classic offline over 24 h**: statement older than 24 h with no network → "We couldn't confirm your
      plan" with Try again, **no** Checkout button; reconnect → Try again → Insights opens.
- [ ] **Retirement settings survive**: set pension and age on a paid build, downgrade/lock, upgrade again,
      values are still there. The "moved" notice appears once, "Got it" persists.
- [ ] **Household view**: Insights stays hidden.
- [ ] **Advance**: all four pages; AI card in Spending trends still follows its own rule (own key or hosted AI).

## 5. Release the desktop build

- [ ] Bump to **v0.6.0** with the `version-bump` skill.
- [ ] Publish the desktop release (`release.yml`, owner only).

## 6. Marketing copy (after the release is published)

- [ ] `git apply _bmad-output/implementation-artifacts/insights-gate-web-copy.patch`
- [ ] `git add apps/web && git commit -m "feat(web): Insights moves to Classic" && git push` → `web-ci` deploys.
- [ ] Note: `web-ci` was already red on `master` before this feature (`tests/e2e/bilingual.spec.ts:134`,
      announcement bar on FR pricing). Fix or skip that first, or the deploy job will not run.

## Draft release notes

**EN**: Insights (Spending trends, Year summary, Projection, Retirement) is now part of Nixus Cloud Classic and
Advance. Your saved settings are kept.

**FR** : Les analyses (Évolution des dépenses, Bilan de l’année, Projection, Retraite) font maintenant partie de
Nixus Cloud Classic et Advance. Vos paramètres enregistrés sont conservés.

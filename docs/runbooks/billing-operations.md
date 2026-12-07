# Runbook — Nixus Cloud billing (`nixus-billing`) operations

Owner: Nixus operator (single-operator service)
Stack: `nixus-billing` · account `760573627796` · region `us-east-1` · Stripe mode **test**

This stack is **deployed and verified end to end in test mode**: a real sandbox
payment converged a real entitlement, the signed statement verified against the
public key embedded in the desktop binary, a replayed webhook event was a no-op,
a stale event did not downgrade, and a `livemode` mismatch was refused. This
runbook documents a working system, not a plan.

---

## 0. What this stack is and what it owns

| Owns | Does not own |
|---|---|
| The `ENTITLEMENT`, `BILLING_CUSTOMER` and `EVENT#<id>` records in its own table | The Cognito user pool, its `nixus-api` resource server, or the `api.nixusapp.com` domain itself |
| The KMS key that signs the entitlement statement | The Stripe catalog's Dashboard-only settings (Customer Portal, Managed Payments, dunning) |
| Six routes under `/v1/billing`: `POST /checkout`, `POST /portal`, `GET /entitlement`, `POST /admin/override`, `POST /webhook`, `GET /plans` | The desktop's local verification of a statement, or `nixus-bedrock-api`'s own quota table |

**The `ENTITLEMENT` record is the sole entitlement authority, and it has exactly
two writers: the Stripe webhook handler and the admin override.** No console
write, no third route and no other stack ever changes it. Every consumer — a
device verifying a statement offline, or a server reading the record directly —
answers "is this account entitled" from this one place.

---

## 1. Stripe Customer Portal configuration — OWNER ACTION, Dashboard only

**Status: one item outstanding, and it is narrower than it looks.** Read back
from the sandbox on 2026-11-19 (configuration `bpc_1UdNTSDiCdBE8Cwu...`, the
account default):

| Feature | State | How |
| --- | --- | --- |
| Cancel subscription | **enabled** | Stripe default, untouched |
| Payment-method update | **enabled** | Stripe default, untouched |
| Plan switching — the feature | **enabled** | set by `stripe-sandbox-setup.ts`, with `default_allowed_updates: ["price"]` and `proration_behavior: create_prorations` |
| Plan switching — **which products** | **NOT SET** | **cannot be set by API; Dashboard only** |

> **Measured limitation, 2026-11-19.**
> `features.subscription_update.products` is **silently dropped**. Stripe accepts
> the array with no error and returns a configuration in which the field is
> absent entirely — not `[]`, not `null` — and a fresh retrieve agrees. So the
> API can turn plan switching on and set its proration behaviour, but it cannot
> restrict which products a customer may move between. **That is the one piece
> of Dashboard work left**, and it is why `stripe-sandbox-setup.ts` deliberately
> does not check `products` when deciding whether the configuration is already
> correct: a field that can never be set would make every run re-apply forever.
>
> Re-tested on CREATE as well as UPDATE, and with `payment_method_update`
> explicitly enabled, in case the drop was an update-only quirk: `products` is
> absent in the create response, in the update response, and on a fresh
> retrieve of both. It is a genuine account/Managed-Payments restriction, not a
> call-shape mistake.
>
> **Two side-facts from that test, both real gotchas:**
> - Enabling `subscription_update` on a configuration whose
>   `payment_method_update` is disabled is **rejected**: *"Cannot enable
>   subscription updates while payment method update is disabled."* The account
>   default already has it on, so an update to that configuration never hits
>   this — but a freshly created one defaults it OFF and will.
> - Portal configurations **cannot be deleted**, only deactivated. The probe
>   created during that test is left `active: false` and is harmless; do not go
>   looking for a delete call that does not exist.

Re-read the current state before touching anything:

```bash
set -euo pipefail
# Prints the three feature flags. Reads only; never writes.
node --experimental-strip-types - <<'NODE'
import Stripe from "stripe";
const s = new Stripe(process.env.STRIPE_SECRET_KEY, { apiVersion: "2026-10-28.endive" });
for (const c of (await s.billingPortal.configurations.list({ limit: 10 })).data) {
  const f = c.features;
  console.log(c.id, "default=" + c.is_default,
    "cancel=" + f.subscription_cancel?.enabled,
    "payment_method=" + f.payment_method_update?.enabled,
    "switch=" + f.subscription_update?.enabled);
}
NODE
```

Dashboard path: **Settings → Billing → Customer portal.**

The three items, for completeness:

1. **Cancel subscription.** Already on.
2. **Payment-method update.** Already on. This is the ONLY route by which a
   Managed Payments customer can change their card — Stripe does not permit
   updating `subscription.default_payment_method` through the API, which is why
   no such path exists anywhere in this codebase.
3. **Plan switching**, limited to the two tiers this catalog publishes:
   `classic` ⟷ `advance`.

Then set the **dunning / smart-retry schedule** on the same Billing settings
page. This is the **only** grace period in the system — Nixus hard-codes none.
A past-due subscription keeps whatever access Stripe reports as live; when
Stripe calls the subscription `canceled`, the entitlement follows at the next
convergence.

> **AD-16's switch-plan tax question: VERIFIED 2026-11-19, under Managed
> Payments, in the sandbox.** Stripe's documentation never affirmatively
> confirms it, so it was measured against a real `classic` subscription created
> through Checkout and a preview of the switch to `advance`:
>
> | | subtotal | tax | total |
> | --- | --- | --- | --- |
> | Live `classic` invoice | 999 | **150** | 1149 CAD |
> | Preview of switch to `advance` | 2999 | **449** | 3448 CAD |
>
> Tax **is** recalculated. The preview carries two tax components (150 + 299)
> rather than carrying the original forward, the rates match Quebec GST+QST
> (150/999 = 15.0%, 299/1999 = 14.96%), and the proration lines are correct:
> −999 credit for unused `classic`, +1999 for remaining `advance`, +1999 for the
> next period. Portal **session creation** was separately confirmed working
> (`POST /portal` returns a usable URL).
>
> The portal UI is a surface over the same `subscriptions.update` call this
> preview exercised, so enabling plan switching in the Dashboard does not
> reopen the tax question. Re-measure only if the Stripe API version moves.

---

## 2. Changing a price with no deploy (AD-6)

A Stripe Price's amount is immutable once created. Changing an advertised price
is **always** a new Price, moved onto the existing `lookup_key` with
`transfer_lookup_key: true`:

```bash
set -euo pipefail
: "${STRIPE_SECRET_KEY:?set STRIPE_SECRET_KEY to a sandbox key, sk_test_ or rk_test_}"
: "${LOOKUP_KEY:?set LOOKUP_KEY to the Price lookup_key being repriced, e.g. classic_monthly_cad}"
: "${NEW_UNIT_AMOUNT_CENTS:?set NEW_UNIT_AMOUNT_CENTS to the new integer minor-unit amount}"
: "${PRODUCT_ID:?set PRODUCT_ID to the Stripe Product this Price belongs to}"

curl -sS https://api.stripe.com/v1/prices \
  -u "${STRIPE_SECRET_KEY}:" \
  -d "product=${PRODUCT_ID}" \
  -d "currency=cad" \
  -d "unit_amount=${NEW_UNIT_AMOUNT_CENTS}" \
  -d "recurring[interval]=month" \
  -d "lookup_key=${LOOKUP_KEY}" \
  -d "transfer_lookup_key=true"
```

**Existing subscribers keep their current Price at their grandfathered rate.**
`transfer_lookup_key: true` moves the `lookup_key` onto the new Price
atomically; it does not touch any subscription already billing against the old
one. Only a *new* checkout picks up the new amount.

The catalog TTL — the template's `CatalogCacheTtlSeconds` default, **300
seconds** — is the exact advertised-versus-charged drift window: for up to that
long after a price change, `GET /plans` can still answer with the old amount
while a new checkout, which reads Stripe directly rather than the cache, already
charges the new one. No layer above this TTL may add a second cache; CloudFront
and every client derive their own bound from `cache_ttl_seconds` in the
response body.

**Measured:** a price change propagated to `GET /plans` in **270 seconds**
against this 300-second TTL, with no deploy required.

Verify the new amount is live:

```bash
set -euo pipefail
curl -sS https://api.nixusapp.com/v1/billing/plans | \
  python3 -c '
import json, sys
data = json.load(sys.stdin)
for plan in data["plans"]:
    print(plan["lookup_key"], plan["unit_amount_cents"], plan["currency"])
'
```

---

## 3. Adding a tier with no deploy

A **new tier that reuses existing capabilities** — say, an annual variant of
`classic` — is Stripe Dashboard-only:

1. Create a Product with metadata `nixus_tier`, `nixus_capabilities` (from the
   existing, already-granted set), and optionally `nixus_monthly_request_limit`
   and `nixus_display_order`.
2. Create a Price on that Product with a `lookup_key` following the
   `<tier>_<interval>_<currency>` convention (e.g. `classic_yearly_cad`).
3. Add that `lookup_key` to the `CatalogLookupKeys` stack parameter — a
   parameter change, deployed once, with no code change.

**A brand-new CAPABILITY is a release, in both `packages/shared/src/types/billing.ts`
(`BILLING_CAPABILITIES`) and the desktop's `entitlements.rs` mirror.** The union
is closed at compile time on purpose: a gate that tests a union member is
exhaustive, where a lookup against a runtime list can silently miss a
capability nobody meant to grant. That closedness is what makes "add a tier"
free and "add a capability" a deliberate, reviewed release — do not shortcut it
by inventing a capability name in Stripe metadata that the union does not
already contain. A name the union does not recognise is dropped and logged;
it never reaches an entitlement.

### Verifying a capability a release depends on

A capability may be **granted before any code consumes it** (§4.1 of the billing
investigation permits exactly this, and `household_net_worth` was reserved that
way). The consequence is that the grant has to be verified from the **live
catalog** before the feature that reads it ships — a capability nothing consumed
yet is a capability nobody noticed was missing from a tier.

The authority is Stripe, not this repository. The committed fixture
`apps/api-billing/scripts/stripe-sandbox-setup.ts` sets
`nixus_capabilities` for all five Prices, and `src/lib/catalog.test.ts` proves
the parser reads them — neither says anything about what the live Products carry
today. Read the deployed catalog instead; `GET /plans` is public, needs no
credential, and returns what the authority actually resolved:

```bash
set -euo pipefail
: "${BILLING_API_ENDPOINT:?set BILLING_API_ENDPOINT, e.g. read from the stack output ApiEndpoint}"
: "${REQUIRED_CAPABILITY:?set REQUIRED_CAPABILITY to the capability the release depends on}"

curl -sS "${BILLING_API_ENDPOINT}/plans" \
  | python3 -c '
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

**`household_net_worth` must be listed by every paid tier — Classic and Advance,
monthly, yearly and the Advance trial Price.** It gates the whole household
feature, not only a net-worth view: forming a household, the co-owned ledger, the
shared budget and the brokered storage credentials all read it, on the device and
again server-side in the household broker. A tier missing it refuses a paying
member with `premium_required`, which they cannot self-diagnose.

If a tier is missing it, the fix is **Dashboard-only and needs no deploy**: add
the name to that Product's `nixus_capabilities` metadata (comma-separated,
alongside the ones already there — the field is replaced, not merged), then
re-run the check above. Entitlements converge on the subscriber's next webhook
event; an existing subscriber who needs it sooner is served by the admin override
(§5).

Record the date and result of the check in the household runbook's Phase 0 table:
`docs/runbooks/household-operations.md` §1.

---

## 3a. Adding a capability to an existing tier

Use this when a capability that already exists in the closed union starts being
granted by a tier that already has paying subscribers (Insights on Classic is the
first case: `insights` joins Classic and Advance). §3 covers a *new* tier; this
covers the harder case, where **existing records must converge too**, because a
Stripe Product edit only reaches a subscriber on their next webhook event — up to a
year away on a yearly plan.

The order is fixed — **contract before Stripe before reconverge** — because the
server drops a capability name it does not know (AD-6): Stripe must never list a
name the deployed authority cannot parse.

1. **Deploy the contract** through GitHub Actions (push to `master`; never
   `sam deploy`). The union, the signed-statement parser and the account labels
   must all know the name. Wait for `billing-ci.yml` and `account-ci.yml` to go green.
2. **Owner edits the live Product `nixus_capabilities` in Stripe** (live mode, Dashboard
   only; the field is **replaced**, not merged, so paste the full value). For Insights:
   - Classic: `car_module,household_net_worth,insights,multi_device_sync`
   - Advance: `car_module,hosted_ai,household_net_worth,insights,multi_device_sync`
3. **Run the §3 check** with `REQUIRED_CAPABILITY=insights` and the stack output
   `ApiEndpoint`. It must print `OK insights` for all five lookup keys.
4. **Reconverge existing records** with `apps/api-billing/scripts/reconverge-entitlements.ts`
   (AWS profile `temp`). `--capability=<name>` and `--tiers=<tier,tier>` are both required:
   `classic,advance` for a Classic feature (Classic includes Advance), `advance` for an
   Advance-only one. Only records of those tiers gain the capability. Dry run first, then `--apply`. `--apply` refuses to run unless the
   published catalog lists the capability on every plan of the `--tiers` you pass, and refuses when the catalog would
   REMOVE a capability a subscriber holds (a wrongly edited Product), so a stripe-sourced record
   can never be recomputed without it or lose another:

   ```bash
   set -euo pipefail
   : "${BILLING_TABLE:?set BILLING_TABLE to the nixus-billing stack output BillingTableName}"
   : "${BILLING_API_ENDPOINT:?set BILLING_API_ENDPOINT to the stack output ApiEndpoint}"

   export AWS_PROFILE=temp AWS_REGION=us-east-1
   node --experimental-strip-types apps/api-billing/scripts/reconverge-entitlements.ts \
     --capability=<name> --tiers=<classic,advance|advance> \
     --table="${BILLING_TABLE}" --plans-endpoint="${BILLING_API_ENDPOINT}"           # dry run
   node --experimental-strip-types apps/api-billing/scripts/reconverge-entitlements.ts \
     --capability=<name> --tiers=<classic,advance|advance> \
     --table="${BILLING_TABLE}" --plans-endpoint="${BILLING_API_ENDPOINT}" --apply   # write
   ```

   The script holds no KMS grant and signs nothing: it clears each written record's
   `statement` to `""`, and the next `GET /entitlement` re-signs it. Every write is
   conditional on the record's `version`; a race is counted as `skipped_version` and never
   retried blindly. Live admin overrides keep their expiry; the Epic G backfill records
   appear as `admin_would_update`.
5. **Re-run the dry run.** It must report `would_update 0` and `admin_would_update 0`.
6. **Record the counters** in the table below, dated.

   The 2026-12-03 row is a dry run against the live table with `GET /plans` still lacking
   `insights`: the 6 admin records (Epic G backfill, `advance`) would gain it, and the 2 live
   Stripe subscriptions (1 Classic, 1 Advance) show `already_granted` only because the catalog
   has not changed yet. After step 2 they will read `would_update 2`.

| Date | Step | scanned | paid | already_granted | would_update | admin_would_update | updated | admin_updated | skipped_version | skipped_unusable_key |
|---|---|---|---|---|---|---|---|---|---|---|
| 2026-12-03 | dry run, catalog check MISSING (Stripe not yet edited, `--apply` withheld) | 13 | 8 | 2 | 0 | 6 | 0 | 0 | 0 | 0 |
| 2026-12-03 | dry run after the contract deploy and the Stripe edit: Advance lists `insights`, Classic lists only `household_net_worth` (Classic Product metadata wrong), `--apply` withheld | 13 | 8 | 0 | 2 | 6 | 0 | 0 | 0 | 0 |
| 2026-12-03 | dry run after Classic metadata fixed, catalog `OK insights` x5 | 13 | 8 | 0 | 2 | 6 | 0 | 0 | 0 | 0 |
| 2026-12-03 | `--apply` | 13 | 8 | 0 | 0 | 0 | 2 | 6 | 0 | 0 |
| 2026-12-03 | dry run after apply (must be 0 to update) | 13 | 8 | 8 | 0 | 0 | 0 | 0 | 0 | 0 |
| 2026-12-07 | `car_module`: dry run after the contract deploy and the Stripe edit, catalog `OK car_module` x5 | 13 | 8 | 0 | 2 | 6 | 0 | 0 | 0 | 0 |
| 2026-12-07 | `car_module`: `--apply` | 13 | 8 | 0 | 0 | 0 | 2 | 6 | 0 | 0 |
| 2026-12-07 | `car_module`: dry run after apply (must be 0 to update) | 13 | 8 | 8 | 0 | 0 | 0 | 0 | 0 | 0 |

---

## 3b. Free trials

A trial is a **second Price on the same Product**, carrying `nixus_trial_days`
in its own **PRICE** metadata. `advance_trial` is that Price for Advance
monthly: the same tier, the same grant and the same amount it converts to, with
a 7-day trial in front of it.

1. Create the Price on the existing tier Product, with the ordinary monthly
   amount, a `lookup_key` (`advance_trial`), and PRICE metadata
   `nixus_trial_days = 7`.
2. Add that `lookup_key` to `CatalogLookupKeys` and deploy the parameter.
3. Nothing to switch on for trial emails. Under Managed Payments, Stripe (as
   Link, the merchant of record) always sends a **trial start email** that
   confirms the subscription and the trial end date, and sends a trial-ending
   reminder email only for trials **longer than 7 days**. The Dashboard's
   trial-ending setting does not apply to Managed Payments subscriptions. A
   7-day trial therefore gets the start email and no reminder, which is what
   card-network rules require for a trial of that length. Lengthening the trial
   past 7 days brings the automatic reminder with it. Never in a sandbox:
   neither email can be verified there.

**Why the trial length has to be metadata rather than a Price setting.** A
Checkout Session honours a trial only when the session asks for one:
`subscription_data.trial_period_days` (or `trial_end`) is the documented
parameter. A trial configured on the Price object is not read by Checkout —
`recurring.trial_period_days` is not even a creatable Price parameter — and the
newer Trial Offer objects are documented as unsupported by Checkout Sessions
outside a private preview. So `POST /checkout` reads `nixus_trial_days` from the
catalog entry and passes it at session creation. A trial set only in the
Dashboard on the Price would be silently ignored and the customer charged
immediately.

**An unparseable `nixus_trial_days` refuses the Price.** A non-integer, a zero
or negative value, or anything above 730 days (Stripe's maximum) drops the Price
from the catalog and emits `CatalogMetadataMalformed`. A Price advertised as a
trial that Checkout would open at full price is the one failure a customer would
call fraud, so it fails closed rather than selling.

**The card is collected up front.** `payment_method_collection` is left at its
default, so Checkout takes a card and the subscription converts automatically at
the end of the trial. `trial_settings` is therefore never sent: its only purpose
is the missing-payment-method case, which cannot arise.

**Managed Payments supports trials.** `subscription_data.trial_period_days` is
absent from its forbidden-parameter table, and its changelog records both the
trial confirmation email and optional no-card trials.

**Repeat trials are NOT prevented.** Stripe has no per-customer "one trial ever"
rule, and nothing in this service enforces one. The account app offers the trial
only to an account whose entitlement has never carried a Stripe state, which
stops the ordinary repeat but not a determined one (a second Nixus account, or
an account whose subscription has since been deleted). Terms reserve the right to
refuse a repeat trial. If this needs real enforcement, the cheapest honest
mechanism is a `trial_used_at` attribute on the `BILLING_CUSTOMER` item, written
when a trialing subscription first converges and condition-checked at checkout.

---

## 4. Discount codes

Coupons and promotion codes are created in the **Dashboard**, not by this
service. Two rules govern how they reach checkout:

- **`allow_promotion_codes` and a direct `discounts` parameter on a Checkout
  Session are mutually exclusive.** `POST /checkout` passes the caller's
  `promotion_code`, when supplied, as a `discounts` entry — it never sets
  `allow_promotion_codes: true` on the same session, which Stripe would refuse.
- **An invalid or expired code returns `promotion_invalid`.** The submitted
  code is never echoed back in the error body (AD-8, AD-14): a client that
  wants to show the user what they typed has to keep its own copy of the input
  field.

---

## 5. The admin override (AD-2)

**This REPLACES the manual `put-item` grant.** There is no path left by which
an operator writes an `ENTITLEMENT` item directly — `hosted-ai-rollout.md` §3.2
describes that mechanism for a different table and a different stack, and the
admin route below supersedes it for billing entitlements. Do not `put-item`
against `BillingTable` under any circumstance: AD-2 requires exactly two
writers of the entitlement record, and a console write is an undocumented,
unconditioned third one.

`POST /v1/billing/admin/override` requires:

- A valid Cognito access token carrying `nixus-api/billing`.
- The token's `cognito:groups` claim containing `nixus-billing-admin`. Without
  it the route answers `unauthorized`, identically to a missing scope.
- A mandatory `admin_expires_at` (epoch seconds) and `reason` in the body. An
  override is never open-ended: `ADMIN_OVERRIDE_MAX_DURATION_SECONDS` (90 days)
  bounds how far `admin_expires_at` may sit in the future, and the request is
  refused with `validation`/`out_of_range` beyond that.

**The override outranks a converging webhook.** While it is live, the Stripe
webhook handler keeps recording Stripe-derived state in its own attributes but
does not touch `tier` or `capabilities[]`; the override's values stand until it
expires or is revoked. There is therefore one answer to "is this account
entitled" at every instant, never two writers racing.

Worked example, every identifier read from a shell variable set from the
deployed stack or an operator-supplied value — never a literal pasted into this
document, following the discipline of `hosted-ai-rollout.md` §3.2:

```bash
set -euo pipefail
: "${BILLING_API_ENDPOINT:?set BILLING_API_ENDPOINT, e.g. read from the stack output ApiEndpoint}"
: "${ADMIN_ACCESS_TOKEN:?set ADMIN_ACCESS_TOKEN to a token carrying nixus-api/billing and the nixus-billing-admin group claim}"
: "${TARGET_SUB:?set TARGET_SUB to the Cognito sub being granted}"
: "${OVERRIDE_TIER:?set OVERRIDE_TIER to the tier code to grant, e.g. advance}"
: "${OVERRIDE_REASON:?set OVERRIDE_REASON to a short audit note}"

EXPIRES_AT="$(( $(date -u +%s) + 7 * 24 * 60 * 60 ))"

curl -sS -X POST "${BILLING_API_ENDPOINT}/admin/override" \
  -H "Authorization: Bearer ${ADMIN_ACCESS_TOKEN}" \
  -H "Content-Type: application/json" \
  -d "$(python3 -c '
import json, os
print(json.dumps({
    "sub": os.environ["TARGET_SUB"],
    "tier": os.environ["OVERRIDE_TIER"],
    "capabilities": ["car_module", "hosted_ai", "household_net_worth", "insights", "multi_device_sync"],
    "monthly_request_limit": 1000,
    "admin_expires_at": int(os.environ["EXPIRES_AT"]),
    "reason": os.environ["OVERRIDE_REASON"],
    "expected_version": None,
}))
')"
```

No account id, pool id, or `sub` is written literally anywhere in this
document or command — every value above is a shell variable the operator
supplies at run time, or is read back from the deployed stack's own outputs.

---

## 6. Alarm response

Seven CloudWatch alarms exist against log group `/aws/lambda/nixus-billing-api`
(14-day retention): `nixus-billing-api-5xx`, `nixus-billing-function-errors`,
`nixus-billing-function-throttles`, `nixus-billing-webhook-failures`,
`nixus-billing-catalog-metadata-malformed`,
`nixus-billing-duplicate-subscription`, and
`nixus-billing-entitlement-announce-failures`. A monthly budget of **$10** alerts
at 80% and 100%; the budget only notifies, it never stops traffic.

### API 5XX / Lambda Errors / Lambda Throttles

Standard triage: check the function log group for an unhandled exception
(5XX/Errors), or check whether `BillingFunctionReservedConcurrency` (10) is
exhausted by a burst against the two unauthenticated routes (Throttles). Unlike
`nixus-bedrock-api`, this function **does** carry a reservation, so a Throttles
alarm here means this stack's own bounded share is exhausted, not the
account-wide shared pool.

### `CatalogMetadataMalformed`

**Means:** a Stripe Product's `nixus_tier` or `nixus_capabilities` metadata is
absent, empty, or unparseable.

**What actually happened:** the subscription converged anyway, recorded as
paid, but **no capability was granted**. A paying customer is right now granted
nothing for their money. This is urgent — treat it like a billing outage for
that customer, not a background data-quality issue.

**What to check:** the Stripe Dashboard, the Product behind the affected
Price. Read `nixus_tier` and `nixus_capabilities` back exactly as stored.

**What to do:** fix the metadata in the **Dashboard** — this is never a code
or deploy fix. Once corrected, the next webhook convergence (or a manual
`stripe-sandbox-setup.ts --apply` reconciliation, for the launch catalog
specifically) re-derives the grant correctly. If the affected customer needs
their access restored immediately rather than waiting for the next event, use
the admin override (§5) as a time-boxed bridge while the Dashboard fix lands.

### `WebhookFailure`

**Means:** a Stripe webhook event failed to converge into an entitlement
change.

**What actually happened:** Stripe is retrying with backoff; the entitlement
for the affected account may be stale until a retry succeeds.

**What to check:** the function log group around the failure window for the
event id and the reason the transaction was rejected (a version conflict, a
DynamoDB error, a signing failure).

**What to do:** if Stripe's retries are expected to eventually succeed, let
them. If the underlying cause will not self-resolve (a code defect, a
persistent DynamoDB condition failure), fix the defect and let the next Stripe
retry converge — do not hand-write the entitlement.

### `DuplicateSubscription`

**Means:** one `sub` holds more than one **live** Stripe subscription
simultaneously.

**What actually happened:** this is a **defect**, not a state the entitlement
model is designed to carry. The authority never silently picks one of the two
subscriptions — it grants the **union** of their capabilities, so the customer
loses nothing while it is unresolved, but they are very likely being charged
twice.

**What to do:** reconcile by hand — see §7.

### `EntitlementAnnounceFailure`

**Means:** an entitlement change was committed, and the
`nixus.billing` / `entitlement.changed` announcement for it could not be put on
the account's default EventBridge bus.

**What actually happened:** nothing was lost and nothing is stale. The webhook
acknowledged Stripe and the entitlement record is correct — announcing is
best-effort on purpose, because failing the webhook would make Stripe retry an
event that already converged. What changed is that a consumer of the event did
not hear about this change and will only notice it on its next periodic
reconciliation, which is slower than the event path.

**Why it has its own alarm:** a dropped announcement is invisible in every
other signal this stack has — no API 5XX, no Lambda error, no `WebhookFailure`.

**What to check:** the function log group around the failure window for
`"anomaly":"entitlement_announce_failed"` and the `sub` on that line. Then
confirm the grant is intact: the execution role's `billing-events` policy must
hold `events:PutEvents` on
`arn:aws:events:us-east-1:<account>:event-bus/default` and nothing else. A
burst of these at once usually means the grant, not the bus.

**What to do:** nothing by hand to the entitlement record — it is already
correct. If the failures persist, fix the cause (most often a missing or
narrowed IAM grant after a template edit) and let the next entitlement change
announce normally; the consumer's own sweep covers the gap in the meantime.

---

## 7. Duplicate-subscription reconciliation (AD-18)

**Finding it:** the `DuplicateSubscription` alarm names no account by itself —
check the function log group around the alarm's timestamp for the `sub` the
emitting request was processing. Then, in the Stripe Dashboard, open that
customer and list their subscriptions; more than one in `active` or `trialing`
status confirms the defect.

> **AD-4 describes a field that nothing writes.** The spine lists
> `stripe_subscription_id` on the `BILLING_CUSTOMER` record, and AD-18's
> "Prevents" clause cites it as a mechanism — "a second subscription invisible
> to Nixus because `BILLING_CUSTOMER` holds one `stripe_subscription_id`". No
> code writes it. `BILLING_CUSTOMER` is written in exactly one place,
> `handlers/checkout.ts`, and carries `stripe_customer_id`, `checkout_lock`,
> `checkout_session_id`, `price_lookup_key` and `updated_at`; the webhook never writes the record at
> all, and `stripe_subscription_id` survives in runtime code only as a logging
> ban (`lib/logging.ts`, `?: never`). So the `ENTITLEMENT` item's `stripe_*`
> shadow is the ONLY recorded evidence that a subscription exists — which is why
> the AD-18 gate reads it, and why reconciliation below goes to the Dashboard
> rather than to a stored id.
>
> Do not reach for `price_lookup_key` as a substitute: it records the last
> checkout **attempt**, written before payment, so it goes stale after any
> portal-driven plan change.

**While it is unresolved:** the architecture never silently picks one
subscription over the other. The entitlement grants the **union** of both
subscriptions' capabilities. The customer is not under-served, but they may be
over-charged.

**Resolving it:** in the Stripe Dashboard, cancel the subscription the customer
did **not** intend to keep — normally the older or lower-tier one, confirmed
with the customer if there is any ambiguity. Canceling it fires a
`customer.subscription.deleted` webhook, which converges the entitlement down
to the remaining subscription's capabilities. Do not edit the `ENTITLEMENT`
record directly to "fix" this; let the webhook convergence do it, or use the
admin override (§5) only as a temporary bridge if the customer needs an
immediate correction pending the Dashboard cancellation.

---

## 8. The entitlement backfill (AD-17)

`apps/api-billing/scripts/backfill-entitlements.ts` migrates every existing
`HostedAiTable` `USER#<sub>/CONFIG` item with `premium = true` into an
`ENTITLEMENT` record in the billing table.

- **Dry-run by default.** The script reads and reports; it writes nothing
  unless invoked with its explicit apply flag, mirroring the
  `stripe-sandbox-setup.ts` dry-run/`--apply` convention.
- **Idempotent and re-runnable.** Running it twice against the same source data
  produces the same result; it does not double-grant or duplicate work.
- **Hand-granted premium users map to Advance**, not Classic. Per the
  architecture's own investigation, what those users were granted was hosted
  AI — and `advance` is the only tier that includes the `hosted_ai`
  capability — so the backfill writes `tier: "advance"` with the Advance
  capability set and `source: "admin"`.
- **A record whose `source` is already `stripe` is never overwritten.** The
  backfill is create-only — its write is conditional on the record not already
  existing — so an account that has since subscribed through Stripe keeps its
  Stripe-derived state untouched, and a re-run is a true no-op rather than a
  version bump.

### What the first production run actually found, 2026-11-19

Recorded because the numbers do not match and the mismatch is the point:

| Counter | Value |
| --- | --- |
| scanned | 27 |
| matched premium filter | **11** |
| eligible | **8** |
| migrated | 8 |
| skipped (unusable key) | **3** |

All 8 genuinely-entitled users migrated, so AD-17's gate holds. The 3 skipped
records carry partition keys the billing table cannot compose, and in every
case the key was **already unreadable by the hosted-AI service itself**, which
composes `USER#<sub>` from the verified token:

- `USER#047834f8-...-074f515d0388··` — two **trailing spaces**, left by a manual
  `put-item`. `getUserConfig` has always missed it, so that user has **never**
  had hosted AI despite someone intending to grant it. This is a pre-existing
  data defect, not a billing regression. **Granting them access is a product
  decision, so the backfill does not make it** — write a correctly-keyed
  `CONFIG` item (or an admin override, §5) if they should have it.
- `USER#google_114853562067966268394` and `USER#google_101186694495260286749` —
  keyed by the **provider username** rather than the Cognito `sub`. Their real
  subs are `34f844d8-...` and `f4a80428-...`, **both already migrated**, so
  these are stale duplicate rows. Safe to delete; nothing reads them.

The first run printed `failed 0` while skipping all three, which read as a
clean migration. The script now counts and prints every unusable key, and
`backfill-script.test.ts` pins these three exact shapes so the silence cannot
return. **If `matched` exceeds `eligible`, reconcile the difference by hand
before trusting the migration.**

**This must run BEFORE `premium` is retired** in `nixus-bedrock-api`'s
`quota.ts`. The fixed deploy order is: `nixus-billing` deployed with no
traffic → backfill run → `nixus-bedrock-api` cut over to read the billing
authority → desktop release → `premium` attribute and its `ConditionCheck`
retired. Skipping the backfill before the read cutover would mean no bedrock
request that depended on it had an equivalent `ENTITLEMENT` record to fall back
on.

**That order is now complete, 2026-11-19 (Epic H).** The backfill above had
already run; `apps/api-bedrock/src/lib/{table,quota,entitlement}.ts` no longer
read, write, or condition-check `premium` at all, and the reservation
transaction's first `ConditionCheck` is against the billing table's
`ENTITLEMENT.version` instead. The three skipped shapes above still need the
per-account decisions described there; nothing about Epic H resolves them
automatically, and `--delete-source --apply` on a re-run of the backfill (new
flag, same script) deletes a migrated account's now-dead source `CONFIG` item
without touching any of the three.

### Retiring `premium` was NOT an attribute deletion — measured 2026-11-19, shipped the same day

Do not treat the last step of that order as "remove the attribute". It was
tested against the deployed stack with a throwaway account and the result is
unambiguous:

| State of the account | `GET /v1/ai/status` |
| --- | --- |
| legacy `premium = true`, **no** `ENTITLEMENT` | `premium: true`, limit **200** (the legacy value) |
| both present, authority limit set to 777 | `premium: true`, limit **777** — the authority wins |
| `ENTITLEMENT` granting `hosted_ai` with limit 777, legacy `CONFIG` **deleted** | **`premium: false`, limit 0** |

The third row was the blocker before Epic H shipped. The grant was present and
valid, but `hostedAiServiceability` reported it unservable because `quota.ts`
reserved against the legacy `CONFIG` item — both its `ConditionCheck` on
`premium = true` and the `monthly_request_limit` the reservation was gated on
came from there. Status deliberately refused to advertise what invoke would
reject, so it answered `premium: false`.

**Consequence then:** deleting `premium`, or deleting the `CONFIG` item, would
have removed hosted AI from an entitled user, unless the reservation moved off
`CONFIG` in the SAME change that removed the attribute — which is exactly what
Epic H did: the quota transaction now takes its limit and its optimistic-lock
check from the authority's `ENTITLEMENT` record and drops the `premium`
condition together. The table above is kept verbatim as the measurement that
proved the blocker real; it describes a state this codebase can no longer
reach, not a live risk.

---

## 9. Signing-key rotation (AD-9)

The entitlement statement is signed by a KMS asymmetric key
(`ECC_NIST_P256`, `SIGN_VERIFY`). The desktop verifies offline against a
**trusted-key set** embedded in the binary, each entry carrying its `key_id`
and a `not_after` instant.

**Rotation is three ordered releases, and the order cannot be compressed:**

1. **Add the new key to the desktop's trusted set.** The binary now recognises
   the new `key_id`, but the server is still signing with the old one.
2. **Switch the server to sign with the new key.** Only safe once every
   supported client has received release 1 — a statement signed by a key an
   installed binary does not know **grants nothing**, so signing with it
   before clients know about it would lock those clients out of their own
   entitlement.
3. **Stop trusting the old key.** Remove the old `key_id` from the desktop's
   trusted set, or let its `not_after` lapse naturally.

**The `not_after` on each trusted entry, together with the server-side
`MinimumClientVersion` floor, is the revocation path for a leaked signing
key.** `not_after` bounds how long an already-installed binary keeps trusting
a given key regardless of server behaviour; `MinimumClientVersion` refuses to
serve a statement at all to a client build old enough to lack the
rotation — forcing an upgrade rather than leaving a compromised key valid
forever in binaries nothing can push an update to.

**Reading the public key**, once, to embed in a new desktop release:

```bash
set -euo pipefail
: "${STATEMENT_SIGNING_KEY_ID:?set STATEMENT_SIGNING_KEY_ID, e.g. read from the stack output StatementSigningKeyId}"

aws kms get-public-key \
  --key-id "${STATEMENT_SIGNING_KEY_ID}" \
  --region us-east-1 \
  --query 'PublicKey' --output text | base64 -d | xxd | head
# Expect a 91-byte SPKI DER structure for a P-256 EC public key.
```

**The billing Lambda's own grant is sign-only.** It holds `kms:Sign` and
nothing else against this key — not `kms:Verify` (verification is offline, on
the device, against the embedded public key) and not `kms:GetPublicKey` (the
public half is exported once, by an operator, and embedded in the binary; a
runtime read from the Lambda would be a second source of truth for the trusted
key).

---

## 10. Secrets

Two SSM Parameter Store SecureString paths, both read by the Lambda at **cold
start only** — neither ever becomes an environment variable, a template value,
or a log line:

- `/nixus-billing/stripe-secret-key`
- `/nixus-billing/stripe-webhook-secret`

**Startup mode assertion.** The Lambda refuses to start if the loaded secret
key's own mode prefix (`sk_test_`/`sk_live_`) disagrees with the stack's
`StripeMode` parameter. A test-mode key cannot run against a stack configured
for live, and vice versa.

**No CI step may print or compare key material.** CI asserts the
*configuration* — that `StripeMode` is set correctly, that the parameter names
are wired — never the secret value itself.

**Rotating the Stripe secret key:**

1. Create a new secret key (or roll it) in the Stripe Dashboard.
2. Write it to SSM:

   ```bash
   set -euo pipefail
   : "${NEW_STRIPE_SECRET_KEY:?set NEW_STRIPE_SECRET_KEY, never echoed}"

   aws ssm put-parameter \
     --name /nixus-billing/stripe-secret-key \
     --type SecureString \
     --value "${NEW_STRIPE_SECRET_KEY}" \
     --region us-east-1 \
     --overwrite
   ```

3. The new value is read on the **next cold start**. Force one by publishing a
   no-op Lambda update, or wait for natural recycling if the rotation is not
   time-critical.
4. Revoke the old key in the Stripe Dashboard only after confirming the new one
   is live (a successful `GET /plans` or `POST /checkout` call).

**Rotating the webhook signing secret** follows the same SSM write against
`/nixus-billing/stripe-webhook-secret`, but the new secret must be obtained
from Stripe's webhook endpoint settings (or from `stripe-sandbox-setup.ts`
creating a fresh endpoint) **first** — Stripe shows a signing secret only once,
at creation, and never discloses it again.

---

## 11. Going to live mode

**Live mode is NOT enabled.** This stack is deployed and verified end to end
against Stripe test mode only. The ordered checklist before it can be:

1. AD-16's legal and disclosure gate must already be true: Terms name Stripe
   as seller of record; the Privacy Policy names Stripe as payment processor
   and states Nixus stores no card data; `README.md` and `apps/web` no longer
   say Nixus has no billing system; pricing copy states tax-included CAD
   pricing.
2. Managed Payments enabled on the live Stripe account, with the business
   location configured.
3. The Customer Portal configured per §1, **and** the switch-plan tax
   recalculation verified in the sandbox — not assumed from the test-mode
   portal session working.
4. The entitlement backfill (§8) run against production data.
5. `nixus-bedrock-api`'s read cutover to the billing authority deployed (AD-17
   deploy order).
6. Live Products and Prices created in Stripe, mirroring the sandbox catalog
   (`classic_monthly_cad`, `advance_monthly_cad`, and `advance_trial` with its
   `nixus_trial_days` price metadata) with the same metadata contract.
7. A live-mode webhook endpoint created in Stripe, and its signing secret
   stored to `/nixus-billing/stripe-webhook-secret` (§10) — this **replaces**
   the test-mode secret; the two modes do not coexist on one stack.
8. `StripeMode` stack parameter flipped from `test` to `live`, redeployed.

**A `livemode` mismatch is refused per event, unconditionally.** Every incoming
webhook event carries Stripe's own `livemode` boolean; the handler rejects any
event whose `livemode` disagrees with the stack's configured `StripeMode`. A
test-mode event can never mutate a live entitlement, and a live event can never
mutate a test entitlement — this holds regardless of what secret is loaded or
what mistake produced the mismatched event.

---

## 12. If something goes wrong

- **The admin override was issued in error.** Issue a corrective override with
  `expected_version` set to the version just written, naming the correct tier
  and capabilities (or an empty capability list to revoke outright), and a
  `reason` documenting the correction. There is no delete path for an
  entitlement record — AD-11 deletes nothing on a billing event — so a
  correction is always a new, versioned write.

- **A webhook converged the wrong state.** Do not hand-edit the `ENTITLEMENT`
  record. Confirm what Stripe's own subscription object currently says, and
  either let the next legitimate event correct it, or bridge with a time-boxed
  admin override (§5) while investigating.

- **A deploy needs to be rolled back.** Revert the offending commit and let
  the pipeline redeploy, or deploy the previous template revision. **The
  billing table and the KMS signing key are both `DeletionPolicy: Retain` /
  `UpdateReplacePolicy: Retain`, with PITR on the table.** A rollback, or even
  a full stack deletion, cannot remove either: CloudFormation will not delete
  a `Retain`-protected resource, and the execution role is not granted
  `dynamodb:DeleteTable`. Entitlement history and the signing key therefore
  survive any pipeline action.

- **What is NOT reversible:** a Stripe charge already captured (refund through
  Stripe, not through Nixus — Nixus stores no payment data to reverse); a
  webhook event already converged and superseded by a later one (the watermark
  only moves forward; there is no "replay an older state" operation); a KMS
  key once scheduled for deletion outside this stack's control (the stack
  itself never does this — `Retain` plus no `kms:ScheduleKeyDeletion` grant
  means only an out-of-band account action could, and this runbook does not
  describe one).

---

## 13. Known pitfalls

**The effective `status` is not evidence that a subscription exists.** This one
reached a real customer, so it leads the list. When a live admin override
out-ranks a converged Stripe state (AD-2), the record's effective `status` is
pinned to `none` for as long as the override lasts — while `stripe_status` can
read `active`. Four separate consumers had treated the effective status as the
answer to "does this account have a Stripe subscription", which under an
override it can never be. The account could be charged repeatedly with nothing
to show for it, see no renewal date, reach no cancel path, and sit on a
post-payment page that said "still updating" forever.

The wire now carries `stripe_state` for exactly this. Four questions, four
fields — collapsing any two of them is what caused the defect:

| Question | Field that answers it |
| --- | --- |
| What may this account **do**? | `capabilities[]`, only ever this (AD-1) |
| What is the **effective** plan? | top-level `tier`/`status`/`current_period_end`, under AD-2 precedence |
| Does a **commercial relationship** exist? | `stripe_state !== null` |
| Is money **flowing now**? | a granting `stripe_state.status` |

`stripe_state` is `null` when no Stripe state has ever converged, which is
deliberately distinct from "Stripe says free". It carries four members only
(`tier`, `status`, `current_period_end`, `interval`) — adding `capabilities`
would create a second grant alongside `capabilities[]`, so a contract test pins
the key set. `interval` (`month` / `year`) is what lets the account page mark
the exact catalog Price being paid as the current plan; it is `null` on a state
recorded before the field existed and fills in on the account's next webhook
(re-send a `customer.subscription.updated` event from the Stripe Dashboard to
fill it in sooner).

> **Residual risk, accepted rather than closed.** An admin-overridden record
> whose webhook has never converged has `stripe_state === null`, falls back to
> the effective status, and could still open a second checkout. The
> `checkout_lock`, and the expiry of the previously recorded Checkout Session
> before a new one opens, are the only guards. Closing it properly needs a Stripe read
> inside the gate, which AD-4's canonical read path forbids.


**Three fields moved in API version `2026-10-28.endive`.** Each one reads as a
working call that silently returns nothing useful, so they are worth knowing
before debugging:

| Reading | Actual location |
| --- | --- |
| `subscription.current_period_end` | `subscription.items.data[].current_period_end` |
| `promotionCodes.create({ coupon })` | `promotionCodes.create({ promotion: { type: "coupon", coupon } })` — the flat form is rejected outright |
| `promotionCode.coupon` on a RESPONSE | `promotionCode.promotion.coupon` — the flat read yields `undefined`, not an error |

The first cost a production 503 before it was found (see the expand-depth note
below, which it interacts with). The second fails loudly. The third fails
silently, which is the dangerous one — `lib/*.ts` never reads it, and a check
confirmed no production code does, but a diagnostic script written from memory
will.


**A tested runbook outside its workflow's trigger paths runs no CI.** This file
is asserted by `apps/api-billing/src/billing-runbook.test.ts` — its prose, its
parameterised commands, its metric names, and the catalog TTL are all checked
against the live template and lib constants. `billing-ci.yml` originally did not
list it in `paths`, so a runbook-only commit triggered **nothing** and could
have landed red unnoticed. It is listed now, and
`deploy-pipeline.test.ts::triggers on the runbook it asserts the contents of`
pins the coupling.

> **The same gap is still open in two sibling workflows**, found while fixing
> this one and left alone deliberately rather than churn two production stacks
> for a latent risk:
> - `api-bedrock-ci.yml` does not watch `docs/runbooks/hosted-ai-rollout.md`,
>   which `apps/api-bedrock/src/{rollout-runbook,model-identity}.test.ts` assert.
> - `account-ci.yml` does not watch `docs/runbooks/account-rollout.md`, which
>   `apps/api-account/src/{rollout-runbook,oidc-bootstrap}.test.ts` assert.
>
> Each is a one-line addition to that workflow's `pull_request` and `push`
> `paths`. Take them with the next change that already deploys those stacks —
> merging them alone would redeploy a production stack for a path filter.


**Stripe's `expand` depth limit, and the LIST-endpoint trap.** Stripe rejects
an `expand` path deeper than **four** levels. A LIST endpoint additionally
prefixes every expand path with `data.`, consuming one of those four levels —
so a path that is legal on a `retrieve` call becomes one level too deep on the
equivalent `list` call. **Symptom an operator would observe:** a catalog read
or a subscription lookup that worked in a quick manual test against
`retrieve` fails in production with a Stripe API error about expansion depth,
specifically on the code path that calls `.list(...)` with the same expand
array. This already cost a production `503` once; `getCatalog`'s
`expand: ["data.product"]` is the one level deep this service actually needs
and must not be extended without re-counting from `data.`.

**Missing CORS on `GET /plans`.** The marketing site (`apps/web`) is a
different origin than `api.nixusapp.com`. Without
`Access-Control-Allow-Origin` on the `/plans` response, a browser fetch from
the marketing site's pricing page fails silently in the browser console, and
the page **falls back to its baked-in prices forever** — there is no visible
error state in the product, only stale numbers that never update again until
someone notices and fixes the header. **Symptom an operator would observe:** a
price change made per §2, confirmed live via `curl`, that never appears on the
public pricing page no matter how long is waited.

---

## 14. Closing table

| Name | Kind | Where it lives | Status |
|---|---|---|---|
| `/nixus-billing/stripe-secret-key` | SSM SecureString | AWS Systems Manager Parameter Store, `us-east-1` | **set**, test mode |
| `/nixus-billing/stripe-webhook-secret` | SSM SecureString | AWS Systems Manager Parameter Store, `us-east-1` | **set**, test mode |
| `CognitoUserPoolArn` / `CognitoUserPoolId` | stack parameter | `template.yaml`, existing pool `us-east-1_7gfGQ0emg` | set |
| `ApiDomainName` | stack parameter | `template.yaml`, default `api.nixusapp.com` | set |
| `AlertEmail` | stack parameter | `template.yaml` | set, confirmed subscriber |
| `StripeMode` | stack parameter | `template.yaml`, `test` \| `live` | **test** |
| `CatalogCacheTtlSeconds` | stack parameter | `template.yaml`, default 300 | **300** (echoed as `CatalogCacheTtlSecondsEcho`) |
| `CatalogLookupKeys` | stack parameter | `template.yaml`, default `classic_monthly_cad,advance_monthly_cad,classic_yearly_cad,advance_yearly_cad,advance_trial` | set (echoed as `CatalogLookupKeysEcho`) |
| `AccountAppOrigin` | stack parameter | `template.yaml`, default `https://account.nixusapp.com` | set (echoed as `AccountAppOriginEcho`) |
| `MinimumClientVersion` | stack parameter | `template.yaml`, default `0.0.0` | set, refuses nothing yet |
| `BillingFunctionReservedConcurrency` | stack parameter | `template.yaml`, default 10 | set |
| `BillingTableName` | stack output | `nixus-billing-billing` | deployed |
| `BillingTableCustomerIndexName` | stack output | `stripe-customer-index` | deployed |
| `StatementSigningKeyId` | stack output | `59db75bf-801f-4ac9-bc30-33e354582db8` | deployed, `Retain` |
| `ApiEndpoint` | stack output | `https://api.nixusapp.com/v1/billing` | deployed |
| `FunctionName` | stack output | `nixus-billing-api` | deployed |
| `nixus-api/billing` | Cognito scope | user pool `us-east-1_7gfGQ0emg`, resource server `nixus-api` | set |
| `nixus-billing-admin` | Cognito group claim | user pool `us-east-1_7gfGQ0emg` | required for `/admin/override` |
| `WebhookFailure`, `CatalogMetadataMalformed`, `DuplicateSubscription`, `EntitlementAnnounceFailure` | custom CloudWatch metrics | namespace `Nixus/Billing` | emitting |
| `nixus.billing` / `entitlement.changed` | EventBridge event on the **default** bus | emitted by the webhook after a committed entitlement change; `detail = { sub, capabilities, version }` | emitting |
| `/aws/lambda/nixus-billing-api` | log group | CloudFormation-managed, 14-day retention | deployed |
| `nixus-billing-monthly` budget | AWS Budget | $10/month, 80%/100% alerts | configured |
</content>

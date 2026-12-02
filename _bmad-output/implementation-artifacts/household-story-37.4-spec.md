# Story 37.4 — Billing announces entitlement changes (spec)

**Cites:** HD-9 (lapse is a server-side state machine; billing emits
`nixus.billing / entitlement.changed { sub, capabilities, version }` to the default
EventBridge bus, best-effort and additive, and never learns a household concept),
billing AD-5 (webhook order of operations), AD-14 (allow-list logging), AD-15
(dedicated alarm per custom metric).

## Plan

1. `src/lib/events.ts` — one function, `announceEntitlementChanged`, posting a single
   `PutEvents` entry (`Source: nixus.billing`, `DetailType: entitlement.changed`,
   `Detail: {sub, capabilities, version}`, `EventBusName: default`). It returns
   `boolean` and never throws: a transport error, a non-200, or a non-zero
   `FailedEntryCount` logs `entitlement_announce_failed` through the one serializer
   and emits the new `EntitlementAnnounceFailure` metric.
2. `src/lib/metrics.ts` — add `EntitlementAnnounceFailure` to `BILLING_METRIC_NAMES`
   (which is what the template test and the runbook test both read).
3. `src/lib/logging.ts` — add `entitlement_announce_failed` to the closed anomaly set.
4. `src/handlers/webhook.ts` — call it in `converge`, AFTER
   `writeEntitlementStateAdvance` returned `written`, with the version and the
   effective capabilities that were just committed. Not awaited for its result:
   awaited for ordering, with the return value ignored, because nothing about the
   acknowledgement may depend on it.
5. `template.yaml` — one new IAM statement (`events:PutEvents` on
   `event-bus/default`, nothing else) and one new alarm on the new metric, built
   exactly like the three existing custom-metric alarms.
6. Tests: `src/lib/events.test.ts` (the wire shape, the signed request, every
   failure mode), `src/handlers/webhook.test.ts` (emitted after the commit, with the
   committed version; an emit failure still acknowledges and still writes the
   entitlement, i.e. Stripe never retries), `src/iam-isolation.test.ts` (the only new
   action is `events:PutEvents`, bounded to the default bus; no billing file carries
   a household concept), `src/template-scaffold.test.ts` (seven alarms),
   `src/billing-runbook.test.ts` (the fourth metric is documented).

## Auto-decisions

- **Transport is a self-contained SigV4 `fetch` call, not `@aws-sdk/client-eventbridge`.**
  Adding that client needs `pnpm-lock.yaml`, which (a) the `[skip ci]` rule forbids in
  this billing-deploying commit and (b) is at this moment dirty with a concurrent
  builder's `apps/api-household` dependency work, so a lock write would stage
  someone else's change. The transport is one function behind a test seam: swapping
  it for the SDK client later is a local edit with no caller change. Recorded in the
  ledger as OPEN.
- **The bus name is a code constant, not a stack parameter.** "The default bus" is
  fixed by AWS and by HD-9; the template test asserts the IAM resource and the code
  constant agree, which is the same shape as `METRIC_NAMESPACE`.
- **No new environment variable.** The region comes from Lambda's own `AWS_REGION`,
  so the template's thirteen configured values are unchanged.
- **Emit only on `written`.** A `duplicate_event` outcome committed nothing, and a
  `converged_by_newer_event` acknowledgement lost its race to an event that announced
  itself — announcing either would be a lie about what this transaction did.
- **Billing stays household-unaware.** The event carries `capabilities`, the opaque
  list billing already owns. `household_net_worth` appears only as a capability
  token in the shared union, never as a concept this service reasons about; the new
  isolation test pins that.

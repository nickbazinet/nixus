# Story 36.3 — Household service stack and "who am I in a household"

Cited: HD-3 (brokered access, bucket is `nixus-sync`'s), HD-5 (one table, one writer, key
layout), HD-12 (contract + allow-list logs), HD-13 (gates), FR-5..FR-10, NFR-5.
Ledger contract honoured: role prefix `nixus-household-Household*` [36.1], the `nixus-sync`
bucket-ARN export [36.1], `household-ci.yml` grows a deploy job and drops the bootstrap from
`push` [36.1], shapes/policy numbers read from `packages/shared/src/types/household.ts` [36.2].

## Plan

1. `apps/api-household` on api-billing/api-account conventions: single `functions/api.ts`
   dispatcher, `lib/table.ts` as the sole key composer, allow-list `lib/logging.ts`,
   `lib/errors.ts`, co-located Vitest, `BuildMethod: makefile`, `sam:validate`/`sam:build`
   scripts only (no `deploy` script, no static keys).
2. `template.yaml`: Regional REST API mapped at `v1/household` on the shared domain, Cognito
   authorizer requiring `nixus-api/household` on EVERY route (no unauthenticated route exists),
   stage + method throttles, 14-day log retention, retained PITR table with TTL, 5xx/error/
   throttle alarms on one SNS topic, $10 monthly budget.
3. `GET /v1/household/me` → `{ membership: null, pending_invites: [] }`, HTTP 200 for a user in
   no household; a member gets `META` + `MEMBER#` rows as `HouseholdMembership`.
4. `infra/sync/template.yaml`: add the bucket-ARN **export** (export-only; no other change).
5. `household-ci.yml`: verify job (lint/typecheck/test/cfn-lint/sam validate/sam build) plus an
   OIDC deploy job with the pre- and post-deploy assertions the bootstrap's read-only grants
   exist for; bootstrap template moved out of the `push` trigger.
6. Runbook §2, §3, §6, §7.

## Auto-decisions (no human was available; closest to the spine)

- **Node 22 ARM64**, per the story AC and the spine's Stack table, even though api-billing and
  api-account run `nodejs24.x`. The esbuild `--target` matches the runtime.
- **The error union is NOT extended.** [36.2] allows an additive extension; it is not needed.
  Refusals the closed union can name carry the `{error:{code,message,request_id}}` envelope;
  everything else (unauthenticated, malformed, unknown route, oversize, server fault) carries NO
  envelope — `{message, request_id}` — which is exactly what `HOUSEHOLD_GATEWAY_RESPONSES`
  states with `code: null`. `fail()` takes `HouseholdServiceErrorCode`, so a client-only code
  cannot reach the wire (compile error).
- **Only `GET /me` is declared**, in the template and in the dispatcher's route table. No 501
  stubs: a declared route that refuses everything is a published surface with no behaviour, and
  36.4/36.5 add theirs with their own gateway/throttle entries.
- **`pending_invites` is always `[]` in this story.** Resolving them needs
  `cognito-idp:AdminGetUser` + the invite HMAC key, which are 36.4's acceptance criteria; the
  Lambda therefore holds neither grant yet (no over-granting ahead of use).
- **`USER#<sub>/MEMBERSHIP` is authoritative.** Absent ⇒ `membership: null`. Present but the
  caller's own `MEMBER#` row is `removed` ⇒ `not_member` (403), which is HD-10's local-copy
  trigger. Present but `META`/own `MEMBER#` missing ⇒ server defect, `unavailable`, never a
  membership claim.
- **The `Fn::ImportValue` of the sync bucket ARN lands in 36.5**, with `HouseholdMemberRole`.
  This story adds the export plus the offline test and the pre-deploy assertion that it exists;
  importing a value no resource consumes would be an unused-parameter cfn-lint failure.
- **Reserved concurrency 10**, as billing: concurrency is an account-wide pool shared with
  hosted AI, the profile API and billing.
- Table name `nixus-household-household`, TTL attribute `expires_at` (invites, 36.4), one
  `pk`/`sk` schema, no GSI yet.

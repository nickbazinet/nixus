# Story 36.5 — Brokered household storage credentials and isolation gate

HD-3 (brokered access, direct data path), HD-4 (server-side gate), HD-8
(single-writer projections/inboxes), HD-9 (grace is read-only), HD-10
(`not_member` ⇒ local copy), HD-13 (live isolation matrix as a release gate).
FR-2, FR-42, NFR-1, NFR-5.

## Plan (as built)

1. `lib/sts.ts` — a PURE `householdSessionPolicy({bucketArn, householdId, access})`
   builder (Get on `hh/<hid>/*`; `ListBucket` on the bucket with `s3:prefix`
   `StringLike [hh/<hid>/, hh/<hid>/*]`; Put/Delete added only for `read_write`),
   plus `assumeHouseholdMemberRole` — 900 s, session tags `household_id` and
   `member_sub`, `RoleSessionName = household-<hid>`.
2. `handlers/credentials.ts` — `POST /v1/household/credentials`, answering the
   contract's `CredentialsResponse`. Route added to the dispatcher's `ROUTE_KEYS`
   and the template's `Events` together.
3. `template.yaml` — `HouseholdMemberRole` (trust: the broker Lambda's role ONLY,
   `sts:AssumeRole` + `sts:TagSession`; permission policy conditioned on
   `${aws:PrincipalTag/household_id}`, with `members/<x>/` and `inbox/<x>/`
   additionally on `${aws:PrincipalTag/member_sub}`), the broker's one `sts:`
   grant, `HOUSEHOLD_OBJECT_BUCKET_ARN` + `HOUSEHOLD_MEMBER_ROLE_ARN`, the
   `/credentials` event, and a `HouseholdMemberRoleArn` output.
4. `infra/household/live-isolation-test.py` + a release-blocking CI step at the
   end of `household-ci.yml`'s deploy job; runbook §4.

## Auto-decisions (no human was asked)

- **Membership is decided BEFORE the entitlement.** A removed member whose plan
  also lapsed must hear `not_member`, not `premium_required`: `not_member` is
  what HD-10 turns into a local copy, so the order is a data-preservation rule.
- **A `grace` member is NOT entitlement-checked.** Grace exists *because* the
  capability was lost (HD-9), so HD-4's gate would refuse the very caller FR-41
  protects. An `active` member without the capability is still refused
  `premium_required` (HD-4, fail-closed) until the lifecycle flips them to grace.
- **An `archived` household answers `not_member`**, not `household_read_only`:
  the contract makes `archived` terminal ("no further credentials are ever
  issued"), and the caller's device must make its local copy rather than keep
  syncing a dead prefix.
- **The member role's write grant ENUMERATES the shared prefixes**
  (`head/`, `roster`, `blob/`, `log/`, `snap/`, `acks/`) instead of granting
  `hh/<hid>/*`. IAM has no condition key for an object key, so
  "everything except `members/<other>/`" cannot be written as a Deny. Accepted
  trade: a new shared prefix in the engine needs a line here — a loud denied
  write, versus the alternative's silent cross-member write. `owner` is
  deliberately absent (broker-only, create-only).
- **The broker's `sts:` grant names the role by DERIVED NAME PATTERN**
  (`${AWS::StackName}-HouseholdMemberRole-*`) while the Lambda's env var is the
  exact `!GetAtt`. `GetAtt` in both directions is a CloudFormation dependency
  cycle, and `RoleName` would need `CAPABILITY_NAMED_IAM` (forbidden). The
  bootstrap's `nixus-household-Household*` prefix is what keeps that pattern
  unoccupiable by anything else.
- **`hh/` still has exactly one speller.** `householdPrefix()` went into
  `lib/objects.ts` (the existing `hh/` boundary in `iam-isolation.test.ts`), and
  `lib/sts.ts` calls it, so the IAM grant, the session policy and the wire
  `prefix` cannot drift. The allow-map gained `s3:`/`AssumeRole → lib/sts.ts` and
  the two secret members → `handlers/credentials.ts`, deliberately.
- **`region` comes from `AWS_REGION`** (set by the Lambda runtime), not a
  template parameter: one bucket, one Region, no second place to be wrong.
- **`/credentials` is NOT added to the post-deploy smoke step.** 36.4's
  `deploy-pipeline.test.ts` asserts the smoke test never names it; the live
  matrix exercises the route for real, with a token.

## Not done here (OPEN)

- The live matrix SKIPS until the owner wires five `production` secrets
  (OWNER ACTION). Until then HD-13's gate is unmet and no desktop build may ship.
- `MaxSessionDuration: 3600` is AWS's floor; sessions are 900 s by request.

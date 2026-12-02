# Story 37.1 — Leave or remove a member (service)

Spine: HD-5 (one table, one writer, one transaction per membership change), HD-9
(removal = transaction then delete `members/<sub>/*` + `inbox/<sub>/*`; log and
snapshots never deleted; last member → `archived`), HD-10 (`not_member` is the
local-copy trigger), HD-3/HD-12 (IAM bounds, closed error union, log allow-list).
FR-38, FR-39, FR-40, FR-42.

## Plan

1. `lib/removal.ts` — ONE reusable `removeMember({context, snapshot, targetSub,
   reason, instant})` taking a `reason` from the contract's
   `MEMBER_REMOVAL_REASONS`, so 37.5's sweep passes `lapsed` with no new path.
   Order: transaction FIRST, object cleanup SECOND (deleting first and then
   cancelling would destroy a current member's projection).
2. Transaction (4 items, one `TransactWriteItems`): member row → `removed` with
   `removed_at` / `removal_reason` / `grace_ends_at = null` (condition pins the
   status this request READ + `household_id`); `USER#<sub>/MEMBERSHIP` deleted
   unconditionally; `metaGuardAndBump` with a new `archive` flag → `status =
   archived` when the last live member goes (still conditioned on `active`);
   `EVENT#` with action `member_removed` + `subject_sub` + `reason`.
3. `lib/objects.ts` — `householdMemberObjectPrefixes()` (the only two prefixes
   this service may delete) and `deleteMemberObjects()`: paginated
   `ListObjectsV2` + batched `DeleteObjects`, never throws, reports `complete`.
4. `handlers/members.ts` — `POST /leave` (member-only, `grace` ALLOWED, no
   entitlement read) and `DELETE /members/{member_sub}` (writable membership, so
   `grace` is refused `household_read_only`; self-removal refused).
5. Routes in BOTH `ROUTE_KEYS` and the template; IAM `s3:DeleteObject` on
   `/hh/*/members/*` + `/hh/*/inbox/*` and `s3:ListBucket` conditioned on the
   same two prefix patterns.
6. Matrix: `removed_member_denied_after_900s` + test user E; runbook §4/§6.

## Auto-decisions (no human to ask)

- **`/me` vs the 36.3 decision — reconciled, not changed.** The AC wants `/me` to
  report no membership for a removed member; 36.3 answers `not_member` 403 when
  the pointer exists AND the own row is `removed`. Both hold: the ONE transaction
  deletes the pointer, so after this path `/me` finds no pointer and answers
  `{membership: null}` (tested end to end). 36.3's 403 remains the answer to a
  *partially applied* removal, which this transaction cannot produce. Unchanged.
- **Self-removal via DELETE** → UNSTATED `malformed_request` 400, before any
  storage read. The closed union has no "use the other route" member;
  `household_unsupported_operation` is client-only and `not_member` would be
  false about a caller who is one.
- **Target not in the household** → `not_member` 403 (the only code stating a
  membership absence; it is true of the person named). Target ALREADY `removed`
  → idempotent 200: no second transaction, cleanup still runs.
- **`grace` may leave but may not remove.** HD-9's grace week protects the paying
  partner; letting a lapsed member evict them would invert that.
- **Failed object cleanup does not fail the request.** The membership change has
  committed; answering 503 would tell someone who HAS left that they have not and
  would stall HD-10's local copy. New closed anomaly
  `member_objects_not_deleted` (runbook §6) is the loud signal; a re-run or
  37.5's sweep finishes it. Residual: leftover objects until then.
- **IAM width accepted.** The removed member's sub is unknowable at deploy time,
  so the delete grant covers `hh/*/members/*` + `hh/*/inbox/*` rather than one
  sub. `lib/objects.ts` is the sole composer and composes only from the sub just
  tombstoned; the alternative is no cleanup at all. Log/snap/blob/head/roster/
  acks/owner are unreachable from the grant (template test asserts it).
- **Matrix removes nobody.** FR-42 is split: the broker refuses a PRE-EXISTING
  removed member (user E, non-vacuity proven via the remaining member's roster
  tombstone), and the ≤900 s bound is proven against a live session's
  `expires_at` plus an opt-in expiry hold. It stays in the one matrix step
  because `deploy-pipeline.test.ts` pins that step as the job's last.

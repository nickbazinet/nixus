# Story 37.5 — Grace and removal lifecycle (service)

Spine: **HD-9** (lapse is a server-side state machine with a 7-day grace), HD-5
(one table, one writer, one transaction), HD-4 (canonical entitlement read),
HD-3 (900 s credentials, read-only for `grace`), HD-12 (log allow-list), FR-41,
FR-42, FR-40. Ledger: 36.3-36.5, 37.1, 37.4.

## Plan

1. `functions/lifecycle.ts` — the SECOND Lambda. Two triggers, both on the
   default bus: `nixus.billing`/`entitlement.changed` (37.4) and a daily
   `cron(15 3 * * ? *)` sweep. No route, no authorizer, no caller.
2. `lib/lifecycle.ts` — the state machine. `evaluateMember` is shared by the
   event path and the sweep; `sweepLifecycle` discovers candidates and never
   stops on one failure.
3. `lib/membership.ts` — `graceTransitionUpdate` (both directions), `graceEndsAt`
   (contract's `HOUSEHOLD_GRACE_DAYS`), two new `EVENT#` actions,
   `LIFECYCLE_ACTOR_SUB`.
4. `lib/table.ts` — the sparse discovery index + `readLifecycleCandidates`.
5. `template.yaml` — the GSI, the function, its own least-privilege role, log
   group, SQS DLQ, bounded retries, two alarms; `Makefile` gains a second target.
6. Tests: `functions/lifecycle.test.ts` drives every AC from an EVENT (never from
   a route), plus deliberate updates to the structural specs.
7. `infra/household/live-isolation-test.py` gains `grace_member_is_read_only`;
   runbook §5 written (it was marked TO BE WRITTEN for this story).

## Auto-decisions (no human was available; spine-closest option taken)

- **The event is a TRIGGER, not data.** `detail.sub` selects whom to re-evaluate;
  the answer always comes from `lib/entitlement.ts`'s canonical read. `detail`'s
  `capabilities` and `version` are never read. EventBridge has no ordering and
  37.4 records that emitting is best-effort, so this makes out-of-order,
  duplicate and dropped deliveries all harmless — and makes the sweep and the
  event path literally the same function. The spec asserts it by putting the
  WRONG capabilities in the test event.
- **Discovery is a SPARSE GSI on the member row, not a separate index item.**
  `lifecycle_status` is present exactly while a row owes the lifecycle work
  (`active`/`grace`, and `removed` without a proven cleanup) and removed for
  good once it does not. On the row itself because a marker *item* can disagree
  with the row it describes; a live member with no item is a member the sweep
  never looks at. It is DISCOVERY only — every decision comes from a
  strongly-consistent `readHouseholdSnapshot` — so the GSI's eventual
  consistency is never load-bearing and it is never an authorization input.
  Template's "no GSI" comment and its test updated deliberately. Projection is
  `household_id` + `member_sub` only (NFR-5). **No Scan is granted anywhere.**
- **IAM: no `dynamodb:LeadingKeys` on the index statement.** On an index query
  that condition is compared against the INDEX's partition key (a member status,
  not a `HOUSEHOLD#` namespace), so the table's condition would deny every query
  and restating the three values would bound nothing. The bound is instead: one
  index resource, two identifiers projected, `Query` only, no write action.
- **Capability regained beats an elapsed deadline.** HD-9 says the sweep removes
  members past `grace_ends_at`; the reason for a removal is the LAPSE (FR-42),
  not the date, so a member who has paid is restored to `active` even if their
  deadline passed. Removing someone who just paid is the one failure this story
  must not have. (36.5 already refuses `/credentials` for an elapsed grace, so
  the cost is read-only access until this runs.)
- **A `grace` row with no deadline is repaired, not removed**: the window is
  re-opened and `lifecycle_member_unreadable` logged. A half-applied transition
  must never be read as an expired one.
- **The audit actor is `LIFECYCLE_ACTOR_SUB` (`system:lifecycle`)**, not the
  member's own sub: recording the lapsed member as their own actor would say they
  `left`. Deliberately not sub-shaped, so it can never become half of a key.
  `removeMember` gained an optional `actorSub` for this.
- **The handler THROWS on failure, on purpose** — that is what the retry and the
  DLQ are for. A sweep collects per-member failures, logs its counts FIRST, then
  fails the invocation so the whole sweep is re-driven (safe: every step is
  idempotent). It does NOT throw on an unrecognised event: that is acknowledged
  with `lifecycle_event_unrecognized`, because a malformed delivery retried for
  hours is an alarm about the rule's pattern, not about a household.
- **Retries bounded to 2 / 6 h**, not Lambda's 2-day default: the daily sweep is
  the real safety net, so an unappliable event belongs where an operator sees it.
- **Idempotence is the conditional transition**, not bookkeeping: the member
  row's update pins the status this run read, so a re-delivery is cancelled and
  the one re-read reports `unchanged` — no second `EVENT#`, no second deadline.
- **Two new log serializers**, both allow-listed: `household_lifecycle` (a
  transition: `request_id`, `sub`, closed `outcome`; emitted only when something
  changed) and `household_lifecycle_sweep` (counts only, no subs). Neither
  carries `household_id`, for the reason the request line does not. The
  delivery's own EventBridge `id` is the request id.
- **37.1's review item 1 is closed here**: the sweep re-cleans any tombstone
  older than the 900 s credential lifetime that carries no `objects_cleaned`
  marker, through the same `removeMember` (which commits no transaction for an
  existing tombstone).
- `ENTITLEMENT_EVENT_*` renamed `BILLING_EVENT_*`: `ENTITLEMENT` is billing's
  sort key and `iam-isolation.test.ts` holds `lib/table.ts` to being its only
  speller. Not weakened.

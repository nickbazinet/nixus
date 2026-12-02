import { requestInstant } from "../lib/clock.ts";
import {
  evaluateMember,
  sweepLifecycle,
  type SweepReport,
} from "../lib/lifecycle.ts";
import {
  logHouseholdAnomaly,
  logLifecycleSweep,
  logUnhandled,
} from "../lib/logging.ts";
import { isUuidShaped } from "../lib/table.ts";

/*
 * The SECOND Lambda of this stack, and the only one no client can reach
 * (Story 37.5, HD-9).
 *
 * It has exactly two triggers, both on the default EventBridge bus:
 *
 *   1. `nixus.billing` / `entitlement.changed` - Story 37.4's best-effort
 *      announcement. It names a `sub` whose entitlement changed; everything else
 *      in the payload is ignored on purpose (see lib/lifecycle.ts: the event is a
 *      trigger, not data).
 *   2. the daily schedule - the missed-event safety net HD-9 requires, which
 *      re-reads every member who owes the lifecycle work.
 *
 * It is a SEPARATE function from the API, not another route, because the two have
 * nothing in common but the table: this one is invoked asynchronously, has no
 * authorizer, no request to answer and no caller to refuse, and it must be able
 * to FAIL so that EventBridge retries it and the dead-letter queue catches what
 * never succeeds. Its execution role is correspondingly smaller - no STS, no
 * Cognito, no Parameter Store, no owner pin.
 *
 * WHAT IT THROWS, and why that is the design: a failure here is how the retry
 * and the DLQ exist at all. A member whose evaluation throws fails the
 * invocation; EventBridge redelivers; a sweep is re-driven in full. Every step of
 * the state machine is idempotent, so a re-drive repeats no write.
 *
 * WHAT IT DOES NOT THROW ON: an event it does not recognise. Retrying a
 * malformed delivery for 24 hours and then alarming on the DLQ would be an alarm
 * about the rule's pattern, not about a household - so it is acknowledged, with
 * the `lifecycle_event_unrecognized` anomaly as its trace.
 */

/* Story 37.4's announcement, named BILLING_* rather than ENTITLEMENT_*: the word
 * `ENTITLEMENT` is the billing table's SORT KEY, and src/iam-isolation.test.ts
 * holds `lib/table.ts` to being the only runtime module that spells it. */
export const BILLING_EVENT_SOURCE = "nixus.billing";
export const BILLING_EVENT_DETAIL_TYPE = "entitlement.changed";
/** What EventBridge puts on a scheduled rule's own delivery. */
export const SCHEDULE_EVENT_SOURCE = "aws.events";
export const SCHEDULE_EVENT_DETAIL_TYPE = "Scheduled Event";

interface EventBridgeDelivery {
  readonly id?: unknown;
  readonly source?: unknown;
  readonly "detail-type"?: unknown;
  readonly detail?: unknown;
}

function text(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

/**
 * The delivery's own id is this invocation's request id.
 *
 * It is what correlates a log line with the delivery that produced it, which is
 * the only way to tell a retry of one event from two events - and it carries no
 * personal data, unlike anything derived from the payload.
 */
function requestIdOf(event: EventBridgeDelivery): string {
  return text(event.id) ?? "lifecycle-no-event-id";
}

export async function dispatchLifecycle(event: unknown): Promise<void> {
  const delivery = (event ?? {}) as EventBridgeDelivery;
  const requestId = requestIdOf(delivery);
  const source = text(delivery.source);
  const detailType = text(delivery["detail-type"]);

  if (
    source === BILLING_EVENT_SOURCE &&
    detailType === BILLING_EVENT_DETAIL_TYPE
  ) {
    await consumeEntitlementChange(delivery, requestId);
    return;
  }

  if (
    source === SCHEDULE_EVENT_SOURCE &&
    detailType === SCHEDULE_EVENT_DETAIL_TYPE
  ) {
    await runSweep(requestId);
    return;
  }

  // Acknowledged, never retried. The rule's pattern is what decides what arrives
  // here, so this line means the template and this dispatch disagree.
  logHouseholdAnomaly({
    request_id: requestId,
    anomaly: "lifecycle_event_unrecognized",
  });
}

async function consumeEntitlementChange(
  delivery: EventBridgeDelivery,
  requestId: string,
): Promise<void> {
  const detail = (delivery.detail ?? {}) as Record<string, unknown>;
  const sub = text(detail.sub);

  // The claim must look like a `sub` BEFORE it becomes half of a key - the same
  // rule the API dispatcher applies to an authorizer claim. Billing is a trusted
  // publisher, but a trusted publisher is still not a reason to compose a key
  // from an arbitrary string.
  if (sub === undefined || !isUuidShaped(sub)) {
    logHouseholdAnomaly({
      request_id: requestId,
      anomaly: "lifecycle_event_unrecognized",
    });
    return;
  }

  try {
    await evaluateMember({ sub, requestId, instant: requestInstant() });
  } catch (error: unknown) {
    // Rethrown ON PURPOSE: the retry and the dead-letter queue are the recovery
    // path for one member's failed evaluation, and swallowing it here would mean
    // a lapse that nothing but tomorrow's sweep ever notices. Only the error's
    // class name is recorded (HD-12).
    logUnhandled(requestId, error);
    throw error;
  }
}

async function runSweep(requestId: string): Promise<void> {
  const startedAt = Date.now();
  let report: SweepReport;

  try {
    report = await sweepLifecycle({ requestId, instant: requestInstant() });
  } catch (error: unknown) {
    logUnhandled(requestId, error);
    throw error;
  }

  logLifecycleSweep({
    request_id: requestId,
    candidates: report.candidates,
    grace_started: report.outcomes.grace_started,
    grace_ended: report.outcomes.grace_ended,
    removed: report.outcomes.removed,
    objects_recleaned: report.outcomes.objects_recleaned,
    contended: report.outcomes.contended,
    unreadable: report.outcomes.unreadable,
    failed: report.failed,
    latency_ms: Date.now() - startedAt,
  });

  // The summary is logged FIRST and the invocation fails SECOND: an operator
  // needs the counts of the run that failed, and a throw before the line would
  // lose exactly the information that says how much of the sweep got through.
  if (report.failed > 0) {
    throw new Error(
      `${report.failed} of ${report.candidates} household members could not be evaluated`,
    );
  }
}

export async function handler(event: unknown): Promise<void> {
  return dispatchLifecycle(event);
}

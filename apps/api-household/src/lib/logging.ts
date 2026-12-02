import type { HouseholdServiceErrorCode } from "@nixus/shared";

/*
 * The only logging transport of this service, and HD-12's mechanism rather than a
 * rule anyone has to remember.
 *
 * The allow-list is EXPLICIT and the signature is what enforces it. Loggable on a
 * request line, and only loggable: `request_id`, `sub`, `route`, `method`,
 * `status`, `latency_ms`, `error_code` - Story 36.3's acceptance criterion, which
 * names sub, route, status, latency and the error code.
 *
 * `household_id` is deliberately NOT on that list even though HD-12 permits the
 * `hid` ("never an object key beyond `hid`"): a request line is emitted for every
 * call, so carrying it there would publish "this person belongs to this
 * household" on every read, for every member, for 14 days. It is carried by the
 * ANOMALY line instead, which is emitted only when this service contradicts
 * itself and is the one case an operator cannot investigate without it.
 *
 * Never logged, under any circumstances: an email address or its HMAC, a display
 * name, a household name, an invite id, any object key or prefix, the invite HMAC
 * key, a brokered credential, a token, a cookie, or a request body. Two things
 * make that structural rather than conventional:
 *
 *   1. `NeverLogged` types every forbidden member as `never`, so a caller that
 *      passes one does not compile - not even through a variable, where an excess
 *      property check alone would not fire; and
 *   2. `logRequest` constructs the emitted object member by member from named
 *      fields, and never spreads its argument - so a member that reached it
 *      anyway still cannot reach CloudWatch.
 *
 * src/no-personal-data.test.ts drives the real dispatcher over a household whose
 * name and display names are distinctive strings and asserts no log line and no
 * response body contains any of them (NFR-5).
 */

export interface LoggableRequestFields {
  readonly request_id: string;
  readonly route: string;
  readonly method: string;
  readonly status: number;
  readonly latency_ms: number;
  /** Absent on a rejected identity, so an unusable claim is never echoed. */
  readonly sub?: string;
  /** Only a code the closed union names; an unstated failure logs `null`. */
  readonly error_code?: HouseholdServiceErrorCode;
}

/**
 * Every field NFR-5 and HD-12 forbid, typed `never`. A caller holding one of these
 * cannot be passed to the serializer at all, which is the difference between a
 * mechanism and a prohibition.
 */
export interface NeverLogged {
  readonly email?: never;
  readonly email_hmac?: never;
  readonly invitee_hmac?: never;
  readonly display_name?: never;
  readonly household_name?: never;
  readonly name?: never;
  readonly invite_id?: never;
  readonly key?: never;
  readonly object_key?: never;
  readonly prefix?: never;
  readonly bucket?: never;
  readonly hmac_key?: never;
  readonly access_key_id?: never;
  readonly secret_access_key?: never;
  readonly session_token?: never;
  readonly token?: never;
  readonly access_token?: never;
  readonly refresh_token?: never;
  readonly id_token?: never;
  readonly authorization?: never;
  readonly cookie?: never;
  readonly body?: never;
  readonly raw_body?: never;
}

/**
 * A request line carries no `household_id` either, and the exclusion is typed
 * rather than remembered: `logHouseholdAnomaly` is the one serializer that takes
 * it (see the module comment).
 */
export type RequestLogFields = LoggableRequestFields &
  NeverLogged & { readonly household_id?: never };

export function logRequest(fields: RequestLogFields): void {
  // Constructed member by member from the allow-list. Never a spread of
  // `fields`: a spread is how an extra member arrives in CloudWatch.
  const line = {
    event: "household_request",
    request_id: fields.request_id,
    sub: fields.sub ?? null,
    route: fields.route,
    method: fields.method,
    status: fields.status,
    latency_ms: fields.latency_ms,
    error_code: fields.error_code ?? null,
  };

  if (fields.status >= 500) {
    console.error(JSON.stringify(line));
    return;
  }
  console.log(JSON.stringify(line));
}

/**
 * A throw that escaped the dispatcher's own classification. Only the error's
 * class name is recorded: an exception message can carry an email address, a
 * household name, or a composed key.
 */
export function logUnhandled(requestId: string, error: unknown): void {
  console.error(
    JSON.stringify({
      event: "household_unhandled_error",
      request_id: requestId,
      error_name: error instanceof Error ? error.name : "unknown",
    }),
  );
}

/**
 * A named, CLOSED set of conditions an operator has to be able to find in the
 * logs but which are not request outcomes.
 *
 * The union is closed for the same reason the request serializer's field list is:
 * an anomaly name supplied by a caller would be a free-text channel into
 * CloudWatch, and a free-text channel is how an email address gets logged
 * (NFR-5). Only the name, the request id, the `sub` and the household id - all
 * already on the allow-list - are emitted.
 *
 * `dangling_membership` is `USER#<sub>/MEMBERSHIP` pointing at a household whose
 * `META` or whose own `MEMBER#` row is not there. That is a defect in the single
 * writer of the table (HD-5), and the read path answers `unavailable` rather than
 * claiming the caller has no household - so without its own log line it would be
 * invisible behind a 503.
 *
 * `malformed_record` is a stored record this build cannot parse, refused rather
 * than guessed at.
 *
 * `invite_lookup_unavailable` is the one that is NOT a contradiction: resolving
 * pending invites needs Cognito and Parameter Store, and a failure there answers
 * `GET /me` with an empty invite list instead of a 503 (NFR-8) - so this line is
 * the only trace that an invitee was briefly not shown an invitation.
 */
export const HOUSEHOLD_ANOMALIES = [
  "dangling_membership",
  "malformed_record",
  "invite_lookup_unavailable",
  /**
   * A removal committed, but the departing member's `members/<sub>/*` or
   * `inbox/<sub>/*` objects were not all deleted (Story 37.1). The membership
   * change is already true, so this is leftover storage rather than a failed
   * removal - and re-running the removal, or Story 37.5's sweep, finishes it.
   */
  "member_objects_not_deleted",
  /**
   * An event reached `functions/lifecycle.ts` that is neither
   * `nixus.billing/entitlement.changed` nor the daily schedule (Story 37.5). It
   * is acknowledged rather than retried - a malformed delivery retried for 24
   * hours is an alarm about nothing - so this line is the only trace that the
   * rule's pattern and the handler's dispatch disagree.
   */
  "lifecycle_event_unrecognized",
  /**
   * The lifecycle reached a member row it could not act on: named by the
   * discovery index but absent from its household, or in `grace` with no
   * deadline. Both are defects of the table's single writer (HD-5), and the
   * lifecycle takes the safe branch (nothing, or re-opening the window) rather
   * than removing somebody on the strength of a record it does not understand.
   */
  "lifecycle_member_unreadable",
] as const;
export type HouseholdAnomaly = (typeof HOUSEHOLD_ANOMALIES)[number];

export function logHouseholdAnomaly(
  args: {
    readonly request_id: string;
    readonly anomaly: HouseholdAnomaly;
    readonly sub?: string;
    readonly household_id?: string;
  } & NeverLogged,
): void {
  console.error(
    JSON.stringify({
      event: "household_anomaly",
      request_id: args.request_id,
      anomaly: args.anomaly,
      sub: args.sub ?? null,
      household_id: args.household_id ?? null,
    }),
  );
}

/* ------------------------------------------------------------------------- *
 * The lifecycle's own two lines (Story 37.5)
 * ------------------------------------------------------------------------- */

/**
 * One member's lifecycle transition.
 *
 * Deliberately NOT carrying `household_id`, for the reason the request line does
 * not: the grace of one member is a fact about a PERSON, and an operator
 * investigating a lapse has the sub from the alarm's own event and can read the
 * household from the table. The anomaly line remains the one serializer that
 * takes the household id.
 *
 * `outcome` is typed against the closed vocabulary in `lib/lifecycle.ts` by its
 * caller, so no free-text status can reach CloudWatch (NFR-5).
 */
export function logLifecycleTransition(
  fields: {
    readonly request_id: string;
    readonly sub: string;
    readonly outcome: string;
  } & NeverLogged & { readonly household_id?: never },
): void {
  console.log(
    JSON.stringify({
      event: "household_lifecycle",
      request_id: fields.request_id,
      sub: fields.sub,
      outcome: fields.outcome,
    }),
  );
}

/**
 * One sweep, as COUNTS and nothing else - no subs, no households.
 *
 * This is the line that tells an operator the safety net ran: a sweep that
 * finds candidates and changes nothing is healthy, and a sweep with a non-zero
 * `failed` is the signal to look at the dead-letter queue, because the handler
 * fails the invocation in that case and the whole sweep is re-driven.
 */
export function logLifecycleSweep(
  fields: {
    readonly request_id: string;
    readonly candidates: number;
    readonly grace_started: number;
    readonly grace_ended: number;
    readonly removed: number;
    readonly objects_recleaned: number;
    readonly contended: number;
    readonly unreadable: number;
    readonly failed: number;
    readonly latency_ms: number;
  } & NeverLogged & { readonly sub?: never; readonly household_id?: never },
): void {
  const line = {
    event: "household_lifecycle_sweep",
    request_id: fields.request_id,
    candidates: fields.candidates,
    grace_started: fields.grace_started,
    grace_ended: fields.grace_ended,
    removed: fields.removed,
    objects_recleaned: fields.objects_recleaned,
    contended: fields.contended,
    unreadable: fields.unreadable,
    failed: fields.failed,
    latency_ms: fields.latency_ms,
  };

  if (fields.failed > 0) {
    console.error(JSON.stringify(line));
    return;
  }
  console.log(JSON.stringify(line));
}

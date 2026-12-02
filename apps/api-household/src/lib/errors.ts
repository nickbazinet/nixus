import {
  HOUSEHOLD_ERROR_HTTP_STATUS,
  type HouseholdErrorResponse,
  type HouseholdServiceErrorCode,
} from "@nixus/shared";

/*
 * The one error vocabulary of the household API (HD-12), and the module that
 * decides what a refusal looks like on the wire.
 *
 * Two shapes, not one, because the shared contract's error union is CLOSED at the
 * eleven codes HD-12 enumerates and deliberately has no "something went wrong"
 * member:
 *
 *   - a STATED failure is one of the nine codes the service may emit. It carries
 *     the `{error:{code,message,request_id}}` envelope, and its HTTP status comes
 *     from the contract's `HOUSEHOLD_ERROR_HTTP_STATUS` rather than from here.
 *   - an UNSTATED failure is one the union cannot name - an unauthenticated
 *     caller, a malformed body, a route that does not exist, an oversize body, a
 *     server fault. It carries NO envelope: `{message, request_id}` only, exactly
 *     as `HOUSEHOLD_GATEWAY_RESPONSES` states with `code: null` for the same
 *     failures when API Gateway produces them. The caller reports it through the
 *     transport or auth path it already has instead of being told something
 *     specific and false about its household.
 *
 * `fail` takes a `HouseholdServiceErrorCode`, so the two client-only codes
 * (`household_requires_sync`, `household_unsupported_operation`) cannot reach the
 * wire from here: naming one is a compile error, not a confusing response.
 *
 * No message ever carries a submitted value, an email, a display name, a
 * household name or an object key (NFR-5).
 */

export interface HouseholdStatedFailure {
  readonly code: HouseholdServiceErrorCode;
}

/**
 * The CLOSED set of failures the contract's union cannot name, with the status
 * each is answered with. These names never cross the wire - they exist so the
 * service can tell them apart in its own code and in its logs.
 *
 * `malformed_request` is 400 and `unknown_route` 404 for the reason the gateway's
 * own DEFAULT_4XX keeps its status: an unclassified 4xx's status is the one piece
 * of information it does carry.
 */
export const HOUSEHOLD_UNSTATED_FAILURES = {
  unauthorized: 401,
  malformed_request: 400,
  unknown_route: 404,
  request_too_large: 413,
  unavailable: 503,
} as const;

export type HouseholdUnstatedReason = keyof typeof HOUSEHOLD_UNSTATED_FAILURES;

export interface HouseholdUnstatedFailure {
  readonly reason: HouseholdUnstatedReason;
}

export type HouseholdFailure =
  | HouseholdStatedFailure
  | HouseholdUnstatedFailure;

export function isStated(
  failure: HouseholdFailure,
): failure is HouseholdStatedFailure {
  return "code" in failure;
}

/** Fixed English support sentences. Never rendered: a surface resolves its own
 * EN/FR copy from `code` alone (HD-12). */
export const STATED_MESSAGES: Readonly<
  Record<HouseholdServiceErrorCode, string>
> = {
  not_member: "You are not a member of this household.",
  already_in_household: "This account already belongs to a household.",
  household_full: "This household is full.",
  invite_not_found: "That invitation cannot be found.",
  invite_expired: "That invitation expired.",
  invite_email_mismatch: "That invitation was sent to another address.",
  premium_required: "Your plan does not include this capability.",
  household_read_only: "This household is read-only.",
  rate_limited: "Too many requests.",
};

export const UNSTATED_MESSAGES: Readonly<
  Record<HouseholdUnstatedReason, string>
> = {
  unauthorized: "Authentication required.",
  malformed_request: "The request could not be read.",
  unknown_route: "No such household route.",
  request_too_large: "The request is too large.",
  unavailable: "The household service is unavailable.",
};

export function statusFor(failure: HouseholdFailure): number {
  return isStated(failure)
    ? HOUSEHOLD_ERROR_HTTP_STATUS[failure.code]
    : HOUSEHOLD_UNSTATED_FAILURES[failure.reason];
}

export function messageFor(failure: HouseholdFailure): string {
  return isStated(failure)
    ? STATED_MESSAGES[failure.code]
    : UNSTATED_MESSAGES[failure.reason];
}

/** No envelope, on purpose: the closed union cannot name this failure (HD-12). */
export interface HouseholdUnstatedResponse {
  readonly message: string;
  readonly request_id: string;
}

export function errorBodyFor(
  failure: HouseholdFailure,
  requestId: string,
): HouseholdErrorResponse | HouseholdUnstatedResponse {
  const message = messageFor(failure);

  if (!isStated(failure)) {
    return { message, request_id: requestId };
  }
  return {
    error: { code: failure.code, message, request_id: requestId },
  };
}

/**
 * Carries a failure out of the layer that detected it. The dispatcher is the only
 * place that turns one into a response, so no handler spells an HTTP status.
 */
export class HouseholdFailureError extends Error {
  readonly failure: HouseholdFailure;

  constructor(failure: HouseholdFailure) {
    super(isStated(failure) ? failure.code : failure.reason);
    this.name = "HouseholdFailureError";
    this.failure = failure;
  }
}

export function fail(code: HouseholdServiceErrorCode): never {
  throw new HouseholdFailureError({ code });
}

export function failUnstated(reason: HouseholdUnstatedReason): never {
  throw new HouseholdFailureError({ reason });
}

const THROTTLING_ERROR_NAMES: readonly string[] = [
  "ProvisionedThroughputExceededException",
  "RequestLimitExceeded",
  "ThrottlingException",
  "TooManyRequestsException",
];

/**
 * Anything the service did not classify itself. DynamoDB throttling is the one
 * failure a client should retry, and the contract already names it
 * (`rate_limited` is also the only recoverable code), so it keeps its envelope;
 * everything else is an unstated `unavailable`, with no detail from the
 * underlying error on the wire - an exception message can carry an email, a
 * household name or a composed key (NFR-5).
 */
export function failureFromUnknown(error: unknown): HouseholdFailure {
  if (error instanceof HouseholdFailureError) return error.failure;

  const name = error instanceof Error ? error.name : "";
  return THROTTLING_ERROR_NAMES.includes(name)
    ? { code: "rate_limited" }
    : { reason: "unavailable" };
}

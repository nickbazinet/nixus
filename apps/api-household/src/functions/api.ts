import type { APIGatewayProxyEvent, APIGatewayProxyResult } from "aws-lambda";
import { HOUSEHOLD_BODY_MAX_BYTES } from "@nixus/shared";

import { handleMe } from "../handlers/me.ts";
import {
  HouseholdFailureError,
  errorBodyFor,
  failUnstated,
  failureFromUnknown,
  isStated,
  statusFor,
  type HouseholdFailure,
} from "../lib/errors.ts";
import { logRequest, logUnhandled } from "../lib/logging.ts";
import { isUuidShaped } from "../lib/table.ts";

/*
 * The sole Lambda entry point (HD-5's single writer, HD-12's single error and log
 * boundary). Every household route is served from here; there is never a Lambda
 * per route.
 *
 * The custom domain's API mapping strips the `v1/household` base path, so the
 * REST resources are `/me` and - as later stories add them - `/`, `/invites`,
 * `/credentials`.
 *
 * EVERY route requires an identity. Unlike billing, this service publishes no
 * unauthenticated route at all and has no list of exceptions to keep in step with
 * the template: there is nothing in a household that is public, and
 * src/template-scaffold.test.ts asserts no event in the template opts out of the
 * Cognito authorizer.
 */

const JSON_CONTENT_TYPE = "application/json";

export const ME_ROUTE = "/me";

/**
 * The CLOSED set of routes this build serves. A request for anything else is an
 * UNSTATED `unknown_route`: it is unreachable through the deployed API, because
 * API Gateway answers an undeclared route itself, so reaching it means the
 * template and this table disagree.
 */
export const ROUTE_KEYS: readonly string[] = [`GET ${ME_ROUTE}`];

interface RouteOutcome {
  readonly status: number;
  readonly body: string;
}

function claimsOf(
  event: APIGatewayProxyEvent,
): Record<string, unknown> | undefined {
  // The authorizer's verified claims are the only source of identity.
  return event.requestContext.authorizer?.claims as
    | Record<string, unknown>
    | undefined;
}

function subFromAuthorizer(event: APIGatewayProxyEvent): string | undefined {
  const sub = claimsOf(event)?.sub;
  return typeof sub === "string" ? sub : undefined;
}

/**
 * The request-body bound, as the only thing this build does with a body: no
 * household route takes one yet, and the ceiling has to hold anyway.
 *
 * Checked on BYTES, not characters: a body of multi-byte characters is larger
 * than its length suggests. The closed union has no payload member, so an
 * oversize body carries no envelope - exactly what HOUSEHOLD_GATEWAY_RESPONSES
 * states for API Gateway's own REQUEST_TOO_LARGE.
 */
function assertBodyWithinBound(event: APIGatewayProxyEvent): void {
  if (event.body === null || event.body === undefined) return;

  const bytes = event.isBase64Encoded
    ? Buffer.from(event.body, "base64").byteLength
    : Buffer.byteLength(event.body, "utf8");

  if (bytes > HOUSEHOLD_BODY_MAX_BYTES) {
    failUnstated("request_too_large");
  }
}

function ok(payload: unknown): RouteOutcome {
  // `undefined` would serialize to an empty body; every success body is JSON.
  return { status: 200, body: JSON.stringify(payload ?? null) };
}

async function runRoute(args: {
  readonly routeKey: string;
  readonly sub: string;
  readonly requestId: string;
}): Promise<RouteOutcome> {
  const { routeKey, sub, requestId } = args;

  if (routeKey === `GET ${ME_ROUTE}`) {
    return ok(await handleMe({ sub, requestId }));
  }

  failUnstated("unknown_route");
}

export async function dispatch(
  event: APIGatewayProxyEvent,
): Promise<APIGatewayProxyResult> {
  const startedAt = Date.now();
  const requestId = event.requestContext.requestId;
  const method = event.httpMethod.toUpperCase();
  const route = event.resource || event.path;
  const routeKey = `${method} ${route}`;

  const sub = subFromAuthorizer(event);
  let outcome: RouteOutcome;
  let failure: HouseholdFailure | undefined;

  try {
    // The claim must look like a `sub` BEFORE any key is composed from it.
    if (sub === undefined || !isUuidShaped(sub)) {
      failUnstated("unauthorized");
    }
    // Checked even on a route that takes no body, so an oversize request is
    // refused before a handler runs rather than after it has read storage.
    assertBodyWithinBound(event);
    outcome = await runRoute({ routeKey, sub, requestId });
  } catch (error) {
    failure = failureFromUnknown(error);
    // Only a throw the service did NOT classify itself gets the second line. A
    // deliberate `failUnstated("unavailable")` is a decision, not a surprise,
    // and recording it as an unhandled error would bury the real ones in noise.
    if (!(error instanceof HouseholdFailureError)) logUnhandled(requestId, error);
    outcome = {
      status: statusFor(failure),
      body: JSON.stringify(errorBodyFor(failure, requestId)),
    };
  }

  logRequest({
    request_id: requestId,
    // A rejected identity is never echoed, not even into our own logs.
    sub:
      failure !== undefined &&
      !isStated(failure) &&
      failure.reason === "unauthorized"
        ? undefined
        : sub,
    route,
    method,
    status: outcome.status,
    latency_ms: Date.now() - startedAt,
    error_code:
      failure !== undefined && isStated(failure) ? failure.code : undefined,
  });

  return {
    statusCode: outcome.status,
    headers: { "Content-Type": JSON_CONTENT_TYPE },
    body: outcome.body,
  };
}

export async function handler(
  event: APIGatewayProxyEvent,
): Promise<APIGatewayProxyResult> {
  return dispatch(event);
}

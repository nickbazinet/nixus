import { createHash, createHmac } from "node:crypto";

import type { BillingCapability } from "@nixus/shared";

import { logBillingAnomaly } from "./logging.ts";
import { emitBillingMetric } from "./metrics.ts";

/*
 * HD-9's one outbound announcement, and the whole of what billing knows about
 * anything downstream of it.
 *
 * After the webhook's ENTITLEMENT transaction commits, one event goes onto the
 * DEFAULT EventBridge bus:
 *
 *   source       nixus.billing
 *   detail-type  entitlement.changed
 *   detail       { sub, capabilities, version }
 *
 * `capabilities` is the opaque list this service already owns and `version` is the
 * entitlement version it just wrote, so a consumer can order two announcements
 * without asking billing anything. There is no consumer named here and no concept
 * of one: a service that cared who listens would be coupled to it.
 *
 * BEST-EFFORT, and that is a requirement rather than a concession. The webhook has
 * already committed by the time this runs, so failing it would make Stripe retry an
 * event that converged - re-signing, re-writing, and still not delivering. Every
 * failure is therefore swallowed here, logged through the one serializer, and
 * counted on `EntitlementAnnounceFailure`, which has its own alarm. A consumer's
 * own sweep is the safety net for a dropped event (HD-9), not a retry here.
 *
 * TRANSPORT. This is a signed `fetch` rather than `@aws-sdk/client-eventbridge`:
 * adding that client means a `pnpm-lock.yaml` write, which the repo's `[skip ci]`
 * rule forbids in a commit meant to deploy billing. It is deliberately one function
 * behind `setEventTransportForTesting`, so replacing it with the SDK client later is
 * a local edit and no caller changes. Credentials come from the execution
 * environment Lambda always populates; absent credentials are an ordinary emit
 * failure, which is the same path a denied `events:PutEvents` takes.
 */

export const ENTITLEMENT_CHANGED_SOURCE = "nixus.billing";
export const ENTITLEMENT_CHANGED_DETAIL_TYPE = "entitlement.changed";

/** The bus is the account's default one (HD-9). Fixed by AWS, so it is a constant
 * rather than a stack parameter; src/template-scaffold.test.ts asserts the IAM
 * grant names this same bus. */
export const ENTITLEMENT_EVENT_BUS_NAME = "default";

const SERVICE = "events";
const ALGORITHM = "AWS4-HMAC-SHA256";
const CONTENT_TYPE = "application/x-amz-json-1.1";
const TARGET = "AWSEvents.PutEvents";

export interface EntitlementChangedDetail {
  readonly sub: string;
  readonly capabilities: readonly BillingCapability[];
  readonly version: number;
}

export interface EventTransportRequest {
  readonly url: string;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: string;
}

export interface EventTransportResponse {
  readonly status: number;
  readonly body: string;
}

export type EventTransport = (
  request: EventTransportRequest,
) => Promise<EventTransportResponse>;

async function fetchTransport(
  request: EventTransportRequest,
): Promise<EventTransportResponse> {
  const response = await fetch(request.url, {
    method: "POST",
    headers: { ...request.headers },
    body: request.body,
  });
  return { status: response.status, body: await response.text() };
}

let transport: EventTransport = fetchTransport;

/** Test seam: lets a spec observe the signed request without a network stack. */
export function setEventTransportForTesting(
  override: EventTransport | undefined,
): void {
  transport = override ?? fetchTransport;
}

interface SigningIdentity {
  readonly accessKeyId: string;
  readonly secretAccessKey: string;
  readonly sessionToken: string | null;
  readonly region: string;
}

function environmentIdentity(): SigningIdentity | null {
  const accessKeyId = process.env.AWS_ACCESS_KEY_ID;
  const secretAccessKey = process.env.AWS_SECRET_ACCESS_KEY;
  const region = process.env.AWS_REGION ?? process.env.AWS_DEFAULT_REGION;

  if (!accessKeyId || !secretAccessKey || !region) return null;

  return {
    accessKeyId,
    secretAccessKey,
    sessionToken: process.env.AWS_SESSION_TOKEN ?? null,
    region,
  };
}

function sha256Hex(value: string): string {
  return createHash("sha256").update(value, "utf8").digest("hex");
}

function hmac(key: Buffer | string, value: string): Buffer {
  return createHmac("sha256", key).update(value, "utf8").digest();
}

/** `YYYYMMDDTHHMMSSZ`, the only timestamp format SigV4 accepts. */
function amzDate(now: Date): string {
  return `${now.toISOString().replace(/[-:]/g, "").slice(0, 15)}Z`;
}

export function putEventsBody(detail: EntitlementChangedDetail): string {
  return JSON.stringify({
    Entries: [
      {
        Source: ENTITLEMENT_CHANGED_SOURCE,
        DetailType: ENTITLEMENT_CHANGED_DETAIL_TYPE,
        EventBusName: ENTITLEMENT_EVENT_BUS_NAME,
        Detail: JSON.stringify({
          sub: detail.sub,
          capabilities: [...detail.capabilities],
          version: detail.version,
        }),
      },
    ],
  });
}

/**
 * One signed PutEvents request. Separated from the send so a spec can assert the
 * canonical request and the authorization header without a transport at all - the
 * two parts a signing mistake hides in.
 */
export function signedPutEventsRequest(args: {
  readonly identity: SigningIdentity;
  readonly body: string;
  readonly now: Date;
}): EventTransportRequest {
  const { identity, body } = args;
  const host = `${SERVICE}.${identity.region}.amazonaws.com`;
  const timestamp = amzDate(args.now);
  const date = timestamp.slice(0, 8);
  const payloadHash = sha256Hex(body);

  // Sorted by header name, which is what SigV4 requires and what this literal
  // order already is; the session token is present on every Lambda credential and
  // absent only for a long-lived key.
  const headers: Record<string, string> = {
    "content-type": CONTENT_TYPE,
    host,
    "x-amz-date": timestamp,
    ...(identity.sessionToken === null
      ? {}
      : { "x-amz-security-token": identity.sessionToken }),
    "x-amz-target": TARGET,
  };

  const names = Object.keys(headers).sort();
  const signedHeaders = names.join(";");
  const canonicalHeaders = names
    .map((name) => `${name}:${headers[name]!}\n`)
    .join("");

  const canonicalRequest = `POST\n/\n\n${canonicalHeaders}\n${signedHeaders}\n${payloadHash}`;
  const scope = `${date}/${identity.region}/${SERVICE}/aws4_request`;
  const stringToSign = `${ALGORITHM}\n${timestamp}\n${scope}\n${sha256Hex(canonicalRequest)}`;

  const signingKey = hmac(
    hmac(hmac(hmac(`AWS4${identity.secretAccessKey}`, date), identity.region), SERVICE),
    "aws4_request",
  );
  const signature = hmac(signingKey, stringToSign).toString("hex");

  return {
    url: `https://${host}/`,
    headers: {
      ...headers,
      authorization: `${ALGORITHM} Credential=${identity.accessKeyId}/${scope}, SignedHeaders=${signedHeaders}, Signature=${signature}`,
    },
    body,
  };
}

/** A PutEvents call can answer 200 and still have rejected the entry, which is why
 * the status alone is not the success condition. An answer with no
 * `FailedEntryCount` at all is not a success either: the field is always present
 * in a real response, so its absence means the body is not the answer this reads
 * - and claiming the announcement landed is the one thing that must not follow
 * from a body nobody understood. */
function entryAccepted(response: EventTransportResponse): boolean {
  if (response.status !== 200) return false;

  try {
    const parsed: unknown = JSON.parse(response.body);
    const failed =
      typeof parsed === "object" && parsed !== null
        ? (parsed as { FailedEntryCount?: unknown }).FailedEntryCount
        : undefined;
    return failed === 0;
  } catch {
    return false;
  }
}

/**
 * Announces one committed entitlement change. Returns whether it landed, and
 * NEVER throws: the caller has already acknowledged a Stripe event by the time
 * this runs.
 */
export async function announceEntitlementChanged(args: {
  readonly detail: EntitlementChangedDetail;
  readonly now: Date;
  readonly requestId: string;
}): Promise<boolean> {
  const { detail, requestId } = args;

  try {
    const identity = environmentIdentity();
    if (identity === null) throw new Error("no signing identity");

    const response = await transport(
      signedPutEventsRequest({
        identity,
        body: putEventsBody(detail),
        now: args.now,
      }),
    );

    if (!entryAccepted(response)) throw new Error("entry rejected");
    return true;
  } catch {
    // The response body is NEVER logged: it is an AWS error document, and the
    // allow-list serializer is the only transport (AD-14). The dedicated alarm
    // reads the metric, so a dropped announcement is visible without it.
    logBillingAnomaly({
      request_id: requestId,
      anomaly: "entitlement_announce_failed",
      sub: detail.sub,
    });
    await emitBillingMetric("EntitlementAnnounceFailure");
    return false;
  }
}

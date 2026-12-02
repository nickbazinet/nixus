import { createHmac, timingSafeEqual } from "node:crypto";
import { GetParameterCommand, SSMClient } from "@aws-sdk/client-ssm";

/*
 * THE sole holder of the invite-email HMAC key (HD-5), and the only module that
 * ever sees an email address in this service.
 *
 * The key lives in SSM Parameter Store as a `SecureString`, is read once per
 * execution environment with `WithDecryption: true`, and never becomes an
 * environment variable, a template value, a response member or a log line - only
 * the parameter NAME crosses any of those boundaries. The same shape as
 * apps/api-billing/src/lib/stripe.ts, for the same reason.
 *
 * What the key buys: an invite is stored under
 * `HMAC-SHA256(key, lower(trim(email)))` and looked up by the same hash computed
 * from a VERIFIED Cognito claim. A stolen table dump therefore cannot be matched
 * against an email list without the key, and nothing in the table says who was
 * invited. A plain digest would be trivially matched against any address anyone
 * cared to guess, which is exactly the property the keyed hash removes.
 *
 * No function here echoes an address, a hash input or the key in a thrown error:
 * the only value any of them can throw with is the parameter NAME.
 */

const EMAIL_HMAC_ALGORITHM = "sha256";

let ssmClient: SSMClient | undefined;

function getSsmClient(): SSMClient {
  if (!ssmClient) {
    ssmClient = new SSMClient({});
  }
  return ssmClient;
}

/** Test seam: lets a spec inject a stubbed SSM client without a network stack. */
export function setSsmClientForTesting(client: SSMClient | undefined): void {
  ssmClient = client;
}

let loaded: Promise<Buffer> | undefined;

/** Test seam: clears the cold-start memo between specs. */
export function resetInviteEmailKeyForTesting(): void {
  loaded = undefined;
}

function parameterName(): string {
  const name = process.env.INVITE_EMAIL_HMAC_KEY_PARAMETER_NAME;
  if (!name) {
    throw new Error("INVITE_EMAIL_HMAC_KEY_PARAMETER_NAME is not configured");
  }
  return name;
}

/**
 * Memoised at module scope, so the Parameter Store read happens once per
 * execution environment rather than once per request - which is also what keeps
 * an invite-heavy household from hammering a throttled API.
 *
 * The PROMISE is cached, so two concurrent first requests make one read. A
 * REJECTED load is not cached: a transient Parameter Store failure must not
 * poison the container for the rest of its life.
 *
 * The key is held in memory for the container's lifetime and nowhere else: not
 * in the environment, not on disk, not in a response, not in a log.
 */
function inviteEmailKey(): Promise<Buffer> {
  if (!loaded) {
    loaded = readInviteEmailKey().catch((error: unknown) => {
      loaded = undefined;
      throw error;
    });
  }
  return loaded;
}

async function readInviteEmailKey(): Promise<Buffer> {
  const name = parameterName();
  const result = await getSsmClient().send(
    new GetParameterCommand({ Name: name, WithDecryption: true }),
  );
  const value = result.Parameter?.Value;
  if (typeof value !== "string" || value.length === 0) {
    // The parameter NAME is safe to name; the value is what must never appear.
    throw new Error(`SSM parameter ${name} holds no value`);
  }
  return Buffer.from(value, "utf8");
}

/**
 * `lower(trim(email))` - HD-5's normalisation, and the exact string the hash is
 * computed over on BOTH sides, so the address an inviter types and the verified
 * claim an invitee signs in with hash to the same value.
 *
 * Deliberately nothing more: no Gmail dot-folding, no plus-tag stripping, no
 * Unicode normalisation. Each would make two addresses the provider treats as
 * different hash the same, which is an invite delivered to the wrong person.
 */
export function normalizeInviteEmail(email: string): string {
  return email.trim().toLowerCase();
}

/** `HMAC-SHA256(key, lower(trim(email)))`, lower-case hex (HD-5). */
export async function hashInviteEmail(email: string): Promise<string> {
  const key = await inviteEmailKey();
  return createHmac(EMAIL_HMAC_ALGORITHM, key)
    .update(normalizeInviteEmail(email), "utf8")
    .digest("hex");
}

/**
 * Constant-time comparison of two stored hashes.
 *
 * Both values are hex of a fixed length, so a length mismatch is a malformed
 * record rather than a secret, and the timing of the comparison itself carries
 * no information an attacker could use to learn an address - but comparing a
 * value derived from a server key with `===` is the habit that eventually leaks
 * one, so it is not formed here.
 */
export function inviteEmailHashesMatch(left: string, right: string): boolean {
  if (left.length !== right.length) return false;
  return timingSafeEqual(Buffer.from(left, "utf8"), Buffer.from(right, "utf8"));
}

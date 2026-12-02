import {
  AdminGetUserCommand,
  CognitoIdentityProviderClient,
} from "@aws-sdk/client-cognito-identity-provider";

/*
 * The invitee's address, resolved SERVER-SIDE from the verified claim and never
 * taken from a request (HD-5).
 *
 * A client-supplied "this is my email" would make an invite acceptable by anyone
 * who guessed an invite id, so the only address this service will hash on the
 * invitee's behalf is one Cognito says it verified. `AdminGetUser(sub)` is the
 * one call, it is read-only, and the role holds no other Cognito action - no
 * list, no update, no delete.
 *
 * The address never leaves this module except as an HMAC: the only consumer is
 * `lib/invite-email.ts`, and nothing logs or returns it (NFR-5).
 */

let client: CognitoIdentityProviderClient | undefined;

function getClient(): CognitoIdentityProviderClient {
  if (!client) {
    client = new CognitoIdentityProviderClient({});
  }
  return client;
}

/** Test seam: lets a spec inject a stubbed Cognito client without a network stack. */
export function setCognitoClientForTesting(
  stub: CognitoIdentityProviderClient | undefined,
): void {
  client = stub;
}

function userPoolId(): string {
  const id = process.env.COGNITO_USER_POOL_ID;
  if (!id) {
    throw new Error("COGNITO_USER_POOL_ID is not configured");
  }
  return id;
}

/**
 * The caller's VERIFIED email, or `null`.
 *
 * `null` for three different situations on purpose - no such user, no email
 * attribute, and an email whose `email_verified` is not `true` - because the
 * household consequence is identical in all three: there is no address this
 * service may hash on their behalf, so there is no invite it can match them to.
 * An UNVERIFIED address is treated as absent rather than used, since anyone can
 * type any address into a sign-up form, and honouring one would let a stranger
 * claim an invite sent to someone else.
 */
export async function verifiedEmailForSub(sub: string): Promise<string | null> {
  const result = await getClient().send(
    new AdminGetUserCommand({ UserPoolId: userPoolId(), Username: sub }),
  );

  const attributes = result.UserAttributes ?? [];
  const value = (name: string): string | undefined =>
    attributes.find((attribute) => attribute.Name === name)?.Value;

  if (value("email_verified") !== "true") return null;

  const email = value("email");
  return typeof email === "string" && email.trim().length > 0 ? email : null;
}

import {
  HOUSEHOLD_NAME_MAX_LENGTH,
  MEMBER_DISPLAY_NAME_MAX_LENGTH,
} from "@nixus/shared";

import { failUnstated } from "./errors.ts";

/*
 * The request-body boundary. Every value a handler reads from a body comes
 * through here, which is what keeps validation from being re-decided per route.
 *
 * A body this cannot read is an UNSTATED `malformed_request` (400) and carries no
 * envelope: the closed error union has no member for "your JSON was wrong"
 * (HD-12), and inventing one would tell a user something specific and false
 * about their household.
 *
 * NOTHING here ever echoes a submitted value - not in a refusal, not in a log.
 * The bound it enforces comes from the shared contract, so the desktop's own
 * field limits and the server's are the same number (36.2's policy numbers).
 */

export function parseJsonBody(raw: string | null): Record<string, unknown> {
  if (raw === null || raw.trim().length === 0) {
    failUnstated("malformed_request");
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    failUnstated("malformed_request");
  }

  // An array and `null` are both `typeof "object"`; neither is a request body.
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
    failUnstated("malformed_request");
  }
  return parsed as Record<string, unknown>;
}

/**
 * A required, non-empty, length-bounded string, TRIMMED.
 *
 * Trimmed before the emptiness check, so `"   "` is a missing name rather than a
 * household called three spaces - and trimmed before storage, so no stored name
 * differs from another only by whitespace a user cannot see.
 */
function requiredText(
  body: Record<string, unknown>,
  field: string,
  maxLength: number,
): string {
  const value = body[field];
  if (typeof value !== "string") {
    failUnstated("malformed_request");
  }

  const trimmed = value.trim();
  if (trimmed.length === 0 || trimmed.length > maxLength) {
    failUnstated("malformed_request");
  }
  return trimmed;
}

export interface CreateHouseholdBody {
  readonly name: string;
  readonly displayName: string;
}

export function parseCreateHouseholdBody(
  raw: string | null,
): CreateHouseholdBody {
  const body = parseJsonBody(raw);
  return {
    name: requiredText(body, "name", HOUSEHOLD_NAME_MAX_LENGTH),
    displayName: requiredText(
      body,
      "display_name",
      MEMBER_DISPLAY_NAME_MAX_LENGTH,
    ),
  };
}

export function parseRenameHouseholdBody(raw: string | null): { name: string } {
  const body = parseJsonBody(raw);
  return { name: requiredText(body, "name", HOUSEHOLD_NAME_MAX_LENGTH) };
}

export function parseAcceptInviteBody(raw: string | null): {
  displayName: string;
} {
  const body = parseJsonBody(raw);
  return {
    displayName: requiredText(
      body,
      "display_name",
      MEMBER_DISPLAY_NAME_MAX_LENGTH,
    ),
  };
}

/**
 * An email bound of 254 bytes - the maximum length of an address RFC 5321 will
 * carry - and a single `@` with something either side. Deliberately NOT a
 * validity oracle: the address is never sent to, so the only thing this check
 * has to prevent is a value that could not possibly be an address being hashed
 * and stored as if it were one. A stricter pattern would refuse real addresses,
 * and refusing one here is indistinguishable, from outside, from "that address
 * has no account" - which is the exact signal FR-7 forbids.
 */
export const INVITE_EMAIL_MAX_LENGTH = 254;
const INVITE_EMAIL_PATTERN = /^[^\s@]+@[^\s@]+$/;

export function parseCreateInviteBody(raw: string | null): { email: string } {
  const body = parseJsonBody(raw);
  const email = requiredText(body, "email", INVITE_EMAIL_MAX_LENGTH);

  if (!INVITE_EMAIL_PATTERN.test(email)) {
    failUnstated("malformed_request");
  }
  return { email };
}

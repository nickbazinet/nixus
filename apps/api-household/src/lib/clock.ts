/*
 * The one clock of this service.
 *
 * Every timestamp a request writes - `created_at`, `joined_at`, the `EVENT#` sort
 * key, an invite's expiry, the rate-limit day - is derived from ONE reading taken
 * at the start of the request. Calling `Date.now()` at each use site would let a
 * single transaction carry two different "now"s, which is how an `EVENT#` sorts
 * before the membership change it records.
 *
 * A test seam rather than a mocked global: the specs pin exact stored values, and
 * the invite TTL is a 7-day arithmetic the contract fixes.
 */

export interface RequestInstant {
  /** Epoch milliseconds. */
  readonly epochMs: number;
  /** RFC 3339 UTC to the millisecond, which is what every wire timestamp is. */
  readonly iso: string;
  /** `YYYY-MM-DD` UTC, the window the invite-creation counter is bucketed by. */
  readonly utcDay: string;
}

let fixed: number | undefined;

/** Test seam: pins the instant every later `requestInstant()` returns. */
export function setInstantForTesting(epochMs: number | undefined): void {
  fixed = epochMs;
}

export function instantAt(epochMs: number): RequestInstant {
  const iso = new Date(epochMs).toISOString();
  return { epochMs, iso, utcDay: iso.slice(0, 10) };
}

export function requestInstant(): RequestInstant {
  return instantAt(fixed ?? Date.now());
}

/** Epoch SECONDS, which is the only form DynamoDB's TTL honours. */
export function epochSecondsAfterDays(
  instant: RequestInstant,
  days: number,
): number {
  return Math.floor(instant.epochMs / 1000) + days * 24 * 60 * 60;
}

/**
 * Epoch seconds -> the contract's RFC 3339 UTC. The stored number is the single
 * truth; this is the only place it becomes a wire value, so the two cannot drift.
 */
export function isoFromEpochSeconds(seconds: number): string {
  return new Date(seconds * 1000).toISOString();
}

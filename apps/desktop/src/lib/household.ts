import type { TFunction } from "i18next";
import { isHouseholdError, parseAppError } from "@/lib/appError";
import {
  HOUSEHOLD_ERROR_CODES,
  type HouseholdErrorCode,
} from "@nixus/shared";

/**
 * Household copy resolution: one closed map from `AppError::Household`'s code to a locale key
 * (HD-12, 36.2's recorded decision that the FIRST household UI story lands it).
 *
 * `Record<HouseholdErrorCode, string>` rather than a lookup with a default, so adding a code to
 * the shared union is a compile error here until this surface says what it reads like. The
 * `null` case is separate and deliberate: a refusal the closed union cannot name carries NO code
 * (36.2), and telling the user "your plan does not include this" when the truth is "the request
 * never landed" would send them to pay for something they already have.
 */
const MESSAGE_KEYS: Record<HouseholdErrorCode, string> = {
  not_member: "household.errorNotMember",
  already_in_household: "household.errorAlreadyInHousehold",
  household_full: "household.errorHouseholdFull",
  invite_not_found: "household.errorInviteNotFound",
  invite_expired: "household.errorInviteExpired",
  invite_email_mismatch: "household.errorInviteEmailMismatch",
  premium_required: "household.errorPremiumRequired",
  household_read_only: "household.errorReadOnly",
  household_requires_sync: "household.errorRequiresSync",
  household_unsupported_operation: "household.errorUnsupportedOperation",
  rate_limited: "household.errorRateLimited",
};

/** The locale key for one household refusal, or the unnamed-failure key for `null`. */
export function householdMessageKey(code: HouseholdErrorCode | null): string {
  if (code === null) return "household.errorUnavailable";

  return MESSAGE_KEYS[code] ?? "household.errorUnavailable";
}

/** Every key this map can resolve to — what the locale parity test asserts is present. */
export const HOUSEHOLD_MESSAGE_KEYS: readonly string[] = [
  ...HOUSEHOLD_ERROR_CODES.map((code) => MESSAGE_KEYS[code]),
  "household.errorUnavailable",
];

/**
 * The sentence for any failure of a household call. The auth case is its own sentence on purpose:
 * a sign-in that predates the household scope can never be refreshed into one, and "couldn't be
 * reached" would send the user to wait for a service that is up.
 */
export function householdErrorMessage(t: TFunction, error: unknown): string {
  const parsed = parseAppError(error);
  if (isHouseholdError(parsed)) return t(householdMessageKey(parsed.code));
  if (parsed.type === "auth") return t("household.errorSignInAgain");

  return t("household.errorUnavailable");
}

import { describe, expect, it } from "vitest";
import { householdErrorMessage } from "@/lib/household";

const t = ((key: string) => key) as never;

describe("householdErrorMessage", () => {
  it("names a sign-in that predates the household scope, not an unreachable service", () => {
    expect(
      householdErrorMessage(t, {
        type: "auth",
        message: "Sign in again to use a household on this computer.",
        recoverable: true,
      })
    ).toBe("household.errorSignInAgain");
  });

  it("keeps a coded refusal and an unnamed failure apart", () => {
    expect(
      householdErrorMessage(t, {
        type: "household",
        code: "premium_required",
        message: "refused",
        recoverable: false,
      })
    ).toBe("household.errorPremiumRequired");
    expect(householdErrorMessage(t, new Error("boom"))).toBe(
      "household.errorUnavailable"
    );
  });
});

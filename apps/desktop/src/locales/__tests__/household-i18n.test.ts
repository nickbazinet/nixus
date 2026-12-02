import { describe, expect, it } from "vitest";
import enLocale from "../en.json";
import frLocale from "../fr.json";

const en = enLocale as Record<string, string>;
const fr = frLocale as Record<string, string>;

const HOUSEHOLD_PREFIX = "household.";

/**
 * `HouseholdSwitcher.tsx` and `TopBar.tsx` are the consumers of these keys. `t()` on a missing key
 * renders the raw key string rather than failing, so an en-only addition ships silently (NFR-7).
 *
 * Story 36.10 adds the Settings surface's copy under `settings.household*`, which is the other half
 * of the namespace the privacy guard watches; this file owns the shell's.
 */
const REQUIRED_KEYS = [
  "household.switcherLabel",
  "household.switchToMe",
  "household.searchPlaceholder",
  "household.switchFailed",
] as const;

function householdKeys(locale: Record<string, string>): string[] {
  return Object.keys(locale).filter((key) => key.startsWith(HOUSEHOLD_PREFIX));
}

describe("household shell i18n", () => {
  it.each(REQUIRED_KEYS)("defines %s in both locales with a value", (key) => {
    expect(en[key], `${key} missing in en.json`).toBeTruthy();
    expect(fr[key], `${key} missing in fr.json`).toBeTruthy();
  });

  it("has no household key present in one locale but not the other", () => {
    const enKeys = householdKeys(en);
    const frKeys = householdKeys(fr);

    expect(enKeys.length).toBeGreaterThan(0);
    expect(enKeys.filter((key) => !frKeys.includes(key))).toEqual([]);
    expect(frKeys.filter((key) => !enKeys.includes(key))).toEqual([]);
  });

  it("declares every household key it ships", () => {
    // An orphaned key is copy no surface can render, and an undeclared one escapes the assertions
    // above.
    expect(householdKeys(en).sort()).toEqual([...REQUIRED_KEYS].sort());
    expect(householdKeys(fr).sort()).toEqual([...REQUIRED_KEYS].sort());
  });

  it("says which money the search field is searching, in both locales", () => {
    // UX-DR3: the one affordance that looks identical in both scopes has to say which one it is
    // asking about, or a member types a household question into their personal ledger.
    expect(en["household.searchPlaceholder"]).toBe("Search the household or ask AI...");
    expect(fr["household.searchPlaceholder"]).toContain("ménage");
    for (const locale of [en, fr]) {
      expect(locale["household.searchPlaceholder"]).not.toBe(
        locale["topbar.searchPlaceholder"],
      );
    }
  });

  it("labels the switcher's personal side without naming a profile", () => {
    // The option is about whose money is on screen, not about which profile file is open — and it
    // sits beside a household name that can run long, so it stays one word.
    expect(en["household.switchToMe"]).toBe("Me");
    expect(fr["household.switchToMe"]).toBe("Moi");
    for (const locale of [en, fr]) {
      expect(locale["household.switchToMe"].length).toBeLessThanOrEqual(12);
      expect(locale["household.switchToMe"]).not.toMatch(/profil/i);
    }
  });

  it("names the group for a screen reader rather than leaving two bare options", () => {
    // A radio group with no accessible name announces "radio group" and nothing else, which makes
    // the two options a guess.
    for (const locale of [en, fr]) {
      expect(locale["household.switcherLabel"]).toBeTruthy();
      expect(locale["household.switcherLabel"]).not.toBe(locale["household.switchToMe"]);
    }
  });

  it("tells a member a failed swap left them where they were", () => {
    // The hot swap can fail on a dataset that will not open, and the honest reassurance is that
    // nothing moved — a bare "something went wrong" would leave them unsure which ledger they are
    // now looking at.
    expect(en["household.switchFailed"]).toMatch(/still where you were/i);
    expect(fr["household.switchFailed"]).toMatch(/toujours au même endroit/i);
  });

  it("speaks of a household, never of a dataset, in user-facing copy", () => {
    // The naming rule Epic 33 set for profiles, applied to this feature: identifiers may say
    // dataset, copy may not.
    for (const key of REQUIRED_KEYS) {
      expect(en[key], `${key} leaks "dataset" into en copy`).not.toMatch(/dataset/i);
      expect(fr[key], `${key} leaks "dataset" into fr copy`).not.toMatch(/dataset/i);
    }
  });

  it("retires the single-user limitation now that household copy ships", () => {
    // The other half of Story 36.1's guard (`privacy-claims-i18n.test.ts` fails the moment a
    // `household.*` key exists while that claim still stands). Asserted here too, from the side of
    // the story that landed the copy: the sentence now points at the household ledger instead of
    // denying it exists.
    expect(en["settings.aboutLimitSingleUser"]).not.toMatch(/no household sharing/i);
    expect(fr["settings.aboutLimitSingleUser"]).not.toMatch(/pas encore de partage familial/i);
    expect(en["settings.aboutLimitSingleUser"]).toMatch(/household/i);
    expect(fr["settings.aboutLimitSingleUser"]).toMatch(/ménage/i);
  });
});

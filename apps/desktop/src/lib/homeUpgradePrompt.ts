import { useCallback, useEffect, useState } from "react";
import type { HomeComposerAccess } from "@/lib/types";

/**
 * "Don't show again" for the Home upgrade pitch.
 *
 * Deliberately NOT in `PROFILE_SCOPED_STORAGE_KEYS`: the pitch is about the person's Nixus Cloud
 * plan, which belongs to the account rather than to whichever dataset is open, so a profile switch
 * must not bring it back.
 */
export const HOME_AI_UPGRADE_DISMISSED_KEY = "home.aiUpgrade.dismissed";

export function readHomeAiUpgradeDismissed(): boolean {
  try {
    return localStorage.getItem(HOME_AI_UPGRADE_DISMISSED_KEY) === "true";
  } catch {
    return false;
  }
}

function writeHomeAiUpgradeDismissed(dismissed: boolean): void {
  try {
    if (dismissed) localStorage.setItem(HOME_AI_UPGRADE_DISMISSED_KEY, "true");
    else localStorage.removeItem(HOME_AI_UPGRADE_DISMISSED_KEY);
  } catch {
    // No storage: the pitch returns on the next visit, which is the safe direction for an offer.
  }
}

/**
 * Whether the pitch has been waved away, and how to wave it away.
 *
 * The dismissal lasts until the plan changes: hosted `available` is the one state that proves the
 * plan now includes Nixus Cloud AI, so seeing it clears the flag. If the plan later lapses the
 * pitch is allowed to ask again. `available_byo` does not clear it — adding your own key is not
 * an upgrade, and removing that key later should not resurrect an offer the user already declined.
 * Transient states (`unavailable`, `quota_exhausted`…) never clear it either.
 */
export function useHomeAiUpgradeDismissal(access: HomeComposerAccess | undefined) {
  const [dismissed, setDismissed] = useState(readHomeAiUpgradeDismissed);

  useEffect(() => {
    if (access !== "available") return;
    writeHomeAiUpgradeDismissed(false);
    setDismissed(false);
  }, [access]);

  const dismiss = useCallback(() => {
    writeHomeAiUpgradeDismissed(true);
    setDismissed(true);
  }, []);

  return { dismissed, dismiss };
}

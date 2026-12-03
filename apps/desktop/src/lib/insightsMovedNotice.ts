import { useCallback, useState } from "react";
import { INSIGHTS_MOVED_NOTICE_DISMISSED_KEY } from "@/lib/datasetSwitch";

/**
 * The one-time "Insights moved" notice (Insights IG-10). Unlike the Home upgrade pitch it IS
 * profile-scoped: it is about what happened to this profile's own Insights, so
 * `clearProfileScopedState` sweeps it with the other per-profile flags.
 */
export function readInsightsMovedNoticeDismissed(): boolean {
  try {
    return localStorage.getItem(INSIGHTS_MOVED_NOTICE_DISMISSED_KEY) === "true";
  } catch {
    return false;
  }
}

export function useInsightsMovedNotice() {
  const [dismissed, setDismissed] = useState(readInsightsMovedNoticeDismissed);

  const dismiss = useCallback(() => {
    try {
      localStorage.setItem(INSIGHTS_MOVED_NOTICE_DISMISSED_KEY, "true");
    } catch {
      // No storage: the notice returns on the next visit, which is the harmless direction.
    }
    setDismissed(true);
  }, []);

  return { dismissed, dismiss };
}

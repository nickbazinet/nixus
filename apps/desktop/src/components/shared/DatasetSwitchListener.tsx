import { useEffect } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useQueryClient } from "@tanstack/react-query";
import { clearProfileScopedStateInPlace } from "@/lib/datasetSwitch";

// `dataset:switched` is the universal backend-switch boundary: the picker's own
// mutation also clears the cache, but only this event covers every swap, including
// ones the picker never initiated. Duplicate clearing is harmless.
//
// The IN-PLACE sweep, because this listener fires for swaps the user never left a surface for —
// the household switcher's, and a cloud sign-in's — and the shell is mounted through all of them.
// A full `clear()` here would orphan the always-mounted chrome's observers on the previous
// dataset's answer (Story 36.9). The picker keeps the full clear: it navigates to a freshly
// mounted surface, where there is nothing left to orphan.
export function DatasetSwitchListener() {
  const queryClient = useQueryClient();

  useEffect(() => {
    let cleaned = false;
    const unlisteners: UnlistenFn[] = [];

    const setup = async () => {
      const unlisten = await listen("dataset:switched", () => {
        clearProfileScopedStateInPlace(queryClient);
      });

      // StrictMode unmounts and remounts before this promise resolves, so a
      // listener that lands after cleanup must tear itself down instead of
      // leaking a second subscription for the app's lifetime.
      if (cleaned) {
        unlisten();
      } else {
        unlisteners.push(unlisten);
      }
    };

    setup();

    return () => {
      cleaned = true;
      unlisteners.forEach((unlisten) => unlisten());
    };
  }, [queryClient]);

  return null;
}

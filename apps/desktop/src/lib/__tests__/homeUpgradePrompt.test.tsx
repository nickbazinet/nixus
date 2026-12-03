import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  HOME_AI_UPGRADE_DISMISSED_KEY,
  useHomeAiUpgradeDismissal,
} from "@/lib/homeUpgradePrompt";
import { installLocalStorageMock } from "@/test/localStorageMock";
import type { HomeComposerAccess } from "@/lib/types";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

describe("useHomeAiUpgradeDismissal", () => {
  let container: HTMLDivElement;
  let root: Root;
  let latest: ReturnType<typeof useHomeAiUpgradeDismissal>;

  function Probe({ access }: { access: HomeComposerAccess | undefined }) {
    latest = useHomeAiUpgradeDismissal(access);
    return null;
  }

  const mount = (access: HomeComposerAccess | undefined) => {
    act(() => root.render(<Probe access={access} />));
  };

  beforeEach(() => {
    globalThis.IS_REACT_ACT_ENVIRONMENT = true;
    installLocalStorageMock();
    container = document.createElement("div");
    document.body.appendChild(container);
    act(() => {
      root = createRoot(container);
    });
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("starts undismissed and remembers a dismissal across mounts", () => {
    mount("not_premium");
    expect(latest.dismissed).toBe(false);

    act(() => latest.dismiss());
    expect(latest.dismissed).toBe(true);
    expect(localStorage.getItem(HOME_AI_UPGRADE_DISMISSED_KEY)).toBe("true");

    act(() => root.unmount());
    act(() => {
      root = createRoot(container);
    });
    mount("not_premium");
    expect(latest.dismissed).toBe(true);
  });

  /* The dismissal lasts until the plan changes: only hosted `available` proves that. */
  it("clears the dismissal once the plan includes the AI, so a later lapse asks again", () => {
    mount("not_premium");
    act(() => latest.dismiss());

    mount("available");
    expect(latest.dismissed).toBe(false);
    expect(localStorage.getItem(HOME_AI_UPGRADE_DISMISSED_KEY)).toBeNull();

    mount("not_premium");
    expect(latest.dismissed).toBe(false);
  });

  it("keeps the dismissal through states that are not an upgrade", () => {
    mount("not_premium");
    act(() => latest.dismiss());

    for (const access of [
      undefined,
      "available_byo",
      "unavailable",
      "signed_out",
      "quota_exhausted",
    ] satisfies (HomeComposerAccess | undefined)[]) {
      mount(access);
      expect(latest.dismissed, String(access)).toBe(true);
      expect(localStorage.getItem(HOME_AI_UPGRADE_DISMISSED_KEY), String(access)).toBe("true");
    }
  });
});

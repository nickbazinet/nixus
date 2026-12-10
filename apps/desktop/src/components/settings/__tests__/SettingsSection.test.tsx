import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { Cloud } from "lucide-react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { SettingsSection } from "@/components/settings/SettingRow";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const trigger = () => container.querySelector<HTMLButtonElement>('[data-testid="demo-toggle"]');

describe("SettingsSection", () => {
  it("starts folded, keeps its rows mounted, and opens from the heading's own button", () => {
    act(() =>
      root.render(
        <SettingsSection heading="Demo" icon={Cloud} data-testid="demo" collapsible>
          <p data-testid="row">inside</p>
        </SettingsSection>
      )
    );

    expect(trigger()?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector("h2 button")).toBe(trigger());
    expect(container.querySelector('[data-testid="row"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="row"]')?.closest("[hidden]")).not.toBeNull();

    act(() => trigger()?.click());

    expect(trigger()?.getAttribute("aria-expanded")).toBe("true");
    expect(container.querySelector('[data-testid="row"]')?.closest("[hidden]")).toBeNull();
  });

  it("can be driven from outside, so a section can load its content only when opened", () => {
    const seen: boolean[] = [];
    act(() =>
      root.render(
        <SettingsSection
          heading="Demo"
          icon={Cloud}
          data-testid="demo"
          collapsible
          open={false}
          onOpenChange={(next) => seen.push(next)}
        >
          <p>inside</p>
        </SettingsSection>
      )
    );

    act(() => trigger()?.click());

    expect(seen).toEqual([true]);
    expect(trigger()?.getAttribute("aria-expanded")).toBe("false");
  });

  it("is a plain, always-open card unless asked to fold", () => {
    act(() =>
      root.render(
        <SettingsSection heading="Demo" icon={Cloud} data-testid="demo">
          <p data-testid="row">inside</p>
        </SettingsSection>
      )
    );

    expect(container.querySelector("button")).toBeNull();
    expect(container.querySelector("h2")?.textContent).toBe("Demo");
  });
});

import type { ReactNode } from "react";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CapabilityAccess } from "@/lib/capabilityAccess";
import { CapabilityGate } from "../CapabilityGate";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const useCapabilityAccess = vi.fn<(capability: string) => CapabilityAccess>();
vi.mock("@/hooks/useCapabilityAccess", () => ({
  useCapabilityAccess: (capability: string) => useCapabilityAccess(capability),
}));

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  useCapabilityAccess.mockReset();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function renderGate(skeleton?: ReactNode) {
  const fallback = vi.fn((state: string) => <div data-testid="locked">{state}</div>);
  act(() => {
    root.render(
      <CapabilityGate capability="hosted_ai" fallback={fallback} skeleton={skeleton}>
        <div data-testid="content" />
      </CapabilityGate>,
    );
  });
  return fallback;
}

const byId = (id: string) => container.querySelector(`[data-testid="${id}"]`);

describe("CapabilityGate", () => {
  it("renders the children and no fallback when granted", () => {
    useCapabilityAccess.mockReturnValue("granted");
    const fallback = renderGate();
    expect(byId("content")).not.toBeNull();
    expect(byId("locked")).toBeNull();
    expect(fallback).not.toHaveBeenCalled();
    expect(useCapabilityAccess).toHaveBeenCalledWith("hosted_ai");
  });

  it.each(["local_profile", "signed_out", "upgrade", "unverified"] as const)(
    "renders the fallback INSTEAD of the children when %s",
    (state) => {
      useCapabilityAccess.mockReturnValue(state);
      renderGate();
      expect(byId("locked")?.textContent).toBe(state);
      expect(byId("content")).toBeNull();
    },
  );

  it("renders the skeleton, neither children nor fallback, while resolving", () => {
    useCapabilityAccess.mockReturnValue("resolving");
    const fallback = renderGate(<div data-testid="skeleton" />);
    expect(byId("skeleton")).not.toBeNull();
    expect(byId("content")).toBeNull();
    expect(fallback).not.toHaveBeenCalled();
  });

  it("renders nothing while resolving when no skeleton is given", () => {
    useCapabilityAccess.mockReturnValue("resolving");
    renderGate();
    expect(container.innerHTML).toBe("");
  });
});

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { usePremiumEntitlement } from "@/hooks/useAuth";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => {}),
}));
vi.mock("@tanstack/react-router", () => ({ useNavigate: () => vi.fn() }));

let premium: boolean | undefined;

function Harness() {
  premium = usePremiumEntitlement();
  return null;
}

describe("the account's plan in household view", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    globalThis.IS_REACT_ACT_ENVIRONMENT = true;
    premium = undefined;
    container = document.createElement("div");
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    invokeMock.mockReset();
  });

  it("still reads as premium while the shared ledger is the open dataset", async () => {
    invokeMock.mockImplementation((command: string) => {
      switch (command) {
        case "get_active_profile":
          return Promise.resolve({
            dataset_id: "h1",
            kind: { household: { household_id: "9d578c39-220d-45e0-aa60-518d71511f5c" } },
            label: "My Home",
            is_signed_in: true,
          });
        case "get_auth_session":
          return Promise.resolve({ status: "LoggedIn", email: "a@b.c", name: null });
        case "get_cloud_ai_premium":
          return Promise.resolve(true);
        default:
          return Promise.reject(new Error(`Unknown command: ${command}`));
      }
    });

    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    act(() => {
      root.render(
        <QueryClientProvider client={queryClient}>
          <Harness />
        </QueryClientProvider>,
      );
    });

    for (let attempt = 0; attempt < 30 && premium !== true; attempt++) {
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 0));
      });
    }

    expect(premium).toBe(true);
  });
});

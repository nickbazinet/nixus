import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  useAiMemoryStatus,
  useForgetAiMemories,
  useSetAiMemoryEnabled,
} from "@/hooks/useAiMemory";
import { queryKeys } from "@/lib/constants";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

describe("useAiMemory", () => {
  let container: HTMLDivElement;
  let root: Root;
  let queryClient: QueryClient;

  const render = (ui: React.ReactNode) => {
    act(() => {
      root.render(<QueryClientProvider client={queryClient}>{ui}</QueryClientProvider>);
    });
  };

  const settle = async () => {
    const deadline = Date.now() + 2_000;
    do {
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 0));
      });
    } while (
      (queryClient.isFetching() > 0 || queryClient.isMutating() > 0) &&
      Date.now() < deadline
    );
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  };

  beforeEach(() => {
    globalThis.IS_REACT_ACT_ENVIRONMENT = true;
    invokeMock.mockReset();
    queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    container = document.createElement("div");
    document.body.appendChild(container);
    act(() => {
      root = createRoot(container);
    });
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    queryClient.clear();
  });

  it("reads the switch and the count under the shared query key", async () => {
    invokeMock.mockResolvedValue({ enabled: true, count: 12 });
    let hook: ReturnType<typeof useAiMemoryStatus> | undefined;
    function Probe() {
      hook = useAiMemoryStatus();
      return null;
    }

    render(<Probe />);
    await settle();

    expect(invokeMock).toHaveBeenCalledWith("get_ai_memory_status");
    expect(hook?.data).toEqual({ enabled: true, count: 12 });
    expect(queryClient.getQueryData(queryKeys.aiMemoryStatus)).toEqual({ enabled: true, count: 12 });
  });

  it("sends the switch as the one argument and invalidates the status", async () => {
    invokeMock.mockResolvedValue(undefined);
    const invalidate = vi.spyOn(queryClient, "invalidateQueries");
    let set: ReturnType<typeof useSetAiMemoryEnabled> | undefined;
    function Probe() {
      set = useSetAiMemoryEnabled();
      return null;
    }

    render(<Probe />);
    await act(async () => {
      set?.mutate(false);
    });
    await settle();

    expect(invokeMock).toHaveBeenCalledWith("set_ai_memory_enabled", { enabled: false });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: queryKeys.aiMemoryStatus });
  });

  it("forgets everything with no argument and invalidates the status", async () => {
    invokeMock.mockResolvedValue(undefined);
    const invalidate = vi.spyOn(queryClient, "invalidateQueries");
    let forget: ReturnType<typeof useForgetAiMemories> | undefined;
    function Probe() {
      forget = useForgetAiMemories();
      return null;
    }

    render(<Probe />);
    await act(async () => {
      forget?.mutate();
    });
    await settle();

    expect(invokeMock).toHaveBeenCalledWith("forget_all_ai_memories");
    expect(invalidate).toHaveBeenCalledWith({ queryKey: queryKeys.aiMemoryStatus });
  });
});

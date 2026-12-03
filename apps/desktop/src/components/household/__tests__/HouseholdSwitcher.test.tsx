import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HouseholdSwitcher } from "@/components/household/HouseholdSwitcher";
import type { HouseholdStatus } from "@/hooks/useHousehold";
import type { Dataset } from "@/hooks/useDatasets";
import { queryKeys } from "@/lib/constants";
import en from "@/locales/en.json";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const invokeMock = vi.fn();
const toastError = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: async () => () => {},
}));

vi.mock("sonner", () => ({
  toast: { error: (...args: unknown[]) => toastError(...args) },
}));

const EN = en as Record<string, string>;

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string) => EN[key] ?? key,
    i18n: { language: "en" },
  }),
}));

const HOUSEHOLD_DATASET = "hh-ds";
const PERSONAL_DATASET = "cloud-1";

function member(over: Partial<HouseholdStatus> = {}): HouseholdStatus {
  return {
    household_id: "hh-1",
    household_name: "Our home",
    member_status: "active",
    dataset_id: HOUSEHOLD_DATASET,
    read_only: false,
    access: null,
    grace_ends_at: null,
    partner: null,
    eligible: true,
    sync_ready: true,
    departure: null,
    ...over,
  };
}

function syncPayload(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    state: "idle",
    dataset_id: HOUSEHOLD_DATASET,
    enabled: true,
    paused: false,
    last_sync_ms: null,
    error_code: null,
    recoverable: false,
    prompt: null,
    ...over,
  };
}

const REGISTRY: Dataset[] = [
  {
    id: PERSONAL_DATASET,
    label: "me@example.com",
    kind: "cloud-linked",
    cognito_sub: "sub-1",
    linked_from: null,
    household_copy: false,
    is_default: false,
    created_at: "2026-01-02T00:00:00+00:00",
  },
  {
    id: HOUSEHOLD_DATASET,
    label: "Our home",
    kind: { household: { household_id: "hh-1" } },
    cognito_sub: "sub-1",
    linked_from: null,
    household_copy: false,
    is_default: false,
    created_at: "2026-01-03T00:00:00+00:00",
  },
];

interface FakeBackend {
  status: HouseholdStatus | null;
  active: string;
  datasets: Dataset[];
  sync: Record<string, unknown>;
}

describe("HouseholdSwitcher", () => {
  let container: HTMLDivElement;
  let root: Root;
  let queryClient: QueryClient;
  let backend: FakeBackend;

  beforeEach(() => {
    globalThis.IS_REACT_ACT_ENVIRONMENT = true;
    invokeMock.mockReset();
    toastError.mockReset();
    backend = {
      status: member(),
      active: PERSONAL_DATASET,
      datasets: REGISTRY,
      sync: syncPayload({ state: "unlinked", dataset_id: PERSONAL_DATASET, enabled: false }),
    };
    // A fake backend rather than per-test cache seeding: the switch really does sweep the cache,
    // so every entry the control reads is re-fetched mid-interaction and a stubbed `undefined`
    // would make the second half of a keyboard sequence untestable.
    invokeMock.mockImplementation((command: string, args?: Record<string, unknown>) => {
      switch (command) {
        case "household_status":
          return Promise.resolve(backend.status);
        case "list_datasets":
          return Promise.resolve(backend.datasets);
        case "get_active_dataset_id":
          return Promise.resolve(backend.active);
        case "get_active_profile":
          return Promise.resolve({
            dataset_id: backend.active,
            kind:
              backend.active === HOUSEHOLD_DATASET
                ? { household: { household_id: "hh-1" } }
                : "cloud-linked",
            label: "me@example.com",
            is_signed_in: true,
          });
        case "sync_status":
          return Promise.resolve(backend.sync);
        case "get_user_avatar":
          return Promise.resolve(null);
        case "select_dataset":
          backend.active = String(args?.dataset_id);
          return Promise.resolve(null);
        case "mark_picker_passed":
          return Promise.resolve(null);
        default:
          return Promise.resolve(null);
      }
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
    });
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    queryClient.clear();
  });

  const tick = async () => {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  };

  const settle = async () => {
    const deadline = Date.now() + 2_000;
    // TWO consecutive idle passes, not one: every query this control reads is gated on another's
    // answer (status -> registry -> active id), and a dependent query only STARTS on the pass
    // after its gate resolved — so a single idle observation is a false settling point and the
    // surface is asserted mid-chain. That is the flake recorded against this file in 37.3.
    let idlePasses = 0;
    while (idlePasses < 2 && Date.now() < deadline) {
      await tick();
      idlePasses =
        queryClient.isFetching() > 0 || queryClient.isMutating() > 0
          ? 0
          : idlePasses + 1;
    }
    await tick();
  };

  const mount = async (node: React.ReactNode = <HouseholdSwitcher />) => {
    act(() => {
      root.render(<QueryClientProvider client={queryClient}>{node}</QueryClientProvider>);
    });
    await settle();
  };

  /** Re-reads what the backend now says, the way the `household:status` listener would. */
  const reread = async () => {
    await act(async () => {
      await queryClient.invalidateQueries();
    });
    await settle();
  };

  const at = (testId: string) =>
    container.querySelector<HTMLElement>(`[data-testid="${testId}"]`);

  const press = async (element: HTMLElement, key: string) => {
    await act(async () => {
      element.dispatchEvent(
        new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })
      );
    });
    await settle();
  };

  const selections = () =>
    invokeMock.mock.calls.filter((call) => call[0] === "select_dataset");

  it("renders nothing for someone who is in no household", async () => {
    backend.status = {
      household_id: null,
      household_name: null,
      member_status: null,
      dataset_id: null,
      read_only: false,
      access: null,
      grace_ends_at: null,
      partner: null,
      eligible: false,
      sync_ready: false,
      departure: null,
    };

    await mount();

    // FR-35: no switcher at all, never a disabled one — and the registry is not even read.
    expect(at("household-switcher")).toBeNull();
    expect(invokeMock.mock.calls.map((call) => call[0])).not.toContain("list_datasets");
  });

  it("renders nothing for a removed member (HD-10)", async () => {
    backend.status = member({ member_status: "removed" });

    await mount();

    expect(at("household-switcher")).toBeNull();
  });

  it("renders nothing when household_status cannot be read", async () => {
    // Every Playwright spec with no Tauri mock is in exactly this state, and the shell must still
    // render: an always-mounted control may not have an error state.
    invokeMock.mockRejectedValue({ type: "Internal", message: "ipc gone" });

    await mount();

    expect(at("household-switcher")).toBeNull();
  });

  it("is a radio group naming both sides, with the open ledger checked", async () => {

    await mount();

    const group = at("household-switcher");
    expect(group?.getAttribute("role")).toBe("radiogroup");
    expect(group?.getAttribute("aria-label")).toBe(EN["household.switcherLabel"]);

    const me = at("household-switcher-me");
    const household = at("household-switcher-household");
    expect(me?.getAttribute("role")).toBe("radio");
    expect(me?.textContent).toContain("Me");
    expect(household?.textContent).toContain("Our home");

    expect(me?.getAttribute("aria-checked")).toBe("true");
    expect(household?.getAttribute("aria-checked")).toBe("false");
    // Roving tab index: the group is ONE tab stop and it is the checked option that takes focus.
    expect(me?.tabIndex).toBe(0);
    expect(household?.tabIndex).toBe(-1);
  });

  // tokens.css rule 4: depth is the `--bg` -> `--card` tonal step plus a 1px `--line` hairline, and
  // `--shadow-float` has exactly four consumers — a pill in a track is not one of them.
  it("gives the checked pill its depth from tokens, not a raw shadow", async () => {
    await mount();

    const me = at("household-switcher-me");
    expect(me?.className).toContain("bg-card");
    expect(me?.className).toContain("border-line");
    expect(me?.className).not.toContain("shadow-[");
    expect(at("household-switcher-household")?.className).not.toContain("shadow-[");
  });

  it("opens the household dataset through the one hot-swap path", async () => {
    await mount();

    await act(async () => {
      at("household-switcher-household")?.click();
    });
    await settle();

    // AD-6: `select_dataset` then `mark_picker_passed`, the picker's own order — not a second path.
    expect(invokeMock.mock.calls).toEqual(
      expect.arrayContaining([
        ["select_dataset", { dataset_id: HOUSEHOLD_DATASET }],
        ["mark_picker_passed"],
      ])
    );
    // The control stays on screen through the swap and now reads the household as checked.
    expect(at("household-switcher-household")?.getAttribute("aria-checked")).toBe("true");
    expect(at("household-switcher-me")?.getAttribute("aria-checked")).toBe("false");
  });

  it("swaps back to Me from household view", async () => {
    backend.active = HOUSEHOLD_DATASET;
    await mount();

    expect(at("household-switcher-household")?.getAttribute("aria-checked")).toBe("true");

    await act(async () => {
      at("household-switcher-me")?.click();
    });
    await settle();

    expect(selections()).toEqual([["select_dataset", { dataset_id: PERSONAL_DATASET }]]);
    expect(at("household-switcher-me")?.getAttribute("aria-checked")).toBe("true");
  });

  it("removes every household-sensitive cache entry rather than invalidating it", async () => {
    queryClient.setQueryData(queryKeys.accounts, [{ id: 1 }]);
    queryClient.setQueryData(queryKeys.netWorthCurrent, { total_cents: 1 });
    queryClient.setQueryData(queryKeys.budgetGroups, [{ id: 2 }]);
    await mount();

    await act(async () => {
      at("household-switcher-household")?.click();
    });
    await settle();

    // Removed, not invalidated: an invalidated entry keeps being SERVED while it refetches, so the
    // personal balances would render for a frame inside the household view.
    for (const key of [queryKeys.accounts, queryKeys.netWorthCurrent, queryKeys.budgetGroups]) {
      expect(queryClient.getQueryState(key)).toBeUndefined();
    }
    // The three facts about the COMPUTER survive the sweep — they are not readings of the dataset
    // that just closed — and that is what keeps the control alive mid-interaction and lets the
    // shell re-render onto the ledger that is now open.
    expect(queryClient.getQueryData(queryKeys.household.status)).toEqual(member());
    expect(queryClient.getQueryData(queryKeys.datasets)).toEqual(REGISTRY);
    expect(queryClient.getQueryData(queryKeys.activeDatasetId)).toBe(HOUSEHOLD_DATASET);
  });

  it("moves and selects with the arrow keys, Home and End", async () => {
    await mount();

    await press(at("household-switcher-me")!, "ArrowRight");
    expect(selections()).toEqual([["select_dataset", { dataset_id: HOUSEHOLD_DATASET }]]);
    expect(document.activeElement).toBe(at("household-switcher-household"));
    expect(at("household-switcher-household")?.getAttribute("aria-checked")).toBe("true");

    await press(at("household-switcher-household")!, "ArrowLeft");
    expect(selections()).toEqual([
      ["select_dataset", { dataset_id: HOUSEHOLD_DATASET }],
      ["select_dataset", { dataset_id: PERSONAL_DATASET }],
    ]);
    expect(document.activeElement).toBe(at("household-switcher-me"));

    await press(at("household-switcher-me")!, "End");
    expect(selections()).toHaveLength(3);
    await press(at("household-switcher-household")!, "Home");
    expect(selections()).toHaveLength(4);
  });

  it("asks for nothing when the option already selected is chosen again", async () => {
    await mount();

    await act(async () => {
      at("household-switcher-me")?.click();
    });
    await settle();
    await press(at("household-switcher-me")!, " ");

    expect(selections()).toEqual([]);
  });

  it("shows the green dot only while the household's own sync is running", async () => {
    backend.active = HOUSEHOLD_DATASET;
    backend.sync = syncPayload({ state: "syncing" });
    await mount();

    expect(at("household-switcher-sync-dot")).not.toBeNull();

    backend.active = PERSONAL_DATASET;
    await reread();

    // Personal side: the status now describes the personal dataset, so the dot is gone.
    expect(at("household-switcher-sync-dot")).toBeNull();
  });

  it("leaves Me unselectable rather than opening a guessed profile", async () => {
    // No cloud-linked entry for the member's own subject: the registry cannot say which dataset is
    // theirs, and opening the wrong one would show them somebody else's ledger.
    backend.active = HOUSEHOLD_DATASET;
    backend.datasets = [REGISTRY[1]];
    await mount();

    const me = at("household-switcher-me") as HTMLButtonElement;
    expect(me.disabled).toBe(true);

    await act(async () => {
      me.click();
    });
    await settle();

    expect(selections()).toEqual([]);
  });

  it("reports a failed swap instead of leaving a dead control", async () => {
    await mount();
    invokeMock.mockRejectedValue({ type: "Validation", message: "nope" });

    await act(async () => {
      at("household-switcher-household")?.click();
    });
    await settle();

    expect(toastError).toHaveBeenCalledWith(EN["household.switchFailed"]);
    expect(at("household-switcher-me")?.getAttribute("aria-checked")).toBe("true");
  });

  /* The second header face is GONE: the account menu beside this control already shows the
   * member's own picture, and a monogram of the household's initials next to it only repeated the
   * name this switcher says in words. Pinned so it is not reintroduced. */
  it("draws no second header face of its own", async () => {
    backend.active = HOUSEHOLD_DATASET;
    await mount();

    expect(at("household-switcher-household")?.getAttribute("aria-checked")).toBe("true");
    expect(at("household-header-avatar")).toBeNull();
  });
});

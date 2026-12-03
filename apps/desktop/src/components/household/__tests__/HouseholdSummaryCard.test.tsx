import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HouseholdSummaryCard } from "@/components/household/HouseholdSummaryCard";
import { ValuesVisibilityProvider } from "@/contexts/ValuesVisibilityContext";
import type { HouseholdStatus } from "@/hooks/useHousehold";
import type { Dataset } from "@/hooks/useDatasets";
import type { HouseholdSummaryAnswer } from "@/hooks/useHouseholdSummary";
import en from "@/locales/en.json";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: async () => () => {},
}));

const EN = en as Record<string, string>;

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, vars?: Record<string, string>) =>
      (EN[key] ?? key).replace(
        /\{\{(\w+)\}\}/g,
        (_match: string, name: string) => vars?.[name] ?? "",
      ),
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
    partner: { display_name: "Émilie", status: "active", grace_ends_at: null },
    eligible: true,
    sync_ready: true,
    departure: null,
    ...over,
  };
}

function cached(over: Partial<HouseholdSummaryAnswer> = {}): HouseholdSummaryAnswer {
  return {
    household_id: "hh-1",
    household_name: "Our home",
    net_worth_cents: 50_296_277,
    budget_left_cents: 256_564,
    as_of: new Date().toISOString(),
    partner_changed: false,
    partner_name: "Émilie",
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

describe("HouseholdSummaryCard (story 38.5)", () => {
  let container: HTMLDivElement;
  let root: Root;
  let client: QueryClient;
  let backend: {
    status: HouseholdStatus | null;
    active: string;
    summary: HouseholdSummaryAnswer | null;
  };

  beforeEach(() => {
    globalThis.IS_REACT_ACT_ENVIRONMENT = true;
    invokeMock.mockReset();
    backend = { status: member(), active: PERSONAL_DATASET, summary: cached() };

    invokeMock.mockImplementation((command: string, args?: Record<string, unknown>) => {
      switch (command) {
        case "household_status":
          return Promise.resolve(backend.status);
        case "household_summary":
          return Promise.resolve(backend.summary);
        case "list_datasets":
          return Promise.resolve(REGISTRY);
        case "get_active_dataset_id":
          return Promise.resolve(backend.active);
        case "get_active_profile":
          return Promise.resolve({
            dataset_id: backend.active,
            kind: "cloud-linked",
            label: "me@example.com",
            is_signed_in: true,
          });
        case "sync_status":
          return Promise.resolve({
            state: "idle",
            dataset_id: PERSONAL_DATASET,
            enabled: true,
            paused: false,
            last_sync_ms: null,
            error_code: null,
            recoverable: false,
            prompt: null,
          });
        case "get_user_avatar":
          return Promise.resolve(null);
        case "household_cache_summary":
          return Promise.resolve(true);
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
    client = new QueryClient({
      defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
    });
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    client.clear();
  });

  const tick = async () => {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  };

  async function mount() {
    act(() => {
      root.render(
        <QueryClientProvider client={client}>
          <ValuesVisibilityProvider>
            <HouseholdSummaryCard />
          </ValuesVisibilityProvider>
        </QueryClientProvider>,
      );
    });

    // Every query this card reads is gated on another's answer (status -> summary, registry ->
    // active id), and a dependent query only STARTS on the pass after its gate resolved — so one
    // idle observation is a false settling point (36.10's recorded flake).
    const deadline = Date.now() + 2_000;
    for (let pass = 0; pass < 3; pass += 1) {
      do {
        await tick();
      } while (client.isFetching() > 0 && Date.now() < deadline);
      await tick();
    }
  }

  const card = () =>
    container.querySelector<HTMLElement>('[data-testid="household-summary-card"]');
  const text = (testid: string) =>
    container.querySelector<HTMLElement>(`[data-testid="${testid}"]`)?.textContent ?? "";

  it("shows the cached figures, both faces and the time they were taken", async () => {
    await mount();

    expect(card()).not.toBeNull();
    expect(card()?.textContent).toContain("Our home");
    expect(text("household-summary-net-worth")).toBe("$502,962.77");
    expect(text("household-summary-budget-left")).toBe("$2,565.64");
    expect(text("household-summary-subline")).toContain("As of");
    // Mockup `07-p-today`'s cluster is two people, not one.
    expect(
      container.querySelector('[data-testid="household-summary-avatar-me"]'),
    ).not.toBeNull();
    expect(
      container.querySelector('[data-testid="household-summary-avatar-partner"]')
        ?.textContent,
    ).toContain("É");
    expect(text("household-summary-open")).toContain("Open Our home");
  });

  it("adds the partner's line when a head has been seen since the cache", async () => {
    backend.summary = cached({ partner_changed: true });
    await mount();

    expect(text("household-summary-subline")).toContain(
      "Émilie made changes since then",
    );
  });

  it("asks a member who has never opened the household to open it, with no figures", async () => {
    backend.summary = null;
    await mount();

    expect(card()).not.toBeNull();
    expect(text("household-summary-subline")).toBe(
      "Open Our home to see your shared numbers",
    );
    expect(
      container.querySelector('[data-testid="household-summary-net-worth"]'),
    ).toBeNull();
    expect(
      container.querySelector('[data-testid="household-summary-budget-left"]'),
    ).toBeNull();
  });

  it("renders nothing for someone who is not a member, and nothing in household view", async () => {
    backend.status = null;
    await mount();
    expect(card()).toBeNull();
    expect(invokeMock).not.toHaveBeenCalledWith("household_summary");

    act(() => root.unmount());
    root = createRoot(container);
    backend.status = member();
    backend.active = HOUSEHOLD_DATASET;
    await mount();
    expect(card()).toBeNull();
  });

  // The card is mounted on every personal Today, so the profile and avatar reads it needs for the
  // member's own face may not happen until the card is actually on screen (D11): a non-member's
  // Today would otherwise pay for an avatar nothing renders.
  it("costs a non-member no profile or avatar read", async () => {
    backend.status = null;
    await mount();

    const commands = invokeMock.mock.calls.map(([command]) => command);
    expect(commands).not.toContain("get_user_avatar");
    expect(commands).not.toContain("get_user_profile");
    expect(commands).not.toContain("get_active_profile");
  });

  it("reads the member's own avatar once the card is visible", async () => {
    await mount();

    expect(card()).not.toBeNull();
    expect(invokeMock.mock.calls.map(([command]) => command)).toContain(
      "get_user_avatar",
    );
  });

  // tokens.css: product code states a type token, never a raw Tailwind size.
  it("labels the two figures with the caption token", async () => {
    await mount();

    const labels = [...(card()?.querySelectorAll("p") ?? [])].map(
      (node) => node.className,
    );
    expect(labels.some((name) => name.includes("text-caption"))).toBe(true);
    expect(labels.some((name) => name.includes("text-xs"))).toBe(false);
  });

  it("opens the household from the card's primary action", async () => {
    await mount();

    act(() => {
      container
        .querySelector<HTMLButtonElement>('[data-testid="household-summary-open"]')
        ?.click();
    });
    await tick();

    expect(invokeMock).toHaveBeenCalledWith("select_dataset", {
      dataset_id: HOUSEHOLD_DATASET,
    });
  });
});

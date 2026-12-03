import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HouseholdGraceBanner } from "@/components/household/HouseholdGraceBanner";
import { ViewOnlyGate } from "@/components/household/ViewOnlyGate";
import { InlineEditMoney } from "@/components/shared/InlineEdit";
import { ValuesVisibilityProvider } from "@/contexts/ValuesVisibilityContext";
import { installLocalStorageMock } from "@/test/localStorageMock";
import type { HouseholdStatus } from "@/hooks/useHousehold";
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

vi.mock("sonner", () => ({
  toast: { error: () => {}, success: () => {} },
}));

const EN = en as Record<string, string>;

function translate(key: string, vars?: Record<string, unknown>): string {
  const template = EN[key] ?? key;
  if (vars === undefined) return template;

  return template.replace(/\{\{(\w+)\}\}/g, (_match, name: string) =>
    String(vars[name] ?? "")
  );
}

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, vars?: Record<string, unknown>) => translate(key, vars),
    i18n: { language: "en" },
  }),
}));

const HOUSEHOLD_DATASET = "hh-ds";

function status(over: Partial<HouseholdStatus> = {}): HouseholdStatus {
  return {
    household_id: "hh-1",
    household_name: "Our home",
    member_status: "active",
    dataset_id: HOUSEHOLD_DATASET,
    read_only: false,
    access: "read_write",
    grace_ends_at: null,
    partner: null,
    eligible: true,
    sync_ready: true,
    departure: null,
    ...over,
  };
}

/** The lapsed member: `/credentials` brokered a read-only session and `/me` says `grace`. */
const LAPSED = status({
  member_status: "grace",
  read_only: true,
  access: "read_only",
  grace_ends_at: "2026-12-08T00:00:00Z",
});

/** The partner of a lapsed member: their own access is untouched. */
const PARTNER_OF_LAPSED = status({
  partner: {
    display_name: "Émilie",
    status: "grace",
    grace_ends_at: "2026-12-08T00:00:00Z",
  },
});

describe("read-only grace experience (37.6)", () => {
  let container: HTMLDivElement;
  let root: Root;
  let queryClient: QueryClient;
  let backendStatus: HouseholdStatus;

  beforeEach(() => {
    globalThis.IS_REACT_ACT_ENVIRONMENT = true;
    invokeMock.mockReset();
    installLocalStorageMock();
    backendStatus = status();

    invokeMock.mockImplementation((command: string) => {
      switch (command) {
        case "household_status":
        case "household_recheck_access":
          return Promise.resolve(backendStatus);
        case "get_active_dataset_id":
          return Promise.resolve(HOUSEHOLD_DATASET);
        case "list_datasets":
          return Promise.resolve([
            { id: HOUSEHOLD_DATASET, label: "Our home", kind: "Household" },
            { id: "me-ds", label: "Me", kind: "CloudLinked" },
          ]);
        default:
          return Promise.resolve(null);
      }
    });

    queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false, gcTime: 0 } },
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    queryClient.clear();
  });

  const settle = async () => {
    for (let i = 0; i < 6; i += 1) {
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 0));
      });
    }
  };

  const render = async (node: React.ReactNode) => {
    await act(async () => {
      root.render(
        <QueryClientProvider client={queryClient}>
          <ValuesVisibilityProvider>{node}</ValuesVisibilityProvider>
        </QueryClientProvider>
      );
    });
    await settle();
  };

  const find = (testId: string) =>
    document.querySelector<HTMLElement>(`[data-testid="${testId}"]`);

  /**
   * AC 1 (mockup `17-grace-lapsed`): the caution banner, the exact end date, `Renew plan` as the
   * primary and `What happens?`, announced as a status and not as an alarm.
   */
  it("shows the lapsed member the end date, Renew plan and What happens?", async () => {
    backendStatus = LAPSED;
    await render(<HouseholdGraceBanner />);

    const banner = find("household-grace-banner");
    expect(banner).not.toBeNull();
    expect(banner?.getAttribute("role")).toBe("status");
    expect(banner?.textContent).toContain("Dec 8");
    expect(banner?.textContent).toContain("Our home");
    // Mockup `17-grace-lapsed` emphasises the fact and the deadline: the lead is its own element
    // and the date is bolded INSIDE the sentence, so neither can be lost to a translation that
    // reorders the clause.
    expect(find("household-grace-lead")?.textContent).toBe(
      EN["household.graceLapsedLead"]
    );
    expect(find("household-grace-date")?.textContent).toBe("Dec 8");
    expect(find("household-grace-date")?.tagName).toBe("STRONG");
    expect(find("household-grace-renew")?.textContent).toBe(
      EN["household.graceRenew"]
    );
    expect(find("household-grace-explain")?.textContent).toBe(
      EN["household.graceWhatHappens"]
    );
    // The lapsed member's own banner is never the partner's reassurance.
    expect(find("household-grace-partner-banner")).toBeNull();
  });

  /** AC 1: `Renew plan` opens the existing billing link-out and nothing else. */
  it("renews through the Stripe-hosted portal the rest of the app already uses", async () => {
    backendStatus = LAPSED;
    await render(<HouseholdGraceBanner />);

    await act(async () => {
      find("household-grace-renew")?.click();
    });
    await settle();

    expect(invokeMock.mock.calls.map(([command]) => command)).toContain(
      "open_billing_portal"
    );
  });

  /** AC 1: `What happens?` explains the end of the week, including the private copy. */
  it("explains what happens when the week ends", async () => {
    backendStatus = LAPSED;
    await render(<HouseholdGraceBanner />);

    await act(async () => {
      find("household-grace-explain")?.click();
    });
    await settle();

    const explainer = find("household-grace-explainer");
    expect(explainer).not.toBeNull();
    expect(explainer?.textContent).toContain("private profile");
  });

  /**
   * AC 2 (mockup `18-grace-partner`): the glass info banner, dismissible, naming the partner and
   * the date — and never WHY the plan ended.
   */
  it("tells the partner without disclosing why the plan ended, and can be dismissed", async () => {
    backendStatus = PARTNER_OF_LAPSED;
    await render(<HouseholdGraceBanner />);

    const banner = find("household-grace-partner-banner");
    expect(banner).not.toBeNull();
    expect(banner?.getAttribute("role")).toBe("status");
    expect(banner?.textContent).toContain("Émilie");
    expect(banner?.textContent).toContain("Dec 8");
    expect(banner?.textContent).toContain("Nothing changes for you");
    for (const disclosure of ["cancel", "card", "payment", "declin"]) {
      expect(banner?.textContent?.toLowerCase()).not.toContain(disclosure);
    }
    // The partner is not read-only, so nothing about their own ledger changed.
    expect(find("household-grace-banner")).toBeNull();

    await act(async () => {
      find("household-grace-partner-dismiss")?.click();
    });
    await settle();

    expect(find("household-grace-partner-banner")).toBeNull();
  });

  /** AC 3: when the next `/credentials` answers `read_write` the banner goes, with no restart. */
  it("drops the banner as soon as a re-check reports read_write again", async () => {
    backendStatus = LAPSED;
    await render(<HouseholdGraceBanner />);
    expect(find("household-grace-banner")).not.toBeNull();

    // What the renewed member's `household_recheck_access` answers: the engine re-brokered and
    // recorded `read_write`, so the dataset is writable again.
    backendStatus = status();
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await settle();

    expect(find("household-grace-banner")).toBeNull();
    expect(invokeMock.mock.calls.map(([command]) => command)).toContain(
      "household_recheck_access"
    );
  });

  /** AC 3's other half: a writable household spends no request on the re-check. */
  it("never re-checks access while the household is writable", async () => {
    backendStatus = status();
    await render(<HouseholdGraceBanner />);

    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await settle();

    expect(invokeMock.mock.calls.map(([command]) => command)).not.toContain(
      "household_recheck_access"
    );
  });

  /** AC 1: every write affordance renders disabled, with a lock and the reason as text. */
  it("locks a write affordance with the reason while the ledger is read-only", async () => {
    backendStatus = LAPSED;
    await render(
      <ViewOnlyGate>
        <button type="button" data-testid="gated-action">
          Add transactions
        </button>
      </ViewOnlyGate>
    );

    const gate = find("view-only-gate");
    expect(gate).not.toBeNull();
    expect(gate?.getAttribute("aria-disabled")).toBe("true");
    expect(gate?.getAttribute("title")).toBe(EN["household.viewOnlyTooltip"]);
    expect(gate?.querySelector("svg")).not.toBeNull();
    // The control is still readable — disabled, not hidden (mockup `17-grace-lapsed`).
    expect(find("gated-action")).not.toBeNull();
    expect(find("gated-action")?.closest("[inert]")).not.toBeNull();
  });

  /** The same gate is a no-op for a writable household: no wrapper, no lock, no tooltip. */
  it("leaves a writable household's affordances exactly as they were", async () => {
    backendStatus = status();
    await render(
      <ViewOnlyGate>
        <button type="button" data-testid="gated-action">
          Add transactions
        </button>
      </ViewOnlyGate>
    );

    expect(find("view-only-gate")).toBeNull();
    expect(find("gated-action")).not.toBeNull();
  });

  /** AC 1: a budget edit is one of the affordances — the inline editors are gated at the source. */
  it("replaces an inline money edit with the locked value in a read-only household", async () => {
    backendStatus = LAPSED;
    const onSave = vi.fn();
    await render(
      <InlineEditMoney value={125_000} onSave={onSave} data-testid="target" />
    );

    expect(find("target")).toBeNull();
    const locked = find("target-locked");
    expect(locked).not.toBeNull();
    expect(locked?.getAttribute("title")).toBe(EN["household.viewOnlyTooltip"]);

    await act(async () => {
      locked?.click();
    });
    await settle();

    expect(find("target-input")).toBeNull();
    expect(onSave).not.toHaveBeenCalled();
  });
});

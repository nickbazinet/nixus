import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HouseholdMe } from "@nixus/shared";
import { InviteReceivedCallout } from "@/components/household/InviteReceivedCallout";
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

vi.mock("sonner", () => ({ toast: { error: () => {} } }));

vi.mock("@/lib/billing", () => ({
  ADVANCE_PLAN_LOOKUP_KEY: "advance",
  billingMessageKey: () => "billing.errorUnavailable",
  useOpenBillingCheckout: () => ({
    isPending: false,
    error: null,
    mutate: () => {},
  }),
}));

const EN = en as Record<string, string>;

function translate(key: string, vars?: Record<string, unknown>): string {
  const template = EN[key] ?? key;
  if (vars === undefined) return template;

  return template.replace(/\{\{(\w+)\}\}/g, (_m, name: string) =>
    String(vars[name] ?? "")
  );
}

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, vars?: Record<string, unknown>) => translate(key, vars),
    i18n: { language: "en" },
  }),
}));

function status(over: Partial<HouseholdStatus> = {}): HouseholdStatus {
  return {
    household_id: null,
    household_name: null,
    member_status: null,
    dataset_id: null,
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

const INVITE: HouseholdMe["pending_invites"][number] = {
  invite_id: "inv-1",
  household_id: "hh-1",
  household_name: "Our home",
  inviter_display_name: "Nicolas",
  email: null,
  created_at: "2026-12-02T10:00:00Z",
  expires_at: "2026-12-09T10:00:00Z",
};

describe("the invitation waiting on Today", () => {
  let container: HTMLDivElement;
  let root: Root;
  let queryClient: QueryClient;
  let backend: { status: HouseholdStatus; me: HouseholdMe };

  beforeEach(() => {
    globalThis.IS_REACT_ACT_ENVIRONMENT = true;
    invokeMock.mockReset();
    backend = {
      status: status(),
      me: { membership: null, pending_invites: [INVITE] },
    };

    invokeMock.mockImplementation((command: string) => {
      switch (command) {
        case "household_status":
          return Promise.resolve(backend.status);
        case "household_me":
          return Promise.resolve(backend.me);
        case "get_active_profile":
          return Promise.resolve({
            dataset_id: "cloud-1",
            kind: "cloud-linked",
            label: "emilie@example.com",
            is_signed_in: true,
          });
        case "get_user_profile":
          return Promise.resolve({
            source_key: "sub-2",
            first_name: "Émilie",
            last_name: null,
            birth_date: null,
            income_bracket: null,
            income_bracket_currency: null,
            country_code: null,
            subdivision_code: null,
            created_at: "2026-01-01T00:00:00Z",
            updated_at: "2026-01-01T00:00:00Z",
          });
        case "household_accept":
        case "household_decline":
          return Promise.resolve(backend.status);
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

  const render = async () => {
    await act(async () => {
      root.render(
        <QueryClientProvider client={queryClient}>
          <InviteReceivedCallout />
        </QueryClientProvider>
      );
    });
    await settle();
  };

  const onDocument = (testId: string) =>
    document.querySelector<HTMLElement>(`[data-testid="${testId}"]`);

  const click = async (testId: string) => {
    const element = onDocument(testId);
    expect(element, `${testId} is present`).not.toBeNull();
    await act(async () => {
      element?.click();
    });
    await settle();
  };

  /** AC: an invitee opening Today sees the callout with Review / Decline. */
  it("tells an invitee who invited them, with Review and Decline", async () => {
    await render();

    const callout = onDocument("household-invite-callout");
    expect(callout?.textContent).toContain("Nicolas invited you to Our home");
    expect(onDocument("household-review-invite")).not.toBeNull();
    expect(onDocument("household-decline-invite")).not.toBeNull();
  });

  it("renders nothing for a member, and asks the service nothing", async () => {
    backend.status = status({
      household_id: "hh-1",
      household_name: "Our home",
      member_status: "active",
      dataset_id: "hh-ds",
    });
    backend.me = { membership: null, pending_invites: [] };
    await render();

    expect(onDocument("household-invite-callout")).toBeNull();
    expect(invokeMock).not.toHaveBeenCalledWith("household_me");
  });

  it("renders nothing when there is no invitation waiting", async () => {
    backend.me = { membership: null, pending_invites: [] };
    await render();

    expect(onDocument("household-invite-callout")).toBeNull();
  });

  // The callout is mounted on every Today, so the name that only prefills the join dialog may not
  // be read until there is an invitation to join (D11).
  it("reads no profile document while no invitation is waiting", async () => {
    backend.me = { membership: null, pending_invites: [] };
    await render();

    expect(invokeMock).not.toHaveBeenCalledWith(
      "get_user_profile",
      expect.anything()
    );
  });

  /** AC: Review opens the Join dialog with the three facts, the name field and the checklist. */
  it("opens a Join dialog stating the three facts, with a live checklist", async () => {
    await render();
    await click("household-review-invite");

    expect(onDocument("household-join-dialog")?.textContent).toContain(
      "Join Our home?"
    );
    for (const fact of ["share", "private", "leave"]) {
      expect(onDocument(`household-join-fact-${fact}`)).not.toBeNull();
    }
    expect(
      (onDocument("household-join-name-input") as HTMLInputElement | null)?.value
    ).toBe("Émilie");
    // An eligible invitee sees only the standing note: met requirements are not listed.
    expect(onDocument("household-join-eligibility-plan")).toBeNull();
    expect(onDocument("household-join-eligibility-sync")).toBeNull();
  });

  it("joins with the typed name through the accept command", async () => {
    await render();
    await click("household-review-invite");
    await click("household-join-submit");

    expect(invokeMock).toHaveBeenCalledWith("household_accept", {
      invite_id: "inv-1",
      display_name: "Émilie",
    });
  });

  /** AC: ineligible → the primary button becomes `See plans`. */
  it("offers See plans instead of Join when the plan does not include it", async () => {
    backend.status = status({ eligible: false });
    await render();
    await click("household-review-invite");

    expect(onDocument("household-join-eligibility-plan")?.dataset.met).toBe(
      "false"
    );
    expect(onDocument("household-join-submit")).toBeNull();
    expect(onDocument("household-join-see-plans")).not.toBeNull();
    // Refusing an invitation must never depend on a plan.
    expect(onDocument("household-join-decline")).not.toBeNull();
  });

  it("declines straight from the callout", async () => {
    await render();
    await click("household-decline-invite");

    expect(invokeMock).toHaveBeenCalledWith("household_decline", {
      invite_id: "inv-1",
    });
  });
});

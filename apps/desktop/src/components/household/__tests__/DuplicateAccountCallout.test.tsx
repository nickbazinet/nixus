import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DuplicateAccountCallout } from "@/components/household/DuplicateAccountCallout";
import type { HouseholdStatus } from "@/hooks/useHousehold";
import type { DuplicateState } from "@/hooks/useHouseholdDuplicates";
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

function member(): HouseholdStatus {
  return {
    household_id: "hh-1",
    household_name: "Our home",
    member_status: "active",
    dataset_id: HOUSEHOLD_DATASET,
    read_only: false,
    access: null,
    grace_ends_at: null,
    partner: { display_name: "Nicolas", status: "active", grace_ends_at: null },
    eligible: true,
    sync_ready: true,
    departure: null,
  };
}

function prompt(): DuplicateState["prompts"][number] {
  return {
    household_account_id: 7,
    household_identity: "bbbbbbbb-2222-4222-8222-bbbbbbbbbbbb",
    household_name: "Joint Chequing",
    institution: "Desjardins",
    account_type: "Chequing",
    personal_identity: "aaaaaaaa-1111-4111-8111-aaaaaaaaaaaa",
    personal_name: "Desjardins joint",
    personal_institution: "Desjardins",
    personal_balance_cents: 684_217,
    personal_currency: "CAD",
    moved_by_sub: "sub-partner",
  };
}

describe("DuplicateAccountCallout (story 39.5, FR-33)", () => {
  let container: HTMLDivElement;
  let root: Root;
  let client: QueryClient;
  let backend: { state: DuplicateState };
  const resolved: Record<string, unknown>[] = [];

  beforeEach(() => {
    globalThis.IS_REACT_ACT_ENVIRONMENT = true;
    invokeMock.mockReset();
    resolved.length = 0;
    backend = { state: { prompts: [prompt()], blocked: [] } };

    invokeMock.mockImplementation((command: string, args?: Record<string, unknown>) => {
      switch (command) {
        case "household_status":
          return Promise.resolve(member());
        case "get_active_dataset_id":
          return Promise.resolve(HOUSEHOLD_DATASET);
        case "household_duplicate_prompts":
          return Promise.resolve(backend.state);
        case "household_me":
          return Promise.resolve({
            membership: {
              household_id: "hh-1",
              household_name: "Our home",
              member_sub: "sub-me",
              members: [
                { member_sub: "sub-me", display_name: "Émilie", status: "active", role: "member" },
                {
                  member_sub: "sub-partner",
                  display_name: "Nicolas",
                  status: "active",
                  role: "owner",
                },
              ],
            },
            pending_invites: [],
          });
        case "household_resolve_duplicate":
          resolved.push(args ?? {});
          backend.state = { prompts: [], blocked: [] };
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
          <DuplicateAccountCallout />
        </QueryClientProvider>,
      );
    });

    // Every query here is gated on another's answer (status -> prompts -> roster), and a dependent
    // query only STARTS on the pass after its gate resolved (36.10's recorded flake).
    const deadline = Date.now() + 2_000;
    for (let pass = 0; pass < 4; pass += 1) {
      do {
        await tick();
      } while (client.isFetching() > 0 && Date.now() < deadline);
      await tick();
    }
  }

  const callout = () =>
    container.querySelector<HTMLElement>('[data-testid="household-duplicate-callout"]');
  const button = (testid: string) =>
    container.querySelector<HTMLButtonElement>(`[data-testid="${testid}"]`);

  it("asks once per match, naming both accounts, who moved it and the 30-day undo", async () => {
    await mount();

    const shown = callout();
    expect(shown).not.toBeNull();
    const text = shown?.textContent ?? "";
    expect(text).toContain(EN["household.duplicateTitle"]);
    // The partner by NAME (FR-14 replaces a device cue with a person), both accounts, and the
    // personal balance the member decides from.
    expect(text).toContain("Nicolas");
    expect(text).toContain("Joint Chequing");
    expect(text).toContain("Desjardins joint");
    expect(text).toContain("6,842.17");
    expect(text).toContain(EN["household.duplicateUndoNote"]);

    // All three answers, and none of them a dialog.
    expect(button("household-duplicate-yes")?.textContent).toBe(EN["household.duplicateYes"]);
    expect(button("household-duplicate-no")?.textContent).toBe(EN["household.duplicateNo"]);
    expect(button("household-duplicate-later")?.textContent).toBe(
      EN["household.duplicateLater"],
    );
  });

  it("sends the chosen verdict for the pair and stops asking", async () => {
    await mount();

    await act(async () => {
      button("household-duplicate-yes")?.click();
    });
    await mount();

    expect(resolved).toEqual([
      {
        household_identity: prompt().household_identity,
        personal_identity: prompt().personal_identity,
        personal_name: prompt().personal_name,
        verdict: "yes",
      },
    ]);
    expect(callout()).toBeNull();
  });

  it("renders nothing when no personal account looks like a moved-in one", async () => {
    backend.state = { prompts: [], blocked: [] };
    await mount();

    expect(callout()).toBeNull();
    expect(container.textContent).toBe("");
  });

  it("surfaces a removal the project-funding guard refused, with its own reason", async () => {
    backend.state = {
      prompts: [],
      blocked: [
        {
          personal_name: "Desjardins joint",
          reason: "This account still holds money set aside for: Roof.",
        },
      ],
    };
    await mount();

    const blocked = container.querySelector<HTMLElement>(
      '[data-testid="household-duplicate-blocked"]',
    );
    expect(blocked?.textContent).toContain("Desjardins joint");
    expect(blocked?.textContent).toContain("Roof");
  });
});

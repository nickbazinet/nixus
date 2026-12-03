import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HouseholdMe } from "@nixus/shared";
import { HouseholdSettings } from "@/components/household/HouseholdSettings";
import { ValuesVisibilityProvider } from "@/contexts/ValuesVisibilityContext";
import type { HouseholdStatus } from "@/hooks/useHousehold";
import type { SentInvite } from "@/hooks/useHouseholdAdmin";
import { queryKeys } from "@/lib/constants";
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
  toast: { error: () => {} },
}));

// `Turn on sync` is a router link to the sync settings; this surface is rendered without a
// RouterProvider, and the assertion is about WHERE it points, not about navigation.
vi.mock("@tanstack/react-router", () => ({
  Link: ({
    to,
    search,
    children,
    ...rest
  }: {
    to: string;
    search?: Record<string, string>;
    children?: unknown;
  } & Record<string, unknown>) => {
    const query =
      search === undefined
        ? ""
        : `?${new URLSearchParams(search as Record<string, string>).toString()}`;
    return (
      <a href={`${to}${query}`} {...rest}>
        {children as never}
      </a>
    );
  },
}));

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

/**
 * `t` interpolates, because three of the assertions below are ABOUT the interpolation: the pending
 * row has to name the partner, the member count has to say "1 of 2", and "Open <name>" has to
 * carry the household's name.
 */
function translate(key: string, vars?: Record<string, unknown>): string {
  const count = vars?.count;
  const plural =
    typeof count === "number"
      ? EN[`${key}_${count === 1 ? "one" : "other"}`]
      : undefined;
  const template = plural ?? EN[key] ?? key;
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
const PERSONAL_DATASET = "cloud-1";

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

function membershipOf(members: HouseholdMe["membership"]): HouseholdMe {
  return { membership: members, pending_invites: [] };
}

function roster(count: number): HouseholdMe {
  const all = [
    {
      member_sub: "sub-1",
      display_name: "Nicolas",
      status: "active" as const,
      joined_at: "2026-12-02T10:00:00Z",
      grace_ends_at: null,
      removed_at: null,
      removal_reason: null,
    },
    {
      member_sub: "sub-2",
      display_name: "Émilie",
      status: "active" as const,
      joined_at: "2026-12-02T12:00:00Z",
      grace_ends_at: null,
      removed_at: null,
      removal_reason: null,
    },
  ].slice(0, count);

  return membershipOf({
    household: {
      household_id: "hh-1",
      name: "Our home",
      status: "active",
      max_members: 2,
      version: 3,
      created_at: "2026-12-02T10:00:00Z",
    },
    member_sub: "sub-1",
    members: all,
  });
}

interface Backend {
  status: HouseholdStatus;
  me: HouseholdMe;
  sentInvites: SentInvite[];
  /** Only the fields the share list and the "shares N items" count read. */
  accounts: {
    id: number;
    name: string;
    institution: string | null;
    account_type: string;
    balance_cents: number;
    share_with_household: boolean;
  }[];
}

describe("Settings › Household", () => {
  let container: HTMLDivElement;
  let root: Root;
  let queryClient: QueryClient;
  let backend: Backend;

  beforeEach(() => {
    globalThis.IS_REACT_ACT_ENVIRONMENT = true;
    invokeMock.mockReset();
    backend = {
      status: status(),
      me: membershipOf(null),
      sentInvites: [],
      accounts: [],
    };

    invokeMock.mockImplementation(
      (command: string, args?: Record<string, unknown>) => {
        switch (command) {
          case "household_status":
            return Promise.resolve(backend.status);
          case "household_me":
            return Promise.resolve(backend.me);
          case "household_sent_invites":
            return Promise.resolve(backend.sentInvites);
          case "get_accounts":
            return Promise.resolve(backend.accounts);
          case "get_assets":
            return Promise.resolve([]);
          case "list_datasets":
            return Promise.resolve([
              {
                id: PERSONAL_DATASET,
                label: "me@example.com",
                kind: "cloud-linked",
                cognito_sub: "sub-1",
                linked_from: null,
                is_default: false,
                created_at: "2026-01-02T00:00:00+00:00",
              },
              {
                id: HOUSEHOLD_DATASET,
                label: "Our home",
                kind: { household: { household_id: "hh-1" } },
                cognito_sub: "sub-1",
                linked_from: null,
                is_default: false,
                created_at: "2026-01-03T00:00:00+00:00",
              },
            ]);
          case "get_active_dataset_id":
            return Promise.resolve(PERSONAL_DATASET);
          case "get_active_profile":
            return Promise.resolve({
              dataset_id: PERSONAL_DATASET,
              kind: "cloud-linked",
              label: "me@example.com",
              is_signed_in: true,
            });
          case "get_user_profile":
            return Promise.resolve({
              source_key: "sub-1",
              first_name: "Nicolas",
              last_name: null,
              birth_date: null,
              income_bracket: null,
              income_bracket_currency: null,
              country_code: null,
              subdivision_code: null,
              created_at: "2026-01-01T00:00:00Z",
              updated_at: "2026-01-01T00:00:00Z",
            });
          case "sync_status":
            return Promise.resolve(null);
          case "household_create":
            backend.status = status({
              household_id: "hh-1",
              household_name: "Our home",
              member_status: "active",
              dataset_id: HOUSEHOLD_DATASET,
            });
            backend.me = roster(1);
            return Promise.resolve(backend.status);
          case "household_rename":
            backend.status = { ...backend.status, household_name: "The flat" };
            return Promise.resolve(backend.status);
          case "household_invite":
            return Promise.resolve({
              invite_id: "inv-1",
              expires_at: "2026-12-09T18:00:00Z",
            });
          case "household_remember_invite":
            backend.sentInvites = [
              {
                invite_id: "inv-1",
                household_id: "hh-1",
                email: String(args?.email ?? ""),
                expires_at: "2026-12-09T18:00:00Z",
              },
            ];
            return Promise.resolve(backend.sentInvites);
          case "household_revoke_invite":
            return Promise.resolve(backend.status);
          case "household_forget_invite":
            backend.sentInvites = [];
            return Promise.resolve(backend.sentInvites);
          default:
            return Promise.resolve(null);
        }
      }
    );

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

  const render = async () => {
    await act(async () => {
      root.render(
        <QueryClientProvider client={queryClient}>
          {/* 38.1's `WhatYouShareCard` masks its figures through `useMaskProps`, which throws
            * outside the provider — the shell always supplies it. */}
          <ValuesVisibilityProvider>
            <HouseholdSettings />
          </ValuesVisibilityProvider>
        </QueryClientProvider>
      );
    });
    await settle();
  };

  /**
   * The status read gates the roster read, which gates the invite card, so one microtask flush is
   * not enough: each `await` below lets one dependent query start and resolve.
   */
  const settle = async () => {
    // A macrotask per pass, not a microtask: react-query resolves its observers on the task queue,
    // and each pass lets one dependent query (status -> roster -> local invites) start and land.
    for (let i = 0; i < 6; i += 1) {
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 0));
      });
    }
  };

  const find = (testId: string) =>
    container.querySelector<HTMLElement>(`[data-testid="${testId}"]`);

  const click = async (testId: string) => {
    const element = find(testId);
    expect(element, `${testId} is present`).not.toBeNull();
    await act(async () => {
      element?.click();
    });
    await settle();
  };

  /**
   * React tracks a controlled input's value on the node, so assigning `.value` directly is
   * invisible to it — the prototype setter is what a real keystroke goes through.
   */
  const enter = async (input: HTMLInputElement | null, value: string) => {
    expect(input, "the field is present").not.toBeNull();
    if (input === null) return;
    const setter = Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value"
    )?.set;
    await act(async () => {
      setter?.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  };

  const type = async (testId: string, value: string) => {
    await enter(find(testId) as HTMLInputElement | null, value);
  };

  /** Dialog content is portalled out of the container, so it is found on the document. */
  const inDialog = (testId: string) =>
    document.querySelector<HTMLElement>(`[data-testid="${testId}"]`);

  /**
   * AC: a user missing the capability or sync sees the checklist, `See plans`, and a `Turn on sync`
   * that is disabled until the capability is granted.
   */
  it("shows what is missing, and disables Turn on sync until the plan is there", async () => {
    backend.status = status({ eligible: false, sync_ready: false });
    await render();

    expect(find("household-eligibility-plan")?.dataset.met).toBe("false");
    expect(find("household-eligibility-sync")?.dataset.met).toBe("false");
    expect(find("household-see-plans")).not.toBeNull();
    expect(
      (find("household-turn-on-sync") as HTMLButtonElement | null)?.disabled
    ).toBe(true);
    // Nothing can be created from this state.
    expect(find("household-create-open")).toBeNull();
  });

  /**
   * `eligible` is a reading of the signed-in account's entitlement, which no `household:status`
   * event announces. A status cached before the sign-in (or before the plan landed) used to be
   * served forever, so the page told an entitled account its plan lacked the household.
   */
  it("re-reads eligibility on every visit instead of serving the status cached before sign-in", async () => {
    queryClient.setQueryData(
      queryKeys.household.status,
      status({ eligible: false, sync_ready: false })
    );
    backend.status = status({ eligible: true, sync_ready: false });
    await render();

    expect(find("household-eligibility-plan")).toBeNull();
    expect(find("household-eligibility-sync")?.dataset.met).toBe("false");
  });

  /** The same checklist, with the plan granted: sync becomes something the member can act on. */
  it("offers Turn on sync once the plan includes the household", async () => {
    backend.status = status({ eligible: true, sync_ready: false });
    await render();

    // A requirement that is met is not listed at all.
    expect(find("household-eligibility-plan")).toBeNull();
    expect(find("household-eligibility-sync")?.dataset.met).toBe("false");
    const sync = find("household-turn-on-sync");
    expect(sync?.tagName).toBe("A");
    expect(find("household-create-open")).toBeNull();
  });

  /** The copy names the capability and never a tier as the error (billing AD-12). */
  it("never names a tier as the reason a plan is the problem", async () => {
    backend.status = status({ eligible: false, sync_ready: true });
    await render();

    // The explanation names the capability; the separate upsell button is the one place that
    // names the plan on purpose.
    const row = find("household-eligibility-plan");
    expect(row?.querySelector("p.text-caption")?.textContent ?? "").not.toMatch(
      /premium|advance|classic/i
    );
    expect(find("household-see-plans")?.textContent).toMatch(/advance/i);
  });

  /**
   * AC: an eligible user with no household gets the create dialog with the display name prefilled
   * from the cloud profile and "copy my categories" as the default, and lands on the invite card.
   */
  it("creates a household with the prefilled name and the default budget choice", async () => {
    await render();
    await click("household-create-open");

    expect(inDialog("household-create-dialog")).not.toBeNull();
    expect(
      (inDialog("household-display-name-input") as HTMLInputElement | null)?.value
    ).toBe("Nicolas");
    expect(
      inDialog("household-budget-copy_mine")?.getAttribute("aria-checked")
    ).toBe("true");

    await enter(inDialog("household-name-input") as HTMLInputElement, "Our home");
    await act(async () => {
      inDialog("household-create-submit")?.click();
    });
    await settle();

    expect(invokeMock).toHaveBeenCalledWith("household_create", {
      name: "Our home",
      display_name: "Nicolas",
      starting_budget: "copy_mine",
    });
    // The invite card is where a successful create lands (mockup `12-set-invite`).
    expect(find("household-invite-card")).not.toBeNull();
  });

  /**
   * AC: a member with a free slot sends an invite and the pending row shows the address, the
   * expiry, the "Nixus doesn't send an email" sentence and Revoke.
   */
  it("shows a pending row carrying the address, the expiry and the tell-them sentence", async () => {
    backend.status = status({
      household_id: "hh-1",
      household_name: "Our home",
      member_status: "active",
      dataset_id: HOUSEHOLD_DATASET,
    });
    backend.me = roster(1);
    await render();

    await type("household-invite-email", "emilie.tremblay@gmail.com");
    await click("household-invite-submit");

    expect(invokeMock).toHaveBeenCalledWith("household_invite", {
      email: "emilie.tremblay@gmail.com",
    });
    expect(invokeMock).toHaveBeenCalledWith("household_remember_invite", {
      invite_id: "inv-1",
      email: "emilie.tremblay@gmail.com",
      expires_at: "2026-12-09T18:00:00Z",
    });

    const row = find("household-pending-invite");
    expect(row?.textContent).toContain("emilie.tremblay@gmail.com");
    expect(row?.textContent).toContain("Dec 9");
    // The FULL address in the sentence, not a name guessed from the local part ("let Emilie
    // know" named somebody the inviter does not call that).
    expect(row?.textContent).toContain(
      "Nixus doesn't send an email — let emilie.tremblay@gmail.com know."
    );
    expect(find("household-revoke-invite")).not.toBeNull();
  });

  /** Revoking withdraws the invitation AND drops the local row it was rendered from. */
  it("forgets the local row when an invitation is revoked", async () => {
    backend.status = status({
      household_id: "hh-1",
      household_name: "Our home",
      member_status: "active",
      dataset_id: HOUSEHOLD_DATASET,
    });
    backend.me = roster(1);
    backend.sentInvites = [
      {
        invite_id: "inv-1",
        household_id: "hh-1",
        email: "emilie@example.com",
        expires_at: "2026-12-09T18:00:00Z",
      },
    ];
    await render();

    await click("household-revoke-invite");

    expect(invokeMock).toHaveBeenCalledWith("household_revoke_invite", {
      invite_id: "inv-1",
    });
    expect(invokeMock).toHaveBeenCalledWith("household_forget_invite", {
      invite_id: "inv-1",
    });
    expect(find("household-pending-invite")).toBeNull();
  });

  /** AC: at cap the card reads "Household is full" (FR-8 counts members PLUS pending invites). */
  it("reads Household is full when a pending invite takes the last slot", async () => {
    backend.status = status({
      household_id: "hh-1",
      household_name: "Our home",
      member_status: "active",
      dataset_id: HOUSEHOLD_DATASET,
    });
    backend.me = roster(1);
    backend.sentInvites = [
      {
        invite_id: "inv-1",
        household_id: "hh-1",
        email: "emilie@example.com",
        expires_at: "2026-12-09T18:00:00Z",
      },
    ];
    await render();

    expect(find("household-invite-full")?.textContent).toContain(
      "Household is full"
    );
    expect(find("household-invite-email")).toBeNull();
  });

  /** AC: a member sees the header and the member rows with status chips (mockup `14-set-member`). */
  it("renders the household header and one row per member with a status chip", async () => {
    backend.status = status({
      household_id: "hh-1",
      household_name: "Our home",
      member_status: "active",
      dataset_id: HOUSEHOLD_DATASET,
    });
    backend.me = roster(2);
    await render();

    expect(find("household-name")?.textContent).toBe("Our home");
    expect(
      container.querySelectorAll('[data-testid="household-member-row"]').length
    ).toBe(2);
    expect(find("household-member-panel")?.textContent).toContain(
      "Nicolas (you)"
    );
    expect(find("household-member-status")?.textContent).toBe("Active");
    expect(find("household-member-panel")?.textContent).toContain("2 of 2");
    // Mockup `14-set-member`'s primary action, which is the switcher's own path.
    expect(find("household-open")?.textContent).toContain("Open Our home");
  });

  /** AC: Rename updates the name through `PATCH /v1/household`. */
  it("renames the household through the rename command", async () => {
    backend.status = status({
      household_id: "hh-1",
      household_name: "Our home",
      member_status: "active",
      dataset_id: HOUSEHOLD_DATASET,
    });
    backend.me = roster(2);
    await render();

    await click("household-rename-open");
    const input = inDialog("household-rename-input") as HTMLInputElement;
    expect(input.value).toBe("Our home");
    await enter(input, "The flat");
    await act(async () => {
      inDialog("household-rename-submit")?.click();
    });
    await settle();

    expect(invokeMock).toHaveBeenCalledWith("household_rename", {
      name: "The flat",
    });
  });

  /**
   * FR-41: a member whose plan lapsed is still a member, so they see their household rather than
   * an eligibility checklist telling them they were removed from it.
   */  it("shows a grace member their household and not the eligibility checklist", async () => {
    backend.status = status({
      household_id: "hh-1",
      household_name: "Our home",
      member_status: "grace",
      dataset_id: HOUSEHOLD_DATASET,
      eligible: false,
      read_only: true,
      access: null,
      grace_ends_at: null,
      partner: null,
    });
    backend.me = roster(2);
    await render();

    expect(find("household-member-panel")).not.toBeNull();
    expect(find("household-eligibility")).toBeNull();
  });

  /**
   * UX-DR19 (mockup `14-set-member`): the privacy card beside "What you share" — two ✓ lines for
   * what the partner does see and one ✗ for the personal ledger that never crosses.
   */
  it("states what the partner can and cannot see, naming them and counting the shared items", async () => {
    backend.status = status({
      household_id: "hh-1",
      household_name: "Our home",
      member_status: "active",
      dataset_id: HOUSEHOLD_DATASET,
    });
    backend.me = roster(2);
    backend.accounts = [
      {
        id: 1,
        name: "Self-Managed TFSA",
        institution: "Wealthsimple",
        account_type: "tfsa",
        balance_cents: 11_744_593,
        share_with_household: true,
      },
      {
        id: 2,
        name: "Chequing",
        institution: "Desjardins",
        account_type: "chequing",
        balance_cents: 100_000,
        share_with_household: false,
      },
    ];
    await render();

    const card = find("what-member-can-see-card");
    expect(card?.textContent).toContain("What Émilie can see");
    expect(card?.textContent).toContain("Everything in Our home");
    expect(card?.textContent).toContain("the item you share");
    expect(card?.textContent).toContain("Never your transactions");

    const rows = container.querySelectorAll(
      '[data-testid="what-member-can-see-row"]'
    );
    expect(rows.length).toBe(3);
    expect([...rows].map((row) => row.getAttribute("data-allowed"))).toEqual([
      "true",
      "true",
      "false",
    ]);

    // The same count, on the member's own row (mockup's "· shares N items"). The partner's row
    // carries no count: their flags live in a projection this ledger cannot read.
    const metas = container.querySelectorAll('[data-testid="household-member-meta"]');
    expect(metas[0].textContent).toBe("Member since Dec 2 · shares 1 item");
    expect(metas[1].textContent).toBe("Member since Dec 2");
  });
});

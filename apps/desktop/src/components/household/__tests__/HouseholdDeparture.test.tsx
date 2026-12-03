import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HouseholdMembership } from "@nixus/shared";
import { HouseholdDepartureNotice } from "@/components/household/HouseholdDepartureNotice";
import { HouseholdMemberPanel } from "@/components/household/HouseholdMemberPanel";
import { LeaveHouseholdDialog } from "@/components/household/LeaveHouseholdDialog";
import { RemoveMemberDialog } from "@/components/household/RemoveMemberDialog";
import { departureNoteKey } from "@/components/household/MemberLeftNote";
import { householdCopyLabel, localIsoDate } from "@/lib/householdFormat";
import { installLocalStorageMock } from "@/test/localStorageMock";
import type { HouseholdStatus } from "@/hooks/useHousehold";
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

const SELF = "sub-1";
const PARTNER = "sub-2";
const HOUSEHOLD_DATASET = "hh-ds";
const COPY_DATASET = "copy-ds";

function membership(
  members: HouseholdMembership["members"]
): HouseholdMembership {
  return {
    household: {
      household_id: "hh-1",
      name: "Our home",
      status: "active",
      max_members: 2,
      version: 4,
      created_at: "2026-12-02T10:00:00Z",
    },
    member_sub: SELF,
    members,
  };
}

const ME = {
  member_sub: SELF,
  display_name: "Nicolas",
  status: "active" as const,
  joined_at: "2026-12-02T10:00:00Z",
  grace_ends_at: null,
  removed_at: null,
  removal_reason: null,
};

const EMILIE = {
  member_sub: PARTNER,
  display_name: "Émilie",
  status: "active" as const,
  joined_at: "2026-12-02T12:00:00Z",
  grace_ends_at: null,
  removed_at: null,
  removal_reason: null,
};

const EMILIE_GONE = {
  ...EMILIE,
  status: "removed" as const,
  removed_at: "2026-12-14T09:30:00Z",
  removal_reason: "left" as const,
};

function status(over: Partial<HouseholdStatus> = {}): HouseholdStatus {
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

describe("household departure surfaces (37.3)", () => {
  let container: HTMLDivElement;
  let root: Root;
  let queryClient: QueryClient;
  let backendStatus: HouseholdStatus;

  beforeEach(() => {
    globalThis.IS_REACT_ACT_ENVIRONMENT = true;
    invokeMock.mockReset();
    toastError.mockReset();
    installLocalStorageMock();
    backendStatus = status();

    invokeMock.mockImplementation((command: string) => {
      switch (command) {
        case "household_status":
          return Promise.resolve(backendStatus);
        case "household_leave":
        case "household_remove_member":
        case "household_dismiss_departure":
          return Promise.resolve(backendStatus);
        case "select_dataset":
        case "mark_picker_passed":
          return Promise.resolve(null);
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
        <QueryClientProvider client={queryClient}>{node}</QueryClientProvider>
      );
    });
    await settle();
  };

  /** Dialog content and the shell notice are portalled, so both are found on the document. */
  const find = (testId: string) =>
    document.querySelector<HTMLElement>(`[data-testid="${testId}"]`);

  const click = async (testId: string) => {
    const element = find(testId);
    expect(element, `${testId} is present`).not.toBeNull();
    await act(async () => {
      element?.click();
    });
    await settle();
  };

  /**
   * AC 1 (mockup `19-leave`): the four facts, the computed copy name, and a destructive confirm.
   */
  it("states the four facts of leaving, naming the profile the copy will become", async () => {
    await render(
      <LeaveHouseholdDialog
        open
        householdName="Our home"
        partnerName="Émilie"
        sharedItemNames={["Self-Managed TFSA", "GLI 2019"]}
        onOpenChange={() => {}}
      />
    );

    for (const fact of ["copy", "shared", "personal", "return"]) {
      expect(find(`household-leave-fact-${fact}`), fact).not.toBeNull();
    }

    const expectedLabel = householdCopyLabel("Our home", localIsoDate());
    expect(find("household-leave-fact-copy")?.textContent).toContain(expectedLabel);
    // The member's currently shared items are named, not merely alluded to: that is what makes
    // the second fact actionable rather than a warning about nothing in particular.
    expect(find("household-leave-fact-shared")?.textContent).toContain(
      "Self-Managed TFSA, GLI 2019"
    );
    expect(find("household-leave-fact-return")?.textContent).toContain("Émilie");
  });

  /** UX-DR19: no typed confirmation — the confirm is live as soon as the facts are on screen. */
  it("leaves on one press, with no name to type first", async () => {
    await render(
      <LeaveHouseholdDialog
        open
        householdName="Our home"
        partnerName="Émilie"
        sharedItemNames={[]}
        onOpenChange={() => {}}
      />
    );

    const submit = find("household-leave-submit") as HTMLButtonElement | null;
    expect(submit?.disabled).toBe(false);
    expect(document.querySelector("input")).toBeNull();

    await click("household-leave-submit");

    expect(invokeMock).toHaveBeenCalledWith("household_leave");
  });

  /** A refusal stays inside the dialog, beside the button that was pressed. */
  it("reports a refusal inline and leaves the dialog open", async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === "household_status") return Promise.resolve(backendStatus);
      if (command === "household_leave") {
        return Promise.reject({
          type: "household",
          code: "rate_limited",
          message: "",
          recoverable: true,
        });
      }
      return Promise.resolve(null);
    });

    await render(
      <LeaveHouseholdDialog
        open
        householdName="Our home"
        partnerName="Émilie"
        sharedItemNames={[]}
        onOpenChange={() => {}}
      />
    );
    await click("household-leave-submit");

    expect(find("household-leave-error")?.textContent).toBe(
      EN["household.errorRateLimited"]
    );
    expect(find("household-leave-dialog")).not.toBeNull();
  });

  /**
   * AC 2: the removal confirmation states that the removed member keeps a private copy and the
   * remaining member keeps the household.
   */
  it("states both facts before removing the other member", async () => {
    await render(
      <RemoveMemberDialog
        open
        householdName="Our home"
        memberName="Émilie"
        memberSub={PARTNER}
        onOpenChange={() => {}}
      />
    );

    expect(find("household-remove-fact-copy")?.textContent).toMatch(
      /private profile/i
    );
    expect(find("household-remove-fact-keep")?.textContent).toContain("Our home");

    await click("household-remove-submit");

    expect(invokeMock).toHaveBeenCalledWith("household_remove_member", {
      member_sub: PARTNER,
    });
  });

  /** The menu belongs to the OTHER live member's row and to no other row. */
  it("offers Remove on the partner's row only", async () => {
    await render(
      <HouseholdMemberPanel
        householdName="Our home"
        membership={membership([ME, EMILIE])}
      />
    );

    const menus = document.querySelectorAll('[data-testid="household-member-menu"]');
    expect(menus.length).toBe(1);
    const rows = document.querySelectorAll('[data-testid="household-member-row"]');
    expect(rows[1]?.querySelector('[data-testid="household-member-menu"]')).not.toBeNull();
    expect(rows[0]?.querySelector('[data-testid="household-member-menu"]')).toBeNull();
  });

  it("offers no removal menu for a member who has already left", async () => {
    await render(
      <HouseholdMemberPanel
        householdName="Our home"
        membership={membership([ME, EMILIE_GONE])}
      />
    );

    expect(find("household-member-menu")).toBeNull();
  });

  /**
   * AC 3: the remaining member reads the departure once, then never again.
   */
  it("notes that a member left, once, and remembers the dismissal", async () => {
    await render(
      <HouseholdMemberPanel
        householdName="Our home"
        membership={membership([ME, EMILIE_GONE])}
      />
    );

    const note = find("household-member-left-note");
    expect(note?.textContent).toContain("Émilie");
    expect(note?.textContent).toContain("Our home");
    // The day they left, in the app's locale — never the raw RFC 3339 instant.
    expect(note?.textContent).toMatch(/Dec 14/);

    await click("household-member-left-dismiss");

    expect(find("household-member-left-note")).toBeNull();
    expect(localStorage.getItem(departureNoteKey("hh-1", PARTNER, EMILIE_GONE.removed_at))).toBe(
      "true"
    );

    // A second visit, with the tombstone still on the roster, says nothing.
    await render(<div />);
    await render(
      <HouseholdMemberPanel
        householdName="Our home"
        membership={membership([ME, EMILIE_GONE])}
      />
    );
    expect(find("household-member-left-note")).toBeNull();
  });

  /** HD-10's notice, driven by the status the marker answers. */
  it("tells a departed member where the copy went and opens it", async () => {
    backendStatus = status({
      member_status: "removed",
      departure: {
        copy_dataset_id: COPY_DATASET,
        household_name: "Our home",
        copy_label: "Our home — copy, 2026-12-14",
      },
    });

    await render(<HouseholdDepartureNotice />);

    const notice = find("household-departure-notice");
    expect(notice?.textContent).toContain("Our home");
    expect(notice?.textContent).toContain("Our home — copy, 2026-12-14");
    // The notice floats over the surface, so it is one of `--shadow-float`'s four consumers — and
    // it states that token rather than restating the recipe (tokens.css rule 4).
    expect(notice?.className).toContain("shadow-float");
    expect(notice?.className).not.toContain("shadow-[");

    await click("household-departure-open");

    expect(invokeMock).toHaveBeenCalledWith("select_dataset", {
      dataset_id: COPY_DATASET,
    });
    // Forgotten only AFTER the copy opened: a marker cleared before a failed switch would leave
    // the member with nothing pointing at their own data.
    expect(invokeMock).toHaveBeenCalledWith("household_dismiss_departure");
  });

  it("renders nothing when no departure is owed", async () => {
    await render(<HouseholdDepartureNotice />);

    expect(find("household-departure-notice")).toBeNull();
  });
});

/**
 * The copy's name is a TS mirror of `lifecycle::copy_label`, so the dialog promises exactly the
 * profile name the conversion creates. Each branch of the Rust function has a case here.
 */
describe("householdCopyLabel", () => {
  it("joins the household name and the date the way the conversion does", () => {
    expect(householdCopyLabel("Our home", "2026-12-02")).toBe(
      "Our home — copy, 2026-12-02"
    );
  });

  it("trims the household name before joining", () => {
    expect(householdCopyLabel("  Our home  ", "2026-12-02")).toBe(
      "Our home — copy, 2026-12-02"
    );
  });

  it("lets the NAME give way when the label will not fit, never the date", () => {
    const label = householdCopyLabel("x".repeat(120), "2026-12-02");

    expect([...label].length).toBe(80);
    expect(label.endsWith(" — copy, 2026-12-02")).toBe(true);
  });

  it("names the day in the member's own time zone", () => {
    // A member leaving late in the evening west of UTC must not be shown tomorrow's date.
    expect(localIsoDate(new Date(2026, 11, 2, 23, 30))).toBe("2026-12-02");
  });
});

import { test, expect, type Page } from "@playwright/test";
import { grantInsights } from "./support/insights";

type MockWindow = Record<string, unknown>;

const HOUSEHOLD_DATASET = "hh-ds";
const PERSONAL_DATASET = "cloud-1";
const HOUSEHOLD_NAME = "Our home";

interface HouseholdMockOptions {
  /** Which dataset the app opens in. The household one puts the shell in household view. */
  active?: string;
  /** `null` for somebody who is in no household at all. */
  memberStatus?: string | null;
  /** What `sync_status` reports for the open dataset. */
  syncState?: string;
}

/**
 * A shell mock built around the household switcher.
 *
 * `select_dataset` really does move `active`, because that is what the control reads back: the
 * switch sweeps the whole query cache, so every answer it then re-reads has to come from a backend
 * that has actually changed. Unknown commands resolve `null` rather than rejecting — this spec is
 * about the header and the nav, and surface data arriving empty is enough for both.
 */
async function setupHouseholdMock(page: Page, options: HouseholdMockOptions = {}) {
  await page.addInitScript((opts: HouseholdMockOptions) => {
    const w = window as unknown as MockWindow;
    const calls: { cmd: string; args: Record<string, unknown> }[] = [];
    w.__MOCK_CALLS__ = calls;

    const householdDataset = "hh-ds";
    const personalDataset = "cloud-1";
    const state = {
      active: opts.active ?? personalDataset,
      memberStatus: opts.memberStatus === undefined ? "active" : opts.memberStatus,
      syncState: opts.syncState ?? "idle",
    };

    w.__TAURI_INTERNALS__ = {
      transformCallback: (callback: unknown) => callback,
      unregisterCallback: () => {},
      convertFileSrc: (path: string) => path,
      invoke: (cmd: string, args: Record<string, unknown> = {}) => {
        if (cmd.startsWith("plugin:")) return Promise.resolve(null);

        calls.push({ cmd, args });

        switch (cmd) {
          case "get_billing_entitlement":
            return Promise.resolve({
              established: true,
              tier: "advance",
              capabilities: ["household_net_worth"],
            });
          case "check_picker_gate":
            return Promise.resolve({ needs_picker: false });
          case "check_onboarding_status":
            return Promise.resolve({ needs_onboarding: false });
          case "household_status":
            return Promise.resolve(
              state.memberStatus === null
                ? {
                    household_id: null,
                    household_name: null,
                    member_status: null,
                    dataset_id: null,
                    read_only: false,
                    eligible: true,
                    sync_ready: true,
                  }
                : {
                    household_id: "hh-1",
                    household_name: "Our home",
                    member_status: state.memberStatus,
                    dataset_id: householdDataset,
                    read_only: false,
                    eligible: true,
                    sync_ready: true,
                  }
            );
          case "list_datasets":
            return Promise.resolve([
              {
                id: personalDataset,
                label: "me@example.com",
                kind: "cloud-linked",
                cognito_sub: "sub-1",
                linked_from: null,
                is_default: false,
                created_at: "2026-01-02T00:00:00+00:00",
              },
              {
                id: householdDataset,
                label: "Our home",
                kind: { household: { household_id: "hh-1" } },
                cognito_sub: "sub-1",
                linked_from: null,
                is_default: false,
                created_at: "2026-01-03T00:00:00+00:00",
              },
            ]);
          case "get_active_dataset_id":
            return Promise.resolve(state.active);
          case "get_active_profile":
            return Promise.resolve({
              dataset_id: state.active,
              kind:
                state.active === householdDataset
                  ? { household: { household_id: "hh-1" } }
                  : "cloud-linked",
              label: "me@example.com",
              is_signed_in: true,
            });
          // The account menu reads the session on BOTH sides now: a household dataset records an
          // account too, so the header keeps showing the member's own face while the shared
          // ledger is open.
          case "get_auth_session":
            return Promise.resolve({
              status: "LoggedIn",
              email: "me@example.com",
              name: "Nick",
            });
          case "sync_status":
            return Promise.resolve({
              state: state.syncState,
              dataset_id: state.active,
              enabled: true,
              paused: false,
              last_sync_ms: 1764633600000,
              error_code: null,
              recoverable: false,
              prompt: null,
            });
          case "select_dataset":
            state.active = String(args.dataset_id);
            return Promise.resolve(null);
          default:
            return Promise.resolve(null);
        }
      },
    };
  }, options);
}

function selections(page: Page) {
  return page.evaluate(() =>
    ((window as unknown as Record<string, unknown>).__MOCK_CALLS__ as {
      cmd: string;
      args: Record<string, unknown>;
    }[])
      .filter((call) => call.cmd === "select_dataset")
      .map((call) => call.args.dataset_id)
  );
}

test.describe("household switcher", () => {
  test("a non-member sees no switcher at all", async ({ page }) => {
    await setupHouseholdMock(page, { memberStatus: null });
    await page.goto("/");

    await expect(page.getByTestId("topbar-search-trigger")).toBeVisible();
    await expect(page.getByTestId("household-switcher")).toHaveCount(0);
  });

  test("switches into the household and back out again", async ({ page }) => {
    await setupHouseholdMock(page);
    await page.goto("/");

    const group = page.getByTestId("household-switcher");
    const me = page.getByTestId("household-switcher-me");
    const household = page.getByTestId("household-switcher-household");

    await expect(group).toHaveAttribute("role", "radiogroup");
    await expect(household).toContainText(HOUSEHOLD_NAME);
    await expect(me).toHaveAttribute("aria-checked", "true");
    await expect(page.getByTestId("topbar-search-trigger")).toContainText(
      "Search anything or ask AI"
    );

    await household.click();

    await expect(household).toHaveAttribute("aria-checked", "true");
    await expect(me).toHaveAttribute("aria-checked", "false");
    expect(await selections(page)).toEqual([HOUSEHOLD_DATASET]);

    // UX-DR2/DR3: every surface now says whose money it shows, and the search field says what it
    // is searching.
    await expect(page.getByTestId("household-eyebrow")).toContainText(HOUSEHOLD_NAME);
    await expect(page.getByTestId("topbar-search-trigger")).toContainText(
      "Search the household or ask AI"
    );
    // The member's OWN account menu is the only face in the header: no household monogram beside
    // it, and no "Switch profile" offer while the shared ledger is open.
    await expect(page.getByTestId("household-header-avatar")).toHaveCount(0);
    await expect(page.getByTestId("profile-menu-trigger")).toBeVisible();
    await expect(page.getByTestId("profile-menu-trigger")).not.toHaveText(
      "Switch profile"
    );
    // Sync runs for the household dataset, so the option carries the dot.
    await expect(page.getByTestId("household-switcher-sync-dot")).toBeVisible();

    await me.click();

    await expect(me).toHaveAttribute("aria-checked", "true");
    expect(await selections(page)).toEqual([HOUSEHOLD_DATASET, PERSONAL_DATASET]);
    await expect(page.getByTestId("household-eyebrow")).toHaveCount(0);
    await expect(page.getByTestId("topbar-search-trigger")).toContainText(
      "Search anything or ask AI"
    );
  });

  test("is one tab stop, operated with the arrow keys and a visible focus ring", async ({
    page,
  }) => {
    await setupHouseholdMock(page);
    await page.goto("/");

    const me = page.getByTestId("household-switcher-me");
    const household = page.getByTestId("household-switcher-household");

    // Roving tab index: only the checked option is reachable with Tab.
    await expect(me).toHaveAttribute("tabindex", "0");
    await expect(household).toHaveAttribute("tabindex", "-1");

    await me.focus();
    await expect(me).toBeFocused();

    await page.keyboard.press("ArrowRight");
    await expect(household).toBeFocused();
    await expect(household).toHaveAttribute("aria-checked", "true");
    expect(await selections(page)).toEqual([HOUSEHOLD_DATASET]);

    // Visible focus, not merely focus: the control is a pill on a tinted track, so the ring is the
    // only thing that says where the keyboard is.
    const ring = await household.evaluate((node) => {
      const style = getComputedStyle(node);
      return { width: style.outlineWidth, style: style.outlineStyle };
    });
    expect(ring.style).not.toBe("none");
    expect(parseFloat(ring.width)).toBeGreaterThan(0);

    await page.keyboard.press("ArrowLeft");
    await expect(me).toBeFocused();
    await expect(me).toHaveAttribute("aria-checked", "true");
    expect(await selections(page)).toEqual([HOUSEHOLD_DATASET, PERSONAL_DATASET]);

    await page.keyboard.press("End");
    await expect(household).toBeFocused();
    await expect(household).toHaveAttribute("aria-checked", "true");

    await page.keyboard.press("Home");
    await expect(me).toBeFocused();
    await expect(me).toHaveAttribute("aria-checked", "true");
  });

  test("hides what has no household meaning and redirects to household Today", async ({
    page,
  }) => {
    await setupHouseholdMock(page, { active: HOUSEHOLD_DATASET });
    await page.goto("/");

    await expect(page.getByTestId("household-switcher-household")).toHaveAttribute(
      "aria-checked",
      "true"
    );

    // FR-12, in the nav the member can see.
    const financeNav = page.getByRole("navigation", { name: "Finance navigation" });
    await expect(financeNav.getByRole("link", { name: "Insights" })).toHaveCount(0);
    await expect(financeNav.getByRole("link", { name: "Spending" })).toBeVisible();
    await expect(page.getByRole("link", { name: "Car" })).toHaveCount(0);

    // And in the routes themselves: hiding a tab is not a guarantee, a URL is.
    for (const hidden of ["/insights/trends", "/car", "/import", "/wealth/where-to-put-your-money"]) {
      await page.goto(hidden);
      await expect(page).toHaveURL(/\/$/);
      await expect(page.getByTestId("household-eyebrow")).toBeVisible();
    }
  });

  test("gives the member their own account menu, and no way to switch profiles", async ({
    page,
  }) => {
    await setupHouseholdMock(page, { active: HOUSEHOLD_DATASET });
    await page.goto("/");

    // The SAME control the personal view shows at the top right, with the member's own picture —
    // not the household's monogram, and not the bare "Switch profile" button the household
    // profile kind used to fall through to.
    const trigger = page.getByTestId("profile-menu-trigger");
    await expect(trigger).toHaveAttribute("data-auth-state", "logged-in");
    await expect(trigger).toHaveAttribute(
      "aria-label",
      /me@example\.com/
    );
    await expect(page.getByTestId("household-header-avatar")).toHaveCount(0);

    await trigger.click();
    await expect(page.getByTestId("profile-menu-email")).toHaveText(
      "me@example.com"
    );
    // Switching PROFILES is not meaningful inside a household: the switcher is how a member
    // leaves it.
    await expect(page.getByTestId("profile-menu-switch-profile")).toHaveCount(0);
    await expect(page.getByTestId("profile-menu-sign-out")).toBeVisible();
  });

  test("never lets the switcher sit on top of the search field", async ({ page }) => {
    await setupHouseholdMock(page, { active: HOUSEHOLD_DATASET });

    for (const width of [1440, 1280, 1100, 1024]) {
      await page.setViewportSize({ width, height: 800 });
      await page.goto("/");

      const search = await page.getByTestId("topbar-search-trigger").boundingBox();
      const switcher = await page.getByTestId("household-switcher").boundingBox();
      expect(search).not.toBeNull();
      expect(switcher).not.toBeNull();
      // Side by side at every common width: the field gives way, the switcher keeps its size.
      expect(search!.x + search!.width).toBeLessThanOrEqual(switcher!.x + 1);
      expect(search!.width).toBeGreaterThan(200);
    }
  });

  test("leaves the personal view's own surfaces alone", async ({ page }) => {
    await setupHouseholdMock(page);
    await grantInsights(page);
    await page.goto("/");

    const financeNav = page.getByRole("navigation", { name: "Finance navigation" });
    await expect(financeNav.getByRole("link", { name: "Insights" })).toBeVisible();
    await expect(page.getByRole("link", { name: "Car" })).toBeVisible();

    await page.goto("/insights/trends");
    await expect(page).toHaveURL(/\/insights\/trends$/);
  });
});

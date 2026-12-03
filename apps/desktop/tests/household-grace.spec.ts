import { test, expect, type Page } from "@playwright/test";

type MockWindow = Record<string, unknown>;

const HOUSEHOLD_DATASET = "hh-ds";
const HOUSEHOLD_NAME = "Our home";

interface GraceMockOptions {
  /** `grace` for the lapsed member, `active` for the partner of one. */
  memberStatus?: string;
  /** Whether `/credentials` last brokered a read-only session (HD-9). */
  readOnly?: boolean;
  /** The other member's status, which is what draws the partner's banner. */
  partnerStatus?: string | null;
  /** The renewal: `household_recheck_access` answers `read_write` from this call onwards. */
  renewAfterChecks?: number;
}

/**
 * The shell mocked in household view, with one member in grace (Story 37.6).
 *
 * `household_recheck_access` is a REAL state change here: it flips the mock's own read-only flag,
 * because AC 3 is precisely that the next answer lifts the banner and the locks with no restart.
 */
async function setupGraceMock(page: Page, options: GraceMockOptions = {}) {
  await page.addInitScript((opts: GraceMockOptions) => {
    const w = window as unknown as MockWindow;
    const calls: { cmd: string; args: Record<string, unknown> }[] = [];
    w.__MOCK_CALLS__ = calls;

    const householdDataset = "hh-ds";
    const state = {
      memberStatus: opts.memberStatus ?? "grace",
      readOnly: opts.readOnly ?? true,
      partnerStatus:
        opts.partnerStatus === undefined ? null : opts.partnerStatus,
      renewAfterChecks:
        opts.renewAfterChecks === undefined
          ? Number.POSITIVE_INFINITY
          : opts.renewAfterChecks,
      rechecks: 0,
    };

    const status = () => ({
      household_id: "hh-1",
      household_name: "Our home",
      member_status: state.memberStatus,
      dataset_id: householdDataset,
      read_only: state.readOnly,
      access: state.readOnly ? "read_only" : "read_write",
      grace_ends_at:
        state.memberStatus === "grace" ? "2026-12-08T00:00:00Z" : null,
      partner:
        state.partnerStatus === null
          ? null
          : {
              display_name: "Émilie",
              status: state.partnerStatus,
              grace_ends_at:
                state.partnerStatus === "grace" ? "2026-12-08T00:00:00Z" : null,
            },
      eligible: true,
      sync_ready: true,
      departure: null,
    });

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
            return Promise.resolve(status());
          case "household_recheck_access":
            // The broker is asked again. Once the member has renewed it answers `read_write`,
            // which is what `record_brokered_access` turns into a writable dataset.
            state.rechecks += 1;
            if (state.rechecks > state.renewAfterChecks) state.readOnly = false;
            return Promise.resolve(status());
          case "list_datasets":
            return Promise.resolve([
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
            return Promise.resolve(householdDataset);
          case "get_active_profile":
            return Promise.resolve({
              dataset_id: householdDataset,
              kind: { household: { household_id: "hh-1" } },
              label: "me@example.com",
              is_signed_in: true,
            });
          case "get_budget_groups":
          case "get_budget_groups_for_month":
            return Promise.resolve([
              {
                id: 1,
                name: "Food",
                sort_order: 0,
                is_deleted: false,
                categories: [],
              },
            ]);
          case "get_accounts":
          case "get_assets":
          case "get_budget_status":
          case "get_expenses":
          case "get_all_budget_categories":
          case "get_budget_categories":
          case "get_top_budget_categories":
          case "get_recurring_templates":
          case "get_recurring_income_templates":
          case "get_recurring_transfer_templates":
          case "get_income_sources":
          case "get_income_entries":
          case "get_income_entries_by_month":
          case "get_income_source_year_totals":
          case "get_recent_net_worth_snapshots":
          case "get_spending_breakdown":
          case "household_row_attribution":
            return Promise.resolve([]);
          case "get_income_total":
            return Promise.resolve({ total_cents: 0 });
          case "get_budget_summary":
            return Promise.resolve({
              total_target_cents: 548_000,
              total_spent_cents: 291_436,
              category_count: 14,
            });
          default:
            return Promise.resolve(null);
        }
      },
    };
  }, options);
}

function commands(page: Page) {
  return page.evaluate(() =>
    ((window as unknown as Record<string, unknown>).__MOCK_CALLS__ as {
      cmd: string;
    }[]).map((call) => call.cmd)
  );
}

test.describe("household grace (read-only week)", () => {
  /** AC 1, mockup `17-grace-lapsed`. */
  test("the lapsed member reads the caution banner and finds every action locked", async ({
    page,
  }) => {
    await setupGraceMock(page);
    await page.goto("/spending/budget");

    const banner = page.getByTestId("household-grace-banner");
    await expect(banner).toBeVisible();
    await expect(banner).toHaveAttribute("role", "status");
    await expect(banner).toContainText("Dec 8");
    await expect(banner).toContainText(HOUSEHOLD_NAME);
    await expect(page.getByTestId("household-grace-renew")).toBeVisible();

    // UX-DR23: the page actions are disabled with the reason, never hidden.
    const gate = page.getByTestId("view-only-gate").first();
    await expect(gate).toBeVisible();
    await expect(gate).toHaveAttribute("aria-disabled", "true");
    await expect(gate).toHaveAttribute("title", "View only until you renew");

    // `What happens?` says what the end of the week means, including the private copy.
    await page.getByTestId("household-grace-explain").click();
    await expect(page.getByTestId("household-grace-explainer")).toContainText(
      "private profile"
    );
  });

  /** AC 2, mockup `18-grace-partner`: informative, dismissible, and no reason disclosed. */
  test("the partner is told without being told why, and can dismiss it", async ({
    page,
  }) => {
    await setupGraceMock(page, {
      memberStatus: "active",
      readOnly: false,
      partnerStatus: "grace",
    });
    await page.goto("/");

    const banner = page.getByTestId("household-grace-partner-banner");
    await expect(banner).toBeVisible();
    await expect(banner).toContainText("Émilie");
    await expect(banner).toContainText("Nothing changes for you");
    await expect(banner).not.toContainText("card");
    // The partner's own access is untouched: no lock anywhere, no lapsed banner.
    await expect(page.getByTestId("household-grace-banner")).toHaveCount(0);
    await expect(page.getByTestId("view-only-gate")).toHaveCount(0);
    expect(await commands(page)).not.toContain("household_recheck_access");

    await page.getByTestId("household-grace-partner-dismiss").click();
    await expect(banner).toHaveCount(0);
  });

  /** AC 3: the renewal lifts the banner and the locks with no restart. */
  test("renewing restores editing without a restart", async ({ page }) => {
    await setupGraceMock(page, { renewAfterChecks: 1 });
    await page.goto("/spending/budget");

    await expect(page.getByTestId("household-grace-banner")).toBeVisible();

    // The re-check runs on focus — which is exactly the moment somebody comes back from paying.
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));

    await expect(page.getByTestId("household-grace-banner")).toHaveCount(0);
    await expect(page.getByTestId("view-only-gate")).toHaveCount(0);
    expect(await commands(page)).toContain("household_recheck_access");
  });
});

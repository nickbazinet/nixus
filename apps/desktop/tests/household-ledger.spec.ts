import { test, expect, type Page } from "@playwright/test";

/**
 * Story 36.11: the existing money pages, read as the joint ledger.
 *
 * Every other spec in this suite mocks a NON-member, so the household variants of Accounts and
 * Budget are invisible in all of them. This one mocks a member with the household dataset OPEN,
 * which is the only state in which FR-11's joint wording, FR-14's row attribution and FR-44's
 * hidden statement import exist at all.
 *
 * The personal counterpart is asserted in the same file rather than trusted: "all existing
 * behaviour unchanged" is half of the acceptance criteria, and the cheapest proof is to open the
 * same two surfaces with the personal dataset active and find the Import CTAs where they were.
 */

type MockWindow = Record<string, unknown>;

const HOUSEHOLD_DATASET = "hh-ds";
const PERSONAL_DATASET = "cloud-1";

async function setupLedgerMock(page: Page, active: string) {
  await page.addInitScript((activeDataset: string) => {
    const w = window as unknown as MockWindow;
    const householdDataset = "hh-ds";
    const state = { active: activeDataset };

    const roster = {
      membership: {
        household: { household_id: "hh-1", name: "Our home", max_members: 2 },
        member_sub: "sub-me",
        members: [
          {
            member_sub: "sub-me",
            display_name: "Nicolas",
            status: "active",
            joined_at: "2026-11-01T00:00:00+00:00",
            grace_ends_at: null,
            removed_at: null,
            removal_reason: null,
          },
          {
            member_sub: "sub-partner",
            display_name: "Émilie",
            status: "active",
            joined_at: "2026-11-02T00:00:00+00:00",
            grace_ends_at: null,
            removed_at: null,
            removal_reason: null,
          },
        ],
      },
      pending_invites: [],
    };

    // `datetime('now')`'s form: UTC, no offset marker. Two hours back, so the cue is in hours.
    const twoHoursAgo = new Date(Date.now() - 2 * 3_600_000)
      .toISOString()
      .replace("T", " ")
      .slice(0, 19);

    const accounts = [
      {
        id: 1,
        name: "Joint Chequing",
        institution: "Desjardins",
        account_type: "chequing",
        currency: "CAD",
        balance_cents: 684_217,
        created_at: "2026-01-02T00:00:00+00:00",
        updated_at: new Date().toISOString(),
        share_with_household: false,
      },
      {
        id: 2,
        name: "Joint Visa",
        institution: "Desjardins",
        account_type: "credit_card",
        currency: "CAD",
        balance_cents: 121_488,
        created_at: "2026-01-02T00:00:00+00:00",
        updated_at: new Date().toISOString(),
        share_with_household: false,
      },
    ];

    w.__TAURI_INTERNALS__ = {
      transformCallback: (callback: unknown) => callback,
      unregisterCallback: () => {},
      convertFileSrc: (path: string) => path,
      invoke: (cmd: string, args: Record<string, unknown> = {}) => {
        if (cmd.startsWith("plugin:")) return Promise.resolve(null);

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
            return Promise.resolve({
              household_id: "hh-1",
              household_name: "Our home",
              member_status: "active",
              dataset_id: householdDataset,
              read_only: false,
              eligible: true,
              sync_ready: true,
              departure: null,
            });
          case "household_me":
            return Promise.resolve(roster);
          case "household_sent_invites":
            return Promise.resolve([]);
          case "household_row_attribution":
            return Promise.resolve(
              args.table === "accounts"
                ? [
                    {
                      row_id: 1,
                      member_sub: "sub-partner",
                      changed_at: twoHoursAgo,
                    },
                  ]
                : []
            );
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
          case "list_datasets":
            return Promise.resolve([
              {
                id: "cloud-1",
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
          case "get_accounts":
            return Promise.resolve(accounts);
          case "get_assets":
            return Promise.resolve([]);
          case "get_current_net_worth":
            return Promise.resolve({
              total_cents: 2_509_217,
              assets_cents: 2_509_217,
              liabilities_cents: 121_488,
              breakdown: [],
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
            return Promise.resolve([]);
          case "get_income_total":
            return Promise.resolve({ total_cents: 0 });
          case "get_spending_breakdown":
            return Promise.resolve([]);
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
  }, active);
}

test.describe("household view: the joint ledger", () => {
  test("Accounts reads as joint, with no way to import a statement", async ({
    page,
  }) => {
    await setupLedgerMock(page, HOUSEHOLD_DATASET);
    await page.goto("/wealth/accounts");

    // FR-11: the stat cards name what the figures are in a shared ledger.
    await expect(page.getByTestId("accounts-total")).toContainText(
      "Joint accounts"
    );
    await expect(page.getByTestId("accounts-debt-total")).toContainText(
      "Joint debts"
    );
    // The two personal-only splits are gone: a joint ledger asks what we hold, not how it divides.
    await expect(page.getByTestId("accounts-cash-total")).toHaveCount(0);
    await expect(page.getByTestId("accounts-investments-total")).toHaveCount(0);

    // The primary action, and the only one that creates a row here.
    await expect(page.getByTestId("add-account-button")).toContainText(
      "Add a joint account"
    );
    // FR-12/FR-44: absent, not refused.
    await expect(page.getByTestId("accounts-import-button")).toHaveCount(0);

    // FR-14: the row says who, beside the when.
    await expect(page.getByTestId("row-attribution").first()).toContainText(
      "by Émilie"
    );
  });

  test("Budget says what it contains and offers no statement import", async ({
    page,
  }) => {
    await setupLedgerMock(page, HOUSEHOLD_DATASET);
    await page.goto("/spending/budget");

    await expect(page.getByTestId("page-subtitle")).toContainText(
      "Joint spending plus anything one of you added from a personal card"
    );

    await page.getByTestId("add-transactions-trigger").click();
    const menu = page.getByTestId("add-transactions-menu");
    await expect(menu).toBeVisible();

    // FR-44: manual entry stays, the recurring backfill stays, statement import is gone.
    await expect(page.getByTestId("add-expense-manually-item")).toBeVisible();
    await expect(page.getByTestId("apply-recurring-item")).toBeVisible();
    await expect(page.getByTestId("import-statement-item")).toHaveCount(0);
  });

  test("personal view keeps every import route it had", async ({ page }) => {
    await setupLedgerMock(page, PERSONAL_DATASET);

    await page.goto("/wealth/accounts");
    await expect(page.getByTestId("accounts-import-button")).toBeVisible();
    await expect(page.getByTestId("accounts-cash-total")).toBeVisible();
    await expect(page.getByTestId("add-account-button")).toContainText(
      "Add an account"
    );
    // Nothing is attributed in a personal ledger, so no row grows a cue.
    await expect(page.getByTestId("row-attribution")).toHaveCount(0);

    await page.goto("/spending/budget");
    await page.getByTestId("add-transactions-trigger").click();
    await expect(page.getByTestId("import-statement-item")).toBeVisible();
  });
});

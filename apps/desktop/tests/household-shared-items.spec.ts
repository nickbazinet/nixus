import { test, expect, type Page } from "@playwright/test";

/**
 * Story 38.3: what my partner shares, view-only (FR-18, FR-20, UX-DR6, UX-DR8, UX-DR9).
 *
 * The mock is a member with the household dataset OPEN and a cache holding two members'
 * projections — the partner's TFSA, their student loan, their car and a stock holding inside a
 * shared account, plus one account of the signed-in member's own. Everything this spec asserts is
 * invisible in every other spec, which mocks a non-member.
 *
 * The personal counterpart is asserted too: a shared group must never appear in the personal
 * ledger, where those rows are the member's OWN editable accounts.
 */

type MockWindow = Record<string, unknown>;

const HOUSEHOLD_DATASET = "hh-ds";
const PERSONAL_DATASET = "cloud-1";

async function setupSharedItemsMock(
  page: Page,
  active: string,
  options: { offline?: boolean } = {}
) {
  await page.addInitScript(
    (setup: { activeDataset: string; offline: boolean }) => {
      const w = window as unknown as MockWindow;
      const householdDataset = "hh-ds";
      const state = { active: setup.activeDataset };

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

      // SQLite's `datetime('now')` form: UTC with no offset marker. Offline means the cache is as
      // old as the last successful fetch, and the row must say so rather than look current.
      const stamp = (minutes: number) =>
        new Date(Date.now() - minutes * 60_000)
          .toISOString()
          .replace("T", " ")
          .slice(0, 19);
      const asOf = setup.offline ? stamp(3 * 24 * 60) : stamp(12);

      const contributions = {
        member_sub: "sub-me",
        items: [
          {
            member_sub: "sub-partner",
            source_uuid: "11111111-1111-1111-1111-111111111111",
            kind: "account",
            name: "Émilie TFSA",
            item_type: "tfsa",
            institution: "Wealthsimple",
            currency: "CAD",
            balance_cents: 4_892_010,
            value_cents: null,
            as_of: asOf,
          },
          {
            member_sub: "sub-partner",
            source_uuid: "22222222-2222-2222-2222-222222222222",
            kind: "account",
            name: "Student loan",
            item_type: "student_loan",
            institution: "NSLSC",
            currency: "CAD",
            balance_cents: 940_000,
            value_cents: null,
            as_of: asOf,
          },
          {
            member_sub: "sub-partner",
            source_uuid: "33333333-3333-3333-3333-333333333333",
            kind: "passive_asset",
            name: "RAV4 2022",
            item_type: "vehicle",
            institution: null,
            currency: null,
            balance_cents: null,
            value_cents: 2_850_000,
            as_of: asOf,
          },
          {
            member_sub: "sub-partner",
            source_uuid: "44444444-4444-4444-4444-444444444444",
            kind: "passive_asset",
            name: "VFV holding",
            item_type: "stock",
            institution: null,
            currency: null,
            balance_cents: null,
            value_cents: 1_000_000,
            as_of: asOf,
          },
          {
            member_sub: "sub-me",
            source_uuid: "55555555-5555-5555-5555-555555555555",
            kind: "account",
            name: "Self-Managed TFSA",
            item_type: "tfsa",
            institution: "Wealthsimple",
            currency: "CAD",
            balance_cents: 11_744_593,
            value_cents: null,
            as_of: asOf,
          },
        ],
      };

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
      ];

      const assets = [
        {
          id: 10,
          name: "42 rue des Érables",
          asset_type: "real_estate",
          value_cents: 68_500_000,
          created_at: "2026-01-02T00:00:00+00:00",
          updated_at: new Date().toISOString(),
          account_id: null,
          share_with_household: false,
        },
      ];

      w.__TAURI_INTERNALS__ = {
        transformCallback: (callback: unknown) => callback,
        unregisterCallback: () => {},
        convertFileSrc: (path: string) => path,
        invoke: (cmd: string, args: Record<string, unknown> = {}) => {
          void args;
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
              return Promise.resolve([]);
            // The command answers the cache whether or not the fetch reached the store, which is
            // why the offline case is the same call with older stamps.
            case "household_contributions":
            case "household_contributions_refresh":
              return Promise.resolve(
                state.active === householdDataset
                  ? contributions
                  : { member_sub: null, items: [] }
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
              return Promise.resolve(assets);
            case "get_current_net_worth":
              return Promise.resolve({
                total_cents: 69_184_217,
                assets_cents: 69_184_217,
                liabilities_cents: 0,
                breakdown: [],
              });
            case "get_account_earmark_breakdown":
              return Promise.resolve(null);
            case "get_stock_holdings":
            case "get_recent_net_worth_snapshots":
              return Promise.resolve([]);
            default:
              return Promise.resolve(null);
          }
        },
      };
    },
    { activeDataset: active, offline: options.offline ?? false }
  );
}

test.describe("household view: what each member shares", () => {
  test("Accounts shows the partner's items view-only, dated, with the shared stat cards", async ({
    page,
  }) => {
    await setupSharedItemsMock(page, HOUSEHOLD_DATASET);
    await page.goto("/wealth/accounts");

    const groups = page.getByTestId("shared-accounts-group");
    await expect(groups).toHaveCount(2);

    // UX-DR6: the partner's group names them, says it is view-only, and dates every row.
    const partner = groups.first();
    await expect(partner).toContainText("Shared by Émilie");
    await expect(partner).toContainText("View only");
    await expect(partner).toContainText("Émilie TFSA");
    await expect(partner).toContainText("Student loan");
    await expect(partner.getByTestId("shared-as-of").first()).toContainText(
      "12 minutes ago"
    );
    // The lock replaces the menu: there is no `···` and nothing to click on a shared row.
    await expect(partner.getByTestId("shared-item-lock").first()).toBeVisible();
    await expect(
      partner.getByRole("img", { name: "View only" }).first()
    ).toBeVisible();
    await expect(partner.getByRole("button")).toHaveCount(0);

    // "Shared by you" states where the item can actually be edited.
    const mine = groups.last();
    await expect(mine).toContainText("Shared by you");
    await expect(mine).toContainText("Self-Managed TFSA");
    await expect(mine.getByTestId("shared-edit-in-me")).toContainText(
      "Me → Accounts"
    );

    // UX-DR8: the two shared stat cards, each split per member.
    await expect(page.getByTestId("accounts-shared-total")).toContainText(
      "Shared by members"
    );
    await expect(page.getByTestId("accounts-shared-split")).toContainText(
      "48,920.10"
    );
    await expect(page.getByTestId("accounts-shared-split")).toContainText(
      "117,445.93"
    );
    await expect(page.getByTestId("accounts-shared-debt-total")).toContainText(
      "Shared debts"
    );
    await expect(page.getByTestId("accounts-shared-debt-total")).toContainText(
      "9,400.00"
    );
  });

  test("Assets shows shared things with a lock, no itemized holdings, and a By type | By who donut", async ({
    page,
  }) => {
    await setupSharedItemsMock(page, HOUSEHOLD_DATASET);
    await page.goto("/wealth/assets");

    const shared = page.getByTestId("shared-assets-group");
    await expect(shared).toHaveCount(1);
    await expect(shared).toContainText("Shared by Émilie");
    await expect(shared).toContainText("RAV4 2022");
    await expect(shared.getByTestId("shared-as-of")).toContainText(
      "12 minutes ago"
    );
    await expect(shared.getByTestId("shared-item-lock")).toBeVisible();
    // A holding inside a shared account is not itemized (UX-DR9).
    await expect(page.getByText("VFV holding")).toHaveCount(0);

    // UX-DR9's segmented toggle, and the two readings of the same card.
    const toggle = page.getByTestId("assets-donut-view");
    await expect(toggle).toBeVisible();
    await expect(page.getByTestId("assets-donut")).toContainText("Real estate");

    await page.getByTestId("assets-donut-view-who").click();
    await expect(page.getByTestId("assets-donut")).toContainText("Joint");
    await expect(page.getByTestId("assets-donut")).toContainText("Your shares");
    await expect(page.getByTestId("assets-donut")).toContainText(
      "Émilie's shares"
    );
  });

  test("offline, the cached items state their honest age", async ({ page }) => {
    await setupSharedItemsMock(page, HOUSEHOLD_DATASET, { offline: true });
    await page.goto("/wealth/accounts");

    const partner = page.getByTestId("shared-accounts-group").first();
    await expect(partner).toContainText("Émilie TFSA");
    // Three days old, and it says three days old: the cache is never redated by being read.
    await expect(partner.getByTestId("shared-as-of").first()).toContainText(
      "3 days ago"
    );
  });

  test("the personal ledger shows no shared group at all", async ({ page }) => {
    await setupSharedItemsMock(page, PERSONAL_DATASET);

    await page.goto("/wealth/accounts");
    await expect(page.getByTestId("shared-accounts-group")).toHaveCount(0);
    await expect(page.getByTestId("accounts-shared-total")).toHaveCount(0);

    await page.goto("/wealth/assets");
    await expect(page.getByTestId("shared-assets-group")).toHaveCount(0);
    await expect(page.getByTestId("assets-donut-view")).toHaveCount(0);
  });
});

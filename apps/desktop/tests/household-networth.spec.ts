import { test, expect, type Page } from "@playwright/test";

/**
 * Story 38.4: the household's net worth, split into three sections, with history (FR-21, FR-22,
 * FR-23, UX-DR10, mockup `04-hh-networth`).
 *
 * The mock is a member with the household dataset OPEN: joint rows of its own, a cache holding
 * both members' shared items, and a `get_current_net_worth` that answers the way Rust does in a
 * shared ledger — the joint figures plus one NET figure per member. The spec's central assertion
 * is the one the acceptance criterion makes: the three section subtotals sum to the hero total.
 *
 * The personal counterpart is asserted in the same file, because "your personal net worth does not
 * change" is only a claim if the personal page is still exactly itself.
 */

type MockWindow = Record<string, unknown>;

const HOUSEHOLD_DATASET = "hh-ds";
const PERSONAL_DATASET = "cloud-1";

/** Joint: 25,092.17 cash + 685,000.00 home − 412,380.55 mortgage = 296,496.74 (the mockup's). */
const JOINT_CENTS = 2_509_217 + 68_500_000 - 41_238_055;
const MY_SHARE_CENTS = 13_844_593;
const PARTNER_SHARE_CENTS = 6_802_010;
const TOTAL_CENTS = JOINT_CENTS + MY_SHARE_CENTS + PARTNER_SHARE_CENTS;

async function setupNetWorthMock(page: Page, active: string) {
  await page.addInitScript(
    (setup: {
      activeDataset: string;
      joint: number;
      mine: number;
      partner: number;
      total: number;
    }) => {
      const w = window as unknown as MockWindow;
      const householdDataset = "hh-ds";
      const state = { active: setup.activeDataset };
      const inHousehold = () => state.active === householdDataset;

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

      // SQLite's `datetime('now')` form: UTC with no offset marker.
      const asOf = new Date(Date.now() - 12 * 60_000)
        .toISOString()
        .replace("T", " ")
        .slice(0, 19);

      const contributions = {
        member_sub: "sub-me",
        items: [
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
          {
            member_sub: "sub-me",
            source_uuid: "66666666-6666-6666-6666-666666666666",
            kind: "passive_asset",
            name: "GLI 2019",
            item_type: "vehicle",
            institution: null,
            currency: null,
            balance_cents: null,
            value_cents: 2_100_000,
            as_of: asOf,
          },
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
        ],
      };

      const accounts = [
        {
          id: 1,
          name: "Joint Chequing",
          institution: "Desjardins",
          account_type: "chequing",
          currency: "CAD",
          balance_cents: 2_509_217,
          created_at: "2026-01-02T00:00:00+00:00",
          updated_at: new Date().toISOString(),
          share_with_household: false,
        },
        {
          id: 2,
          name: "Mortgage",
          institution: "Desjardins",
          account_type: "mortgage",
          currency: "CAD",
          balance_cents: 41_238_055,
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

      // The household breakdown is ADDITIVE: an older reader parses the buckets and ignores it.
      const householdBreakdown = JSON.stringify({
        cash_cents: 2_509_217,
        crypto_cents: 0,
        housing_cents: 68_500_000,
        tfsa_cents: 0,
        rrsp_cents: 0,
        fhsa_cents: 0,
        non_registered_cents: 0,
        business_cents: 0,
        vehicles_cents: 0,
        stock_cents: 0,
        other_cents: 0,
        household: {
          joint_cents: setup.joint,
          members: [
            { member_sub: "sub-me", net_cents: setup.mine },
            { member_sub: "sub-partner", net_cents: setup.partner },
          ],
        },
      });

      const history = [
        {
          id: 1,
          total_cents: setup.total - 4_120_830,
          snapshot_date: "2026-11-02",
          breakdown_json: householdBreakdown,
          created_at: "2026-11-02T00:00:00+00:00",
        },
        {
          id: 2,
          total_cents: setup.total,
          snapshot_date: "2026-12-02",
          breakdown_json: householdBreakdown,
          created_at: "2026-12-02T00:00:00+00:00",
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
            case "household_contributions":
            case "household_contributions_refresh":
              return Promise.resolve(
                inHousehold()
                  ? contributions
                  : { member_sub: null, items: [] }
              );
            case "get_active_dataset_id":
              return Promise.resolve(state.active);
            case "get_active_profile":
              return Promise.resolve({
                dataset_id: state.active,
                kind: inHousehold()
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
            // The command passes the members' shares IN only in household scope, which is why the
            // personal answer names no member at all (FR-21).
            case "get_current_net_worth":
              return Promise.resolve(
                inHousehold()
                  ? {
                      total_cents: setup.total,
                      cash_cents: 2_509_217,
                      investments_cents: 0,
                      assets_cents: 68_500_000,
                      liabilities_cents: 41_238_055,
                      members: [
                        { member_sub: "sub-me", net_cents: setup.mine },
                        { member_sub: "sub-partner", net_cents: setup.partner },
                      ],
                    }
                  : {
                      total_cents: setup.joint,
                      cash_cents: 2_509_217,
                      investments_cents: 0,
                      assets_cents: 68_500_000,
                      liabilities_cents: 41_238_055,
                      members: [],
                    }
              );
            case "get_net_worth_history":
              return Promise.resolve(history);
            case "get_net_worth_change":
              return Promise.resolve({
                absolute_change_cents: 4_120_830,
                percentage_change: 8.9,
                direction: "up",
              });
            case "get_yearly_summary":
              return Promise.resolve(null);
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
    {
      activeDataset: active,
      joint: JOINT_CENTS,
      mine: MY_SHARE_CENTS,
      partner: PARTNER_SHARE_CENTS,
      total: TOTAL_CENTS,
    }
  );
}

/** The dollars-and-cents string the UI renders for a cent amount, sign stripped. */
function money(cents: number): string {
  return Math.abs(cents / 100).toLocaleString("en-US", {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  });
}

test.describe("household view: net worth", () => {
  test("shows one total split into Joint, your shares and the partner's", async ({
    page,
  }) => {
    await setupNetWorthMock(page, HOUSEHOLD_DATASET);
    await page.goto("/wealth/net-worth");

    await expect(page.locator("[data-surface-heading]")).toContainText(
      "Household net worth"
    );
    await expect(page.getByTestId("page-subtitle")).toContainText(
      "including what each of you chose to share"
    );
    await expect(page.getByTestId("net-worth-total")).toContainText(
      money(TOTAL_CENTS)
    );

    // FR-23 on the surface: one snapshot a day for the whole household.
    await expect(page.getByTestId("household-net-worth-caption")).toContainText(
      "One snapshot per day for the whole household"
    );

    // FR-22: three sections, and their subtotals add up to the hero figure above them.
    const sections = page.getByTestId("household-net-worth-sections");
    await expect(sections).toBeVisible();
    await expect(
      page.getByTestId("household-net-worth-joint-subtotal")
    ).toContainText(money(JOINT_CENTS));
    await expect(
      page.getByTestId("household-net-worth-mine-subtotal")
    ).toContainText(money(MY_SHARE_CENTS));
    await expect(
      page.getByTestId("household-net-worth-member-subtotal")
    ).toContainText(money(PARTNER_SHARE_CENTS));

    await expect(sections).toContainText("Joint");
    await expect(sections).toContainText("Your shares");
    await expect(sections).toContainText("Émilie's shares");
    await expect(sections).toContainText("Self-Managed TFSA");
    await expect(sections).toContainText("Émilie TFSA");

    // UX-DR6: the partner's figures are as old as their last published projection.
    await expect(
      page.getByTestId("household-net-worth-member-as-of")
    ).toContainText("12 minutes ago");

    // The way to change what is shared lives on the card that shows it.
    const choose = page.getByTestId("household-net-worth-choose-shares");
    await expect(choose).toContainText("Choose what you share");
    await expect(choose).toHaveAttribute("href", "/settings/household");

    // FR-21, stated where both figures are in play.
    await expect(
      page.getByTestId("household-net-worth-personal-note")
    ).toContainText("Your personal net worth doesn't change");
  });

  test("the history chart is the household's own, unchanged in shape", async ({
    page,
  }) => {
    await setupNetWorthMock(page, HOUSEHOLD_DATASET);
    await page.goto("/wealth/net-worth");

    // The same hero card, the same period tabs, the same trend line: 38.4 adds sections under it
    // and changes nothing about it.
    await expect(page.getByTestId("period-tabs")).toBeVisible();
    await expect(page.getByTestId("net-worth-trend")).toContainText("Up");
    await expect(page.getByTestId("empty-net-worth")).toHaveCount(0);
  });

  test("the personal page is untouched: no sections, no shares, its own total", async ({
    page,
  }) => {
    await setupNetWorthMock(page, PERSONAL_DATASET);
    await page.goto("/wealth/net-worth");

    await expect(page.locator("[data-surface-heading]")).toHaveText("Net worth");
    await expect(page.getByTestId("net-worth-total")).toContainText(
      money(JOINT_CENTS)
    );
    await expect(
      page.getByTestId("household-net-worth-sections")
    ).toHaveCount(0);
    await expect(
      page.getByTestId("household-net-worth-personal-note")
    ).toHaveCount(0);
    await expect(page.getByTestId("household-net-worth-caption")).toHaveCount(0);
    // The personal composition cards are the personal page's own answer and stay there.
    await expect(page.getByTestId("net-worth-holdings")).toBeVisible();
    await expect(page.getByTestId("net-worth-debts")).toBeVisible();
    await expect(page.getByText("Émilie TFSA")).toHaveCount(0);
  });
});

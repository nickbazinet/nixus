import { test, expect, type Page } from "@playwright/test";

/**
 * Story 40.5 / HD-13: the household journeys the release gate names, end to end over mocked IPC.
 *
 * The per-surface specs (`household-settings`, `household-shared-items`, `household-grace`,
 * `household-leave`, …) each prove one screen in depth. This file proves the SEQUENCES a couple
 * actually walks — create → invite → accept, share, assign, move review, grace, leave → copy —
 * because a gate that only ever checks screens in isolation cannot say the journey works.
 *
 * One mock serves every journey: the commands that change state really change it, since each of
 * these flows re-reads the household family right after writing it. Two mocked "states" stand in
 * for the two people (the inviter, then the invitee), which is the only way a single process can
 * walk an invitation from both ends.
 */

type MockWindow = Record<string, unknown>;

const HOUSEHOLD_DATASET = "hh-ds";
const COPY_DATASET = "copy-1";
const HOUSEHOLD_NAME = "Our home";

interface JourneyMockOptions {
  /** The dataset the app opens in. The household one puts the shell in household view. */
  active?: string;
  /** `null` for somebody in no household yet (the person who is about to create one). */
  memberStatus?: string | null;
  /** The signed-in member holds a read-only session (HD-9's lapsed week). */
  readOnly?: boolean;
  /** The other member's status: `grace` is what draws the partner's banner. */
  partnerStatus?: string | null;
  /** An invitation addressed to the signed-in person, for the Today callout. */
  invitePending?: boolean;
}

async function setupJourneyMock(page: Page, options: JourneyMockOptions = {}) {
  await page.addInitScript((opts: JourneyMockOptions) => {
    const w = window as unknown as MockWindow;
    const calls: { cmd: string; args: Record<string, unknown> }[] = [];
    w.__MOCK_CALLS__ = calls;

    const householdDataset = "hh-ds";
    const personalDataset = "cloud-1";
    const copyDataset = "copy-1";

    const state = {
      active: opts.active ?? personalDataset,
      memberStatus: opts.memberStatus === undefined ? null : opts.memberStatus,
      householdName: "Our home",
      readOnly: opts.readOnly === true,
      partnerStatus: opts.partnerStatus === undefined ? null : opts.partnerStatus,
      pendingForMe: opts.invitePending === true,
      sent: [] as Record<string, unknown>[],
      members: [] as Record<string, unknown>[],
      departure: null as Record<string, unknown> | null,
      copyExists: false,
      accountShared: false,
      assigned: [] as Record<string, unknown>[],
    };

    const status = () => ({
      household_id: state.memberStatus === null ? null : "hh-1",
      household_name: state.memberStatus === null ? null : state.householdName,
      member_status: state.memberStatus,
      dataset_id: state.memberStatus === null ? null : householdDataset,
      read_only: state.readOnly,
      access: state.readOnly ? "read_only" : "read_write",
      grace_ends_at: state.memberStatus === "grace" ? "2026-12-08T00:00:00Z" : null,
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
      departure: state.departure,
    });

    const me = () => ({
      membership:
        state.memberStatus === null
          ? null
          : {
              household: {
                household_id: "hh-1",
                name: state.householdName,
                status: "active",
                max_members: 2,
                version: 2,
                created_at: "2026-12-02T10:00:00Z",
              },
              member_sub: "sub-1",
              members: state.members,
            },
      pending_invites: state.pendingForMe
        ? [
            {
              invite_id: "inv-in",
              household_id: "hh-9",
              household_name: "Our home",
              inviter_display_name: "Émilie",
              email: null,
              created_at: "2026-12-02T10:00:00Z",
              expires_at: "2026-12-09T10:00:00Z",
            },
          ]
        : [],
    });

    const datasets = () => {
      const rows: Record<string, unknown>[] = [
        {
          id: personalDataset,
          label: "me@example.com",
          kind: "cloud-linked",
          cognito_sub: "sub-1",
          linked_from: null,
          household_copy: false,
          is_default: false,
          created_at: "2026-01-02T00:00:00+00:00",
        },
      ];
      if (state.memberStatus !== null) {
        rows.push({
          id: householdDataset,
          label: state.householdName,
          kind: { household: { household_id: "hh-1" } },
          cognito_sub: "sub-1",
          linked_from: null,
          household_copy: false,
          is_default: false,
          created_at: "2026-01-03T00:00:00+00:00",
        });
      }
      if (state.copyExists) {
        rows.push({
          id: copyDataset,
          label: "Our home — copy, 2026-12-02",
          kind: "local",
          cognito_sub: null,
          linked_from: householdDataset,
          household_copy: true,
          is_default: false,
          created_at: "2026-12-02T20:00:00+00:00",
        });
      }
      return rows;
    };

    const account = () => ({
      id: 1,
      name: "Joint Chequing",
      institution: "Desjardins",
      account_type: "chequing",
      currency: "CAD",
      balance_cents: 684_217,
      created_at: "2026-01-02T00:00:00+00:00",
      updated_at: "2026-12-01T00:00:00+00:00",
      share_with_household: state.accountShared,
    });

    const groups = [
      {
        id: 1,
        name: "Essentials",
        sort_order: 0,
        created_at: "2026-01-02T00:00:00+00:00",
      },
    ];
    const categories = [
      {
        id: 1,
        group_id: 1,
        name: "Groceries",
        target_cents: 70_000,
        sort_order: 0,
        created_at: "2026-01-02T00:00:00+00:00",
      },
    ];
    const expenses = [
      {
        id: 501,
        merchant: "IGA #8123",
        amount_cents: 12_345,
        budget_category_id: 1,
        account_id: 1,
        date: "2026-12-01",
        source: "manual",
        created_at: "2026-12-01T18:00:00+00:00",
      },
    ];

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
          case "household_recheck_access":
            return Promise.resolve(status());
          case "household_me":
            return Promise.resolve(me());
          case "household_sent_invites":
            return Promise.resolve(state.sent);
          case "household_create":
            state.memberStatus = "active";
            state.householdName = String(args.name ?? "Our home");
            state.members = [
              {
                member_sub: "sub-1",
                display_name: String(args.display_name ?? "Nicolas"),
                status: "active",
                joined_at: "2026-12-02T10:00:00Z",
                grace_ends_at: null,
                removed_at: null,
                removal_reason: null,
              },
            ];
            return Promise.resolve(status());
          case "household_invite":
            return Promise.resolve({
              invite_id: "inv-1",
              household_id: "hh-1",
              household_name: state.householdName,
              inviter_display_name: "Nicolas",
              email: null,
              created_at: "2026-12-02T10:00:00Z",
              expires_at: "2026-12-09T10:00:00Z",
            });
          case "household_remember_invite":
            state.sent = [
              {
                invite_id: String(args.invite_id),
                household_id: "hh-1",
                email: String(args.email),
                expires_at: String(args.expires_at),
              },
            ];
            return Promise.resolve(state.sent);
          case "household_forget_invite":
            state.sent = [];
            return Promise.resolve(state.sent);
          case "household_accept":
            state.memberStatus = "active";
            state.pendingForMe = false;
            return Promise.resolve(status());
          case "household_decline":
            state.pendingForMe = false;
            return Promise.resolve(status());
          case "household_leave":
            // HD-10 as the command does it: the membership ends, the copy exists, and the
            // marker is what the notice is read from.
            state.memberStatus = null;
            state.copyExists = true;
            state.departure = {
              copy_dataset_id: copyDataset,
              household_name: "Our home",
              copy_label: "Our home — copy, 2026-12-02",
            };
            return Promise.resolve(status());
          case "household_dismiss_departure":
            state.departure = null;
            return Promise.resolve(status());
          case "set_account_share_with_household":
            state.accountShared = args.share_with_household === true;
            return Promise.resolve(account());
          case "household_moving_items":
            return Promise.resolve([]);
          case "household_move_review":
            return Promise.resolve({
              kind: "account",
              item_id: 1,
              name: "Joint Chequing",
              institution: "Desjardins",
              item_type: "chequing",
              currency: "CAD",
              amount_cents: 684_217,
              counts: {
                transactions: 412,
                income_entries: 8,
                recurring_items: 3,
                holdings: 0,
              },
              categories: [
                {
                  personal_name: "Groceries",
                  household_name: "Groceries",
                  household_identity: "groceries",
                  creates_category: false,
                  transactions: 118,
                },
              ],
              transfer_partners: [{ account_name: "Savings", transfers: 6 }],
              blocked_by_projects: [],
              already_moving: false,
            });
          case "household_budget_categories":
            return Promise.resolve([
              { name: "Groceries", group_name: "Essentials", identity: "groceries" },
            ]);
          case "household_assigned_expenses":
            return Promise.resolve(state.assigned);
          case "household_assign_expenses":
            state.assigned = [{ expense_id: 501, category_name: "Groceries" }];
            return Promise.resolve(1);
          case "list_datasets":
            return Promise.resolve(datasets());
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
          case "get_profile_source":
            return Promise.resolve({ kind: "cloud", source_key: "sub-1" });
          case "get_user_profile":
            return Promise.resolve({
              source_key: "sub-1",
              first_name: "Nicolas",
              last_name: "Bazinet",
              birth_date: null,
              income_bracket: null,
              income_bracket_currency: null,
              country_code: "CA",
              subdivision_code: null,
              created_at: "2026-01-01T00:00:00Z",
              updated_at: "2026-01-01T00:00:00Z",
            });
          case "sync_status":
            return Promise.resolve({
              state: "idle",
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
          case "get_accounts":
            return Promise.resolve([account()]);
          case "get_budget_groups":
          case "get_budget_groups_for_month":
            return Promise.resolve(groups);
          case "get_all_budget_categories":
          case "get_budget_categories":
            return Promise.resolve(categories);
          case "get_budget_status":
            return Promise.resolve(
              categories.map((category) => ({
                id: category.id,
                group_id: category.group_id,
                name: category.name,
                target_cents: category.target_cents,
                spent_cents: 12_345,
                is_deleted: false,
              }))
            );
          case "get_budget_summary":
            return Promise.resolve({
              total_target_cents: 70_000,
              total_spent_cents: 12_345,
              remaining_cents: 57_655,
              category_count: 1,
            });
          case "get_expenses":
            return Promise.resolve(expenses);
          case "get_current_net_worth":
            return Promise.resolve({
              total_cents: 684_217,
              assets_cents: 684_217,
              liabilities_cents: 0,
              breakdown: [],
            });
          case "get_income_total":
            return Promise.resolve({ total_cents: 0 });
          case "get_account_earmark_breakdown":
            return Promise.resolve(null);
          default:
            // Every other surface query answers nothing, like the per-surface household specs:
            // these journeys are about the household controls, and an empty ledger around them
            // is enough for all of them.
            return Promise.resolve(null);
        }
      },
    };
  }, options);
}

function commandNames(page: Page) {
  return page.evaluate(() =>
    (
      (window as unknown as Record<string, unknown>).__MOCK_CALLS__ as {
        cmd: string;
      }[]
    ).map((call) => call.cmd)
  );
}

test.describe("household journeys (HD-13 release gate)", () => {
  test("create → invite, and the invitee accepts", async ({ page }) => {
    // State one: the person who has no household yet.
    await setupJourneyMock(page);
    await page.goto("/settings/household");

    await page.getByTestId("household-create-open").click();
    await page.getByTestId("household-name-input").fill(HOUSEHOLD_NAME);
    await page.getByTestId("household-create-submit").click();

    await expect(page.getByTestId("household-name")).toHaveText(HOUSEHOLD_NAME);

    await page
      .getByTestId("household-invite-email")
      .fill("partner@example.com");
    await page.getByTestId("household-invite-submit").click();
    await expect(page.getByTestId("household-pending-invite")).toContainText(
      "partner@example.com"
    );

    // State two: the invitee, on their own computer, with that invitation waiting.
    await setupJourneyMock(page, { invitePending: true });
    await page.goto("/");

    await expect(page.getByTestId("household-invite-callout")).toContainText(
      HOUSEHOLD_NAME
    );
    await page.getByTestId("household-review-invite").click();
    await page.getByTestId("household-join-submit").click();

    // Joined: the switcher is the proof, because it only exists for a member.
    await expect(page.getByTestId("household-switcher-household")).toContainText(
      HOUSEHOLD_NAME
    );
    expect(await commandNames(page)).toContain("household_accept");
  });

  test("shares an account, then reads the move review before confirming", async ({
    page,
  }) => {
    await setupJourneyMock(page, { memberStatus: "active" });
    await page.goto("/wealth/accounts");

    await page.getByTestId("account-row-menu").first().click();

    // FR-17: the toggle names the household and keeps its menu open, so the member can read it.
    const toggle = page.getByTestId("account-share-toggle");
    await expect(toggle).toBeVisible();
    await toggle.getByTestId("account-share-toggle-switch").click();
    await expect(
      toggle.getByTestId("account-share-toggle-switch")
    ).toHaveAttribute("aria-checked", "true");

    // FR-29/FR-30: the review states what moves before anything does.
    await page.getByTestId("move-to-household-button").click();
    const review = page.getByTestId("move-to-household-dialog");
    await expect(review).toBeVisible();
    await expect(review).toContainText("Joint Chequing");
    await expect(page.getByTestId("move-count-tiles")).toContainText("412");
    await expect(page.getByTestId("move-category-map")).toContainText("Groceries");
    await expect(page.getByTestId("confirm-move-to-household")).toBeEnabled();

    // It STAYS. The dialog used to be a child of the overflow menu, so the menu closing behind it
    // unmounted it a beat later — the member saw the review flash past. There is nothing to read in
    // a dialog that is gone, so this waits well past the menu's close animation.
    await page.waitForTimeout(2_000);
    await expect(review).toBeVisible();
    await expect(page.getByTestId("move-count-tiles")).toContainText("412");

    // Nothing is published by reading: the confirmation is a separate, deliberate act.
    expect(await commandNames(page)).not.toContain("household_move_item");

    // And the review the member read is the one that can be confirmed.
    await page.getByTestId("confirm-move-to-household").click();
    await expect(review).toBeHidden();
    expect(await commandNames(page)).toContain("household_move_item");
  });

  test("assigns a personal expense to the household budget", async ({ page }) => {
    await setupJourneyMock(page, { memberStatus: "active" });
    await page.goto("/spending/budget");

    await page.getByTestId("expand-all-groups").click();
    await page
      .getByTestId("budget-status-row")
      .first()
      .getByTestId("category-expand-toggle")
      .click();

    await page.getByTestId("expense-row").first().getByTestId("expense-row-menu").click();
    await page.getByTestId("add-to-household").click();

    const dialog = page.getByTestId("add-to-household-dialog");
    await expect(dialog).toBeVisible();
    await expect(page.getByTestId("add-to-household-summary")).toContainText(
      "IGA #8123"
    );
    // FR-24: the matching household category is pre-chosen and says so.
    await expect(page.getByTestId("same-name-chip")).toBeVisible();

    await page.getByTestId("confirm-add-to-household").click();

    await expect(dialog).toHaveCount(0);
    expect(await commandNames(page)).toContain("household_assign_expenses");
  });

  test("the grace banner reads for the lapsed member and for the partner", async ({
    page,
  }) => {
    // The lapsed member, in the household view: caution banner, locked actions.
    await setupJourneyMock(page, {
      active: HOUSEHOLD_DATASET,
      memberStatus: "grace",
      readOnly: true,
    });
    await page.goto("/spending/budget");

    const banner = page.getByTestId("household-grace-banner");
    await expect(banner).toContainText(HOUSEHOLD_NAME);
    await expect(page.getByTestId("household-grace-renew")).toBeVisible();
    await expect(page.getByTestId("view-only-gate").first()).toHaveAttribute(
      "aria-disabled",
      "true"
    );

    // The partner of a lapsed member: informed, dismissible, and told no reason.
    await setupJourneyMock(page, {
      active: HOUSEHOLD_DATASET,
      memberStatus: "active",
      partnerStatus: "grace",
    });
    await page.goto("/");

    const partnerBanner = page.getByTestId("household-grace-partner-banner");
    await expect(partnerBanner).toContainText("Émilie");
    await expect(page.getByTestId("household-grace-banner")).toHaveCount(0);
    await expect(page.getByTestId("view-only-gate")).toHaveCount(0);
  });

  test("leaving ends the membership and offers the copy", async ({ page }) => {
    await setupJourneyMock(page, { memberStatus: "active" });
    await page.goto("/settings/household");

    await page.getByTestId("household-leave-open").click();
    await expect(page.getByTestId("household-leave-dialog")).toBeVisible();
    await page.getByTestId("household-leave-submit").click();

    const notice = page.getByTestId("household-departure-notice");
    await expect(notice).toContainText("Our home — copy, 2026-12-02");

    await page.getByTestId("household-departure-open").click();

    await expect(notice).toHaveCount(0);
    const selected = await page.evaluate(
      () =>
        (
          (window as unknown as Record<string, unknown>).__MOCK_CALLS__ as {
            cmd: string;
            args: Record<string, unknown>;
          }[]
        ).filter((call) => call.cmd === "select_dataset")[0]?.args.dataset_id
    );
    expect(selected).toBe(COPY_DATASET);
  });
});

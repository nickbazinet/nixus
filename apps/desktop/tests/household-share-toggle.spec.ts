import { test, expect, type Page } from "@playwright/test";

/**
 * The row menu's "Share with household" switch, pressed for real in a real menu popup.
 *
 * The component tests render the switch on its own; this is the only place it lives inside the
 * Accounts row's dropdown, which is where a click that a menu swallows would go unnoticed.
 */
async function setup(page: Page) {
  await page.addInitScript(() => {
    const w = window as unknown as Record<string, unknown>;
    const calls: { cmd: string; args: unknown }[] = [];
    w.__calls = calls;

    const account = {
      id: 7,
      name: "Auto REER",
      institution: "Desjardins",
      account_type: "rrsp",
      currency: "CAD",
      balance_cents: 3_606_633,
      created_at: "2026-01-02T00:00:00+00:00",
      updated_at: new Date().toISOString(),
      share_with_household: false,
    };

    const roster = {
      membership: {
        household: { household_id: "hh-1", name: "Our home", max_members: 2 },
        member_sub: "sub-me",
        members: [
          { member_sub: "sub-me", display_name: "Nicolas", status: "active", joined_at: "2026-11-01T00:00:00+00:00", grace_ends_at: null, removed_at: null, removal_reason: null },
          { member_sub: "sub-p", display_name: "Émilie", status: "active", joined_at: "2026-11-02T00:00:00+00:00", grace_ends_at: null, removed_at: null, removal_reason: null },
        ],
      },
      pending_invites: [],
    };

    w.__TAURI_INTERNALS__ = {
      transformCallback: (callback: unknown) => callback,
      unregisterCallback: () => {},
      convertFileSrc: (path: string) => path,
      invoke: (cmd: string, args: Record<string, unknown> = {}) => {
        if (cmd.startsWith("plugin:")) return Promise.resolve(null);
        calls.push({ cmd, args });

        switch (cmd) {
          case "set_account_share_with_household":
            account.share_with_household = Boolean(args.share_with_household);
            return Promise.resolve({ ...account });
          case "get_accounts":
            return Promise.resolve([{ ...account }]);
          case "household_status":
            return Promise.resolve({
              household_id: "hh-1",
              household_name: "Our home",
              member_status: "active",
              dataset_id: "hh-ds",
              read_only: false,
              eligible: true,
              sync_ready: true,
              departure: null,
            });
          case "household_me":
            return Promise.resolve(roster);
          case "household_sent_invites":
            return Promise.resolve([]);
          case "get_billing_entitlement":
            return Promise.resolve({ established: false, tier: null, capabilities: [] });
          case "check_picker_gate":
            return Promise.resolve({ needs_picker: false });
          case "check_onboarding_status":
            return Promise.resolve({ needs_onboarding: false });
          case "get_active_dataset_id":
            return Promise.resolve("cloud-1");
          case "get_active_profile":
            return Promise.resolve({ dataset_id: "cloud-1", kind: "cloud-linked", label: "me@example.com", is_signed_in: true });
          case "list_datasets":
            return Promise.resolve([
              { id: "cloud-1", label: "me@example.com", kind: "cloud-linked", cognito_sub: "sub-1", linked_from: null, is_default: false, created_at: "2026-01-02T00:00:00+00:00" },
              { id: "hh-ds", label: "Our home", kind: { household: { household_id: "hh-1" } }, cognito_sub: "sub-1", linked_from: null, is_default: false, created_at: "2026-01-03T00:00:00+00:00" },
            ]);
          case "get_assets":
          case "get_recent_net_worth_snapshots":
            return Promise.resolve([]);
          case "get_current_net_worth":
            return Promise.resolve({ total_cents: 0, assets_cents: 0, liabilities_cents: 0, breakdown: [] });
          default:
            return Promise.resolve(null);
        }
      },
    };
  });
}

test("pressing the switch in the row menu shares the account and shows the chip", async ({ page }) => {
  await setup(page);
  await page.goto("/wealth/accounts");

  await page.getByTestId("account-row-menu").first().click();
  const toggle = page.getByTestId("account-share-toggle-switch").first();
  await expect(toggle).toBeVisible();
  await expect(toggle).not.toBeChecked();

  await toggle.click();

  await expect
    .poll(async () =>
      page.evaluate(() =>
        ((window as unknown as { __calls: { cmd: string }[] }).__calls).filter(
          (call) => call.cmd === "set_account_share_with_household"
        ).length
      )
    )
    .toBe(1);
  await expect(toggle).toBeChecked();
  await expect(page.getByTestId("shared-with-household-chip")).toBeVisible();

  // And back: the switch has to move the second time too, not only the first.
  await toggle.click();
  await expect(toggle).not.toBeChecked();
  await expect(page.getByTestId("shared-with-household-chip")).toHaveCount(0);
});

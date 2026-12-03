import { test, expect, type Page } from "@playwright/test";

type MockWindow = Record<string, unknown>;

const HOUSEHOLD_DATASET = "hh-ds";
const PERSONAL_DATASET = "cloud-1";

interface SettingsMockOptions {
  /** `null` for somebody in no household. */
  memberStatus?: string | null;
  /** Whether the plan grants `household_net_worth` (FR-2). */
  eligible?: boolean;
  /** Whether this computer's personal sync is linked and healthy (FR-3). */
  syncReady?: boolean;
  /** An invitation addressed to the signed-in person, for the Today callout. */
  invitePending?: boolean;
}

/**
 * The shell mock for Settings › Household (Story 36.10).
 *
 * `household_create`, `household_invite`, `household_remember_invite` and their undo really do
 * move the mock's state, because every one of them is followed by a re-read: the hooks invalidate
 * the whole `household` family, so a stubbed constant would make the second half of each flow
 * (landing on the invite card, the pending row appearing, the row disappearing again) untestable.
 */
async function setupMock(page: Page, options: SettingsMockOptions = {}) {
  await page.addInitScript((opts: SettingsMockOptions) => {
    const w = window as unknown as MockWindow;
    const calls: { cmd: string; args: Record<string, unknown> }[] = [];
    w.__MOCK_CALLS__ = calls;

    const householdDataset = "hh-ds";
    const personalDataset = "cloud-1";

    const state = {
      active: personalDataset,
      memberStatus:
        opts.memberStatus === undefined ? null : opts.memberStatus,
      householdName: "Our home",
      eligible: opts.eligible !== false,
      syncReady: opts.syncReady !== false,
      members: [] as Record<string, unknown>[],
      pendingForMe: opts.invitePending === true,
      sent: [] as Record<string, unknown>[],
    };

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
              inviter_display_name: "Nicolas",
              email: null,
              created_at: "2026-12-02T10:00:00Z",
              expires_at: "2026-12-09T10:00:00Z",
            },
          ]
        : [],
    });

    const status = () => ({
      household_id: state.memberStatus === null ? null : "hh-1",
      household_name:
        state.memberStatus === null ? null : state.householdName,
      member_status: state.memberStatus,
      dataset_id: state.memberStatus === null ? null : householdDataset,
      read_only: false,
      eligible: state.eligible,
      sync_ready: state.syncReady,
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
              tier: state.eligible ? "advance" : "free",
              capabilities: state.eligible ? ["household_net_worth"] : [],
            });
          case "check_picker_gate":
            return Promise.resolve({ needs_picker: false });
          case "check_onboarding_status":
            return Promise.resolve({ needs_onboarding: false });
          case "household_status":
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
          case "household_rename":
            state.householdName = String(args.name ?? state.householdName);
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
          case "household_revoke_invite":
            return Promise.resolve(status());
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
                label: state.householdName,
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
              kind: "cloud-linked",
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
          default:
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

test.describe("Settings › Household", () => {
  test("tells an ineligible user what is missing, and never a tier", async ({
    page,
  }) => {
    await setupMock(page, { eligible: false, syncReady: false });
    await page.goto("/settings/household");

    const checklist = page.getByTestId("household-eligibility");
    await expect(checklist).toBeVisible();
    await expect(checklist).toHaveAttribute("role", "status");
    await expect(page.getByTestId("household-eligibility-plan")).toHaveAttribute(
      "data-met",
      "false"
    );
    await expect(page.getByTestId("household-eligibility-sync")).toHaveAttribute(
      "data-met",
      "false"
    );
    await expect(page.getByTestId("household-see-plans")).toBeVisible();
    // Disabled until the capability is granted — turning sync on would not make a household
    // possible yet.
    await expect(page.getByTestId("household-turn-on-sync")).toBeDisabled();
    await expect(page.getByTestId("household-create-open")).toHaveCount(0);
    // The explanation names the capability; the upsell button is the one place that names the plan.
    await expect(
      page.getByTestId("household-eligibility-plan").locator("p.text-caption")
    ).not.toContainText(/premium|advance|classic/i);
    await expect(page.getByTestId("household-see-plans")).toContainText(/advance/i);
  });

  test("creates a household, then invites a partner and shows the pending row", async ({
    page,
  }) => {
    await setupMock(page);
    await page.goto("/settings/household");

    await page.getByTestId("household-create-open").click();

    const dialog = page.getByTestId("household-create-dialog");
    await expect(dialog).toBeVisible();
    // Prefilled from the cloud profile, and "copy my categories" is the default choice.
    await expect(page.getByTestId("household-display-name-input")).toHaveValue(
      "Nicolas"
    );
    await expect(
      page.getByTestId("household-budget-copy_mine")
    ).toHaveAttribute("aria-checked", "true");
    // Focus is inside the dialog, which is what makes it a trap rather than an overlay.
    await expect(dialog).toContainText("Creating doesn't share anything");

    await page.getByTestId("household-name-input").fill("Our home");
    await page.getByTestId("household-create-submit").click();

    // Lands on the invite card (mockup `12-set-invite`).
    await expect(page.getByTestId("household-invite-card")).toBeVisible();
    await expect(page.getByTestId("household-name")).toHaveText("Our home");

    await page
      .getByTestId("household-invite-email")
      .fill("emilie.tremblay@gmail.com");
    await page.getByTestId("household-invite-submit").click();

    const row = page.getByTestId("household-pending-invite");
    await expect(row).toBeVisible();
    await expect(row).toContainText("emilie.tremblay@gmail.com");
    await expect(row).toContainText("Dec 9");
    await expect(row).toContainText(
      "Nixus doesn't send an email — let emilie.tremblay@gmail.com know."
    );

    // One pending invitation fills the second slot of a two-person household (FR-8).
    await expect(page.getByTestId("household-invite-full")).toContainText(
      "Household is full"
    );

    await page.getByTestId("household-revoke-invite").click();
    await expect(page.getByTestId("household-pending-invite")).toHaveCount(0);
    expect(await commandNames(page)).toContain("household_forget_invite");
  });

  test("renames the household from the member view", async ({ page }) => {
    await setupMock(page, { memberStatus: "active" });
    await page.goto("/settings/household");

    await page.getByTestId("household-rename-open").click();
    const dialog = page.getByTestId("household-rename-dialog");
    await expect(dialog).toBeVisible();

    await page.getByTestId("household-rename-input").fill("The flat");
    await page.getByTestId("household-rename-submit").click();

    await expect(dialog).toHaveCount(0);
    await expect(page.getByTestId("household-name")).toHaveText("The flat");
  });

  test("an invitee reviews the invitation on Today and joins", async ({
    page,
  }) => {
    await setupMock(page, { memberStatus: null, invitePending: true });
    await page.goto("/");

    const callout = page.getByTestId("household-invite-callout");
    await expect(callout).toBeVisible();
    await expect(callout).toContainText("Nicolas invited you to Our home");

    await page.getByTestId("household-review-invite").click();

    const dialog = page.getByTestId("household-join-dialog");
    await expect(dialog).toBeVisible();
    await expect(dialog).toContainText("Join Our home?");
    for (const fact of ["share", "private", "leave"]) {
      await expect(page.getByTestId(`household-join-fact-${fact}`)).toBeVisible();
    }
    await expect(page.getByTestId("household-join-name-input")).toHaveValue(
      "Nicolas"
    );
    // An eligible invitee is not shown a list of things they already have.
    await expect(page.getByTestId("household-join-eligibility-plan")).toHaveCount(0);

    await page.getByTestId("household-join-submit").click();

    await expect(dialog).toHaveCount(0);
    expect(await commandNames(page)).toContain("household_accept");
  });

  test("an ineligible invitee is offered See plans instead of Join", async ({
    page,
  }) => {
    await setupMock(page, {
      memberStatus: null,
      invitePending: true,
      eligible: false,
    });
    await page.goto("/");

    await page.getByTestId("household-review-invite").click();

    await expect(
      page.getByTestId("household-join-eligibility-plan")
    ).toHaveAttribute("data-met", "false");
    await expect(page.getByTestId("household-join-submit")).toHaveCount(0);
    await expect(page.getByTestId("household-join-see-plans")).toBeVisible();
    // Refusing an invitation never depends on a plan.
    await expect(page.getByTestId("household-join-decline")).toBeVisible();
  });
});

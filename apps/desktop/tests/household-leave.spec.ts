import { test, expect, type Page } from "@playwright/test";

type MockWindow = Record<string, unknown>;

/**
 * Story 37.3 end to end: the leave dialog of mockup `19-leave`, the departure it produces, and
 * HD-10's notice with `Open the copy`.
 *
 * The mock is `household-settings.spec.ts`' shape with the departure half added, and its state
 * really moves: `household_leave` ends the membership AND writes the marker 37.2 answers
 * `HouseholdStatus.departure` from, because every hook here invalidates the whole `household`
 * family and re-reads it — a constant stub would make the second half of the flow untestable.
 */
const COPY_DATASET = "copy-ds";

async function setupMock(page: Page) {
  await page.addInitScript(() => {
    const w = window as unknown as MockWindow;
    const calls: { cmd: string; args: Record<string, unknown> }[] = [];
    w.__MOCK_CALLS__ = calls;

    const householdDataset = "hh-ds";
    const personalDataset = "cloud-1";
    const copyDataset = "copy-ds";

    const state = {
      active: personalDataset,
      memberStatus: "active" as string | null,
      householdName: "Our home",
      departure: null as Record<string, unknown> | null,
      members: [
        {
          member_sub: "sub-1",
          display_name: "Nicolas",
          status: "active",
          joined_at: "2026-12-02T10:00:00Z",
          grace_ends_at: null,
          removed_at: null,
          removal_reason: null,
        },
        {
          member_sub: "sub-2",
          display_name: "Émilie",
          status: "active",
          joined_at: "2026-12-02T12:00:00Z",
          grace_ends_at: null,
          removed_at: null,
          removal_reason: null,
        },
      ] as Record<string, unknown>[],
      copyExists: false,
    };

    const status = () => ({
      household_id: state.memberStatus === null ? null : "hh-1",
      household_name: state.memberStatus === null ? null : state.householdName,
      member_status: state.memberStatus,
      dataset_id: state.memberStatus === null ? null : householdDataset,
      read_only: false,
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
                version: 4,
                created_at: "2026-12-02T10:00:00Z",
              },
              member_sub: "sub-1",
              members: state.members,
            },
      pending_invites: [],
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
          case "household_me":
            return Promise.resolve(me());
          case "household_sent_invites":
            return Promise.resolve([]);
          case "household_leave":
            // The whole of HD-10, as the command does it: the membership ends, the copy exists
            // and is registered, and the marker is what the notice is read from.
            state.memberStatus = null;
            state.copyExists = true;
            state.departure = {
              copy_dataset_id: copyDataset,
              household_name: "Our home",
              copy_label: "Our home — copy, 2026-12-02",
            };
            return Promise.resolve(status());
          case "household_remove_member":
            state.members = state.members.map((member) =>
              member.member_sub === args.member_sub
                ? {
                    ...member,
                    status: "removed",
                    removed_at: "2026-12-14T09:30:00Z",
                    removal_reason: "removed_by_member",
                  }
                : member
            );
            return Promise.resolve(status());
          case "household_dismiss_departure":
            state.departure = null;
            return Promise.resolve(status());
          case "list_datasets":
            return Promise.resolve(datasets());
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
  });
}

function commandNames(page: Page) {
  return page.evaluate(() =>
    (
      (window as unknown as Record<string, unknown>).__MOCK_CALLS__ as {
        cmd: string;
        args: Record<string, unknown>;
      }[]
    ).map((call) => call.cmd)
  );
}

test.describe("Household · leaving", () => {
  test("states the four facts, leaves, then offers the copy", async ({ page }) => {
    await setupMock(page);
    await page.goto("/settings/household");

    await page.getByTestId("household-leave-open").click();

    const dialog = page.getByTestId("household-leave-dialog");
    await expect(dialog).toBeVisible();
    // Mockup `19-leave`: four facts, and the first one names the profile the copy will become.
    await expect(page.getByTestId("household-leave-fact-copy")).toContainText(
      "— copy,"
    );
    await expect(page.getByTestId("household-leave-fact-shared")).toContainText(
      "Émilie"
    );
    await expect(
      page.getByTestId("household-leave-fact-personal")
    ).toContainText("stay in your budget");
    await expect(page.getByTestId("household-leave-fact-return")).toBeVisible();
    // UX-DR19: no typed confirmation stands between the facts and the action.
    await expect(page.getByTestId("household-leave-submit")).toBeEnabled();
    await expect(dialog.locator("input")).toHaveCount(0);

    await page.getByTestId("household-leave-submit").click();

    // HD-10's notice, from the marker the command wrote.
    const notice = page.getByTestId("household-departure-notice");
    await expect(notice).toBeVisible();
    await expect(notice).toContainText("You're no longer in Our home.");
    await expect(notice).toContainText("Our home — copy, 2026-12-02");

    await page.getByTestId("household-departure-open").click();

    // The copy is the open profile, and only then is the marker forgotten.
    await expect(notice).toHaveCount(0);
    const names = await commandNames(page);
    expect(names).toContain("select_dataset");
    expect(names.indexOf("select_dataset")).toBeLessThan(
      names.indexOf("household_dismiss_departure")
    );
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

  test("removes the other member after confirming, and notes the departure once", async ({
    page,
  }) => {
    await setupMock(page);
    await page.goto("/settings/household");

    // The menu belongs to the partner's row and to no other.
    await expect(page.getByTestId("household-member-menu")).toHaveCount(1);
    await page.getByTestId("household-member-menu").click();
    await page.getByTestId("household-remove-open").click();

    const dialog = page.getByTestId("household-remove-dialog");
    await expect(dialog).toBeVisible();
    await expect(page.getByTestId("household-remove-fact-copy")).toContainText(
      "private profile"
    );
    await expect(page.getByTestId("household-remove-fact-keep")).toContainText(
      "Our home"
    );

    await page.getByTestId("household-remove-submit").click();

    await expect(dialog).toHaveCount(0);
    expect(await commandNames(page)).toContain("household_remove_member");

    // The remaining member's one-time note, from the tombstone the roster now carries.
    const note = page.getByTestId("household-member-left-note");
    await expect(note).toContainText("Émilie left Our home on Dec 14.");

    await page.getByTestId("household-member-left-dismiss").click();
    await expect(note).toHaveCount(0);

    // Dismissed for good: a reload with the same tombstone says nothing.
    await page.reload();
    await expect(page.getByTestId("household-member-panel")).toBeVisible();
    await expect(page.getByTestId("household-member-left-note")).toHaveCount(0);
  });
});

test.describe("Household · sync cannot be turned off", () => {
  test("disables the sync toggle and points at Settings › Household", async ({
    page,
  }) => {
    await setupMock(page);
    await page.goto("/settings/ai-provider?section=data");

    const reason = page.getByTestId("sync-disable-household-reason");
    await expect(reason).toContainText("Leave the household first");
    await expect(page.getByTestId("sync-disable-button")).toBeDisabled();
    await expect(
      page.getByTestId("sync-disable-household-link")
    ).toHaveAttribute("href", "/settings/household");
  });
});

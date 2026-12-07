import { test, expect, type Page } from "@playwright/test";
import {
  ADVANCE_PLAN,
  CLASSIC_PLAN,
  FREE_PLAN,
  NO_PLAN,
  installInsightsMock,
  invokeLog,
  type InsightsMockState,
} from "./support/insightsMock";

/**
 * The Car module gate's state matrix, over the same stateful IPC mock as the Insights gate (its
 * plan, profile and session are per test). Every locked state also asserts that no car command
 * was invoked: a locked profile never reads its garage.
 */

const LOCAL: InsightsMockState = {
  profile: "local",
  isSignedIn: false,
  session: "LoggedOut",
  entitlement: NO_PLAN,
};
const CLOUD: InsightsMockState = {
  profile: "cloud",
  isSignedIn: true,
  session: "LoggedIn",
  entitlement: FREE_PLAN,
};

const CAR_COMMANDS = ["get_vehicles", "get_vehicle", "get_service_history", "get_maintenance_alert_summary"];

async function expectNoCarReads(page: Page) {
  const calls = await invokeLog(page);
  for (const cmd of CAR_COMMANDS) {
    expect(
      calls.filter((call) => call.cmd === cmd),
      `${cmd} must not run while the Car module is locked`,
    ).toHaveLength(0);
  }
}

async function open(page: Page, state: InsightsMockState, path = "/car") {
  await installInsightsMock(page, state);
  await page.goto(path);
}

test.describe("Car module gate — locked states", () => {
  test("a local profile is offered an account, in both ways", async ({ page }) => {
    await open(page, LOCAL);

    await expect(page.getByTestId("car-locked")).toHaveAttribute("data-state", "local_profile");
    await expect(page.getByTestId("car-locked-upgrade")).toHaveCount(0);

    await page.getByTestId("car-locked-create-account").click();
    await expect
      .poll(async () => (await invokeLog(page)).filter((c) => c.cmd === "start_login"))
      .toEqual([
        { cmd: "start_login", args: { intent: { kind: "Migrate", source_dataset_id: "ds-local" }, entry: "SignUp" } },
      ]);
    await expectNoCarReads(page);
  });

  test("a signed-out cloud profile is asked to sign in", async ({ page }) => {
    await open(page, { ...CLOUD, isSignedIn: false, session: "LoggedOut", entitlement: NO_PLAN });

    await expect(page.getByTestId("car-locked")).toHaveAttribute("data-state", "signed_out");
    await expect(page.getByTestId("car-locked-upgrade")).toHaveCount(0);
    await expectNoCarReads(page);
  });

  test("a Free account is offered Classic Checkout, on the garage route too", async ({ page }) => {
    await open(page, CLOUD, "/car/garage");

    await expect(page.getByTestId("car-locked")).toHaveAttribute("data-state", "upgrade");
    await page.getByTestId("car-locked-upgrade").click();
    await expect
      .poll(async () => (await invokeLog(page)).filter((c) => c.cmd === "open_billing_checkout"))
      .toEqual([{ cmd: "open_billing_checkout", args: { plan_lookup_key: "classic_monthly_cad" } }]);
    await expectNoCarReads(page);
  });

  test("an unverified plan says so, offers a retry and never a Checkout", async ({ page }) => {
    await open(page, { ...CLOUD, entitlement: NO_PLAN });

    await expect(page.getByTestId("car-locked-unverified")).toBeVisible();
    await expect(page.getByTestId("car-locked-upgrade")).toHaveCount(0);
    await expect(page.getByTestId("car-locked-pitch")).toHaveCount(0);
    await expectNoCarReads(page);
  });

  test("Home reads no car data and shows the glance tile locked", async ({ page }) => {
    await open(page, CLOUD, "/home");

    await expect(page.getByTestId("home-glance-car")).toContainText("Car module");
    await expectNoCarReads(page);
  });
});

test.describe("Car module gate — granted states", () => {
  for (const [name, plan] of [
    ["Classic", CLASSIC_PLAN],
    ["Advance", ADVANCE_PLAN],
  ] as const) {
    test(`${name} opens the module`, async ({ page }) => {
      await open(page, { ...CLOUD, entitlement: plan });

      await expect(page.getByTestId("car-locked")).toHaveCount(0);
      await expect(page.getByTestId("add-vehicle-button")).toBeVisible();
    });
  }
});

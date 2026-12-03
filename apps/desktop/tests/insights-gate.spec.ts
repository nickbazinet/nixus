import { test, expect, type Page } from "@playwright/test";
import {
  ADVANCE_PLAN,
  CLASSIC_PLAN,
  FREE_PLAN,
  GATED_DATA_COMMANDS,
  NO_PLAN,
  installInsightsMock,
  invokeLog,
  type InsightsMockState,
} from "./support/insightsMock";

/**
 * The Insights gate's whole state matrix (Insights IG-5..IG-7), over one mock whose plan,
 * profile and session are set per test. Every locked state also asserts that none of the four
 * gated data commands was invoked: a locked page never reads the user's Insights data.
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

const PAGES = [
  { path: "/insights/trends", marker: "spending-trends-window" },
  { path: "/insights/year-summary", marker: "year-summary-tabs" },
  { path: "/insights/projection", marker: "horizon-tabs" },
  { path: "/insights/retirement", marker: "retirement-metric-age" },
] as const;

async function expectNoGatedReads(page: Page) {
  const calls = await invokeLog(page);
  for (const cmd of GATED_DATA_COMMANDS) {
    expect(
      calls.filter((call) => call.cmd === cmd),
      `${cmd} must not run while Insights is locked`,
    ).toHaveLength(0);
  }
}

async function open(page: Page, state: InsightsMockState, path = "/insights/trends") {
  await installInsightsMock(page, state);
  await page.goto(path);
}

test.describe("Insights gate — locked states", () => {
  test("a local profile is offered an account, in both ways", async ({ page }) => {
    await open(page, LOCAL);

    await expect(page.getByTestId("insights-locked")).toHaveAttribute("data-state", "local_profile");
    await expect(page.getByTestId("insights-locked-upgrade")).toHaveCount(0);

    await page.getByTestId("insights-locked-create-account").click();
    await expect
      .poll(async () => (await invokeLog(page)).filter((c) => c.cmd === "start_login"))
      .toEqual([
        { cmd: "start_login", args: { intent: { kind: "Migrate", source_dataset_id: "ds-local" }, entry: "SignUp" } },
      ]);

    await page.getByTestId("insights-locked-have-account").click();
    await expect
      .poll(async () => (await invokeLog(page)).filter((c) => c.cmd === "start_login").length)
      .toBe(2);
    const logins = (await invokeLog(page)).filter((c) => c.cmd === "start_login");
    expect(logins[1].args).toEqual({ intent: { kind: "Login" }, entry: "SignIn" });

    await expectNoGatedReads(page);
  });

  test("a signed-out cloud profile is asked to sign in", async ({ page }) => {
    await open(page, { ...CLOUD, isSignedIn: false, session: "LoggedOut", entitlement: NO_PLAN });

    await expect(page.getByTestId("insights-locked")).toHaveAttribute("data-state", "signed_out");
    await page.getByTestId("insights-locked-sign-in").click();
    await expect
      .poll(async () => (await invokeLog(page)).filter((c) => c.cmd === "start_login"))
      .toEqual([{ cmd: "start_login", args: { intent: { kind: "Login" }, entry: "SignIn" } }]);
    await expect(page.getByTestId("insights-locked-upgrade")).toHaveCount(0);
    await expectNoGatedReads(page);
  });

  test("a Free account is offered Classic Checkout", async ({ page }) => {
    await open(page, CLOUD);

    await expect(page.getByTestId("insights-locked")).toHaveAttribute("data-state", "upgrade");
    await page.getByTestId("insights-locked-upgrade").click();
    await expect
      .poll(async () => (await invokeLog(page)).filter((c) => c.cmd === "open_billing_checkout"))
      .toEqual([{ cmd: "open_billing_checkout", args: { plan_lookup_key: "classic_monthly_cad" } }]);
    await expectNoGatedReads(page);
  });

  test("a hosted_ai-only grant is still an upgrade, because Insights is its own capability", async ({ page }) => {
    await open(page, {
      ...CLOUD,
      entitlement: { established: true, tier: "custom", capabilities: ["hosted_ai"] },
    });

    await expect(page.getByTestId("insights-locked-upgrade")).toBeVisible();
    await expectNoGatedReads(page);
  });

  test("an unverified plan says so, offers a retry and never a Checkout", async ({ page }) => {
    await open(page, { ...CLOUD, entitlement: NO_PLAN });

    await expect(page.getByTestId("insights-locked-unverified")).toBeVisible();
    await expect(page.getByTestId("insights-locked-upgrade")).toHaveCount(0);
    await expect(page.getByTestId("insights-locked-pitch")).toHaveCount(0);

    const before = (await invokeLog(page)).filter((c) => c.cmd === "get_billing_entitlement").length;
    await page.getByTestId("insights-locked-retry").click();
    await expect
      .poll(async () => (await invokeLog(page)).filter((c) => c.cmd === "get_billing_entitlement").length)
      .toBeGreaterThan(before);
    expect((await invokeLog(page)).filter((c) => c.cmd === "open_billing_checkout")).toHaveLength(0);
    await expectNoGatedReads(page);
  });

  test("all four sub-tab pills stay visible and each route shows the lock", async ({ page }) => {
    await open(page, LOCAL);

    const pills = page.locator('nav[data-slot="segmented-nav"][data-variant="pills"]');
    for (const label of ["Spending trends", "Year summary", "Projection", "Retirement"]) {
      await expect(pills.getByRole("link", { name: label, exact: true })).toBeVisible();
    }

    for (const { path } of PAGES) {
      await page.goto(path);
      await expect(page.getByTestId("insights-locked")).toBeVisible();
    }
    await expectNoGatedReads(page);
  });

  test("Today's year-to-date card leads to the locked Year summary", async ({ page }) => {
    await open(page, LOCAL, "/");

    await page.getByTestId("ytd-card").click();
    await expect(page).toHaveURL(/\/insights\/year-summary/);
    await expect(page.getByTestId("insights-locked")).toBeVisible();
    await expectNoGatedReads(page);
  });
});

test.describe("Insights moved notice", () => {
  test("shows once, and its dismissal survives a reload", async ({ page }) => {
    await open(page, CLOUD);

    await expect(page.getByTestId("insights-moved-notice")).toBeVisible();
    await page.getByTestId("insights-moved-dismiss").click();
    await expect(page.getByTestId("insights-moved-notice")).toHaveCount(0);

    await page.reload();
    await expect(page.getByTestId("insights-locked")).toBeVisible();
    await expect(page.getByTestId("insights-moved-notice")).toHaveCount(0);
  });

  test("is not shown for an unverified plan, which has no pitch", async ({ page }) => {
    await open(page, { ...CLOUD, entitlement: NO_PLAN });

    await expect(page.getByTestId("insights-locked-unverified")).toBeVisible();
    await expect(page.getByTestId("insights-moved-notice")).toHaveCount(0);
  });

  test("never renders for a user who holds Insights", async ({ page }) => {
    await open(page, { ...CLOUD, entitlement: CLASSIC_PLAN });

    await expect(page.getByTestId("spending-trends-window")).toBeVisible();
    await expect(page.getByTestId("insights-moved-notice")).toHaveCount(0);
  });
});

test.describe("Insights gate — granted states", () => {
  for (const [name, plan] of [
    ["Classic", CLASSIC_PLAN],
    ["Advance", ADVANCE_PLAN],
  ] as const) {
    test(`${name} renders all four sub-pages`, async ({ page }) => {
      await open(page, { ...CLOUD, entitlement: plan });

      for (const { path, marker } of PAGES) {
        await page.goto(path);
        await expect(page.getByTestId(marker)).toBeVisible();
        await expect(page.getByTestId("insights-locked")).toHaveCount(0);
      }
    });
  }
});

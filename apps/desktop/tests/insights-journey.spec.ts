import { test, expect, type Page } from "@playwright/test";
import {
  ADVANCE_PLAN,
  CLASSIC_PLAN,
  FREE_PLAN,
  GATED_DATA_COMMANDS,
  NO_PLAN,
  installInsightsMock,
  invokeLog,
  setInsightsState,
} from "./support/insightsMock";

/**
 * Insights on Classic, end to end: one user walks the whole feature over ONE stateful mock.
 *
 * Local profile (locked) → moves it to a Nixus Cloud account → Free (upgrade) → Checkout →
 * Classic unlocks in place → all four pages → a retirement edit → plan not verifiable (retry, never
 * an upsell) → household view (hidden) → Advance. Each step asserts what the user sees AND what
 * crossed the IPC boundary, because "locked" only means something if nothing was read.
 */

const pills = (page: Page) =>
  page.locator('nav[data-slot="segmented-nav"][data-variant="pills"]');

const callsOf = async (page: Page, cmd: string) =>
  (await invokeLog(page)).filter((call) => call.cmd === cmd);

async function gatedReads(page: Page): Promise<string[]> {
  const log = await invokeLog(page);
  return log.filter((call) => (GATED_DATA_COMMANDS as readonly string[]).includes(call.cmd)).map((c) => c.cmd);
}

async function expectAllFourPages(page: Page) {
  const pages = [
    ["Spending trends", "spending-trends-window"],
    ["Year summary", "year-summary-tabs"],
    ["Projection", "horizon-tabs"],
    ["Retirement", "retirement-metric-age"],
  ] as const;

  for (const [label, marker] of pages) {
    await pills(page).getByRole("link", { name: label, exact: true }).click();
    await expect(page.getByTestId(marker)).toBeVisible();
    await expect(page.getByTestId("insights-locked")).toHaveCount(0);
  }
}

test("the Insights journey: local, locked, account, upgrade, unlock, unverified, household, Advance", async ({
  page,
}) => {
  await installInsightsMock(page, {
    profile: "local",
    isSignedIn: false,
    session: "LoggedOut",
    entitlement: NO_PLAN,
  });

  // 1. Local profile: the tab is visible, every route is locked with the moved notice, nothing
  //    gated was read, and Today's year-to-date card leads to the locked Year summary.
  await page.goto("/");
  await page.getByTestId("ytd-card").click();
  await expect(page).toHaveURL(/\/insights\/year-summary/);
  await expect(page.getByTestId("insights-locked")).toHaveAttribute("data-state", "local_profile");
  await expect(page.getByTestId("insights-moved-notice")).toBeVisible();

  await pills(page).getByRole("link", { name: "Spending trends", exact: true }).click();
  await expect(page).toHaveURL(/\/insights\/trends/);
  await expect(page.getByTestId("insights-locked")).toBeVisible();
  for (const label of ["Spending trends", "Year summary", "Projection", "Retirement"]) {
    await expect(pills(page).getByRole("link", { name: label, exact: true })).toBeVisible();
  }
  expect(await gatedReads(page)).toEqual([]);

  // 2. "Create a Nixus Cloud account with this profile" migrates THIS profile.
  await page.getByTestId("insights-locked-create-account").click();
  await expect.poll(async () => (await callsOf(page, "start_login")).length).toBe(1);
  expect((await callsOf(page, "start_login"))[0].args).toEqual({
    intent: { kind: "Migrate", source_dataset_id: "ds-local" },
    entry: "SignUp",
  });

  // 3. The sign-in completes: a cloud-linked, signed-in Free account. The upgrade CTA shows.
  await setInsightsState(page, {
    profile: "cloud",
    isSignedIn: true,
    session: "LoggedIn",
    entitlement: FREE_PLAN,
  });
  await page.reload();
  await expect(page.getByTestId("insights-locked")).toHaveAttribute("data-state", "upgrade");
  await expect(page.getByTestId("insights-locked-upgrade")).toBeVisible();

  // 4. Upgrade: Classic Checkout, in the system browser (the command's only argument is the plan).
  await page.getByTestId("insights-locked-upgrade").click();
  await expect.poll(async () => (await callsOf(page, "open_billing_checkout")).length).toBe(1);
  expect((await callsOf(page, "open_billing_checkout"))[0].args).toEqual({
    plan_lookup_key: "classic_monthly_cad",
  });

  // 5. The purchase lands and the window regains focus: the page unlocks IN PLACE, no navigation.
  expect(await gatedReads(page)).toEqual([]);
  const urlBefore = page.url();
  await setInsightsState(page, { entitlement: CLASSIC_PLAN });
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(page.getByTestId("spending-trends-window")).toBeVisible();
  await expect(page.getByTestId("insights-locked")).toHaveCount(0);
  expect(page.url()).toBe(urlBefore);

  // 6. All four sub-pages render real content, and only now did the gated reads fire.
  await expectAllFourPages(page);
  const reads = await gatedReads(page);
  for (const cmd of ["get_spending_trends", "get_projection_input", "get_retirement_input"]) {
    expect(reads, `${cmd} runs once Insights is granted`).toContain(cmd);
  }
  await expect(page.getByTestId("insights-moved-notice")).toHaveCount(0);

  // 7. A retirement setting is saved through its (now permitted) command.
  const pension = page.locator("#retirement-government-pension");
  await pension.click();
  await pension.fill("30000");
  await pension.blur();
  await expect.poll(async () => (await callsOf(page, "set_retirement_pension_cents")).length).toBe(1);
  expect((await callsOf(page, "set_retirement_pension_cents"))[0].args).toEqual({ cents: 3_000_000 });

  // 8. The app restarts offline past the statement window: the plan cannot be verified. The page
  //    says so, offers Try again and NEVER a Checkout; with the plan back, Try again unlocks it.
  await setInsightsState(page, { entitlement: NO_PLAN });
  await page.reload();
  await expect(page.getByTestId("insights-locked")).toHaveAttribute("data-state", "unverified");
  await expect(page.getByTestId("insights-locked-unverified")).toBeVisible();
  await expect(page.getByTestId("insights-locked-upgrade")).toHaveCount(0);
  const checkoutsBefore = (await callsOf(page, "open_billing_checkout")).length;
  await setInsightsState(page, { entitlement: CLASSIC_PLAN });
  await page.getByTestId("insights-locked-retry").click();
  await expect(page.getByTestId("insights-locked")).toHaveCount(0);
  // Still on the page the user was reading when the app restarted: Retirement.
  await expect(page).toHaveURL(/\/insights\/retirement/);
  await expect(page.getByTestId("retirement-metric-age")).toBeVisible();
  expect((await callsOf(page, "open_billing_checkout")).length).toBe(checkoutsBefore);

  // 9. Household view: Insights stays hidden, and its routes lead back to household Today.
  await setInsightsState(page, { profile: "household", isSignedIn: true, entitlement: CLASSIC_PLAN });
  await page.goto("/insights/trends");
  await expect(page).not.toHaveURL(/\/insights/);
  await expect(
    page.getByRole("navigation", { name: "Finance navigation" }).getByRole("link", { name: "Insights" }),
  ).toHaveCount(0);

  // 10. Back on the personal profile with an Advance plan: all four pages render.
  await setInsightsState(page, { profile: "cloud", isSignedIn: true, entitlement: ADVANCE_PLAN });
  await page.goto("/insights/trends");
  await expect(page.getByTestId("spending-trends-window")).toBeVisible();
  await expectAllFourPages(page);
});

import type { Page } from "@playwright/test";

export interface InsightsMockState {
  profile: "local" | "cloud" | "household";
  isSignedIn: boolean;
  session: "LoggedIn" | "LoggedOut";
  entitlement: { established: boolean; tier: string | null; capabilities: string[] };
}

export const NO_PLAN = { established: false, tier: null, capabilities: [] as string[] };
export const FREE_PLAN = { established: true, tier: "free", capabilities: [] as string[] };
export const CLASSIC_PLAN = {
  established: true,
  tier: "classic",
  capabilities: ["car_module", "household_net_worth", "insights", "multi_device_sync"],
};
export const ADVANCE_PLAN = {
  established: true,
  tier: "advance",
  capabilities: ["car_module", "hosted_ai", "household_net_worth", "insights", "multi_device_sync"],
};

/** The four commands that read the user's Insights data. None may fire while a page is locked. */
export const GATED_DATA_COMMANDS = [
  "get_spending_trends",
  "get_projection_input",
  "get_retirement_input",
  "generate_trends_insight",
] as const;

export interface InvokeCall {
  cmd: string;
  args: Record<string, unknown>;
}

/**
 * One stateful IPC mock for the Insights gate. The plan, the profile and the session live in
 * `window.__NX__.state`, so a spec can change them mid-test with `setState` exactly as a purchase
 * or a sign-out would, and every invoke is logged for the "no gated read while locked" assertions.
 */
export async function installInsightsMock(page: Page, initial: InsightsMockState): Promise<void> {
  await page.addInitScript((state: InsightsMockState) => {
    const w = window as unknown as Record<string, unknown>;
    // The plan and the call log survive a reload, so a spec can walk "come back to the app after
    // signing in" or "restart offline" with `page.reload()` and still read one continuous log.
    const savedState = sessionStorage.getItem("__NX_STATE__");
    const savedCalls = sessionStorage.getItem("__NX_CALLS__");
    const calls: { cmd: string; args: Record<string, unknown> }[] =
      savedCalls === null ? [] : JSON.parse(savedCalls);
    const store = {
      state: savedState === null ? state : (JSON.parse(savedState) as InsightsMockState),
      calls,
      retirementAge: 50 as number | null,
    };
    w.__NX__ = store;

    w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
    w.__TAURI_INTERNALS__ = {
      transformCallback: () => 1,
      unregisterCallback: () => {},
      convertFileSrc: (path: string) => path,
      invoke: (cmd: string, args: Record<string, unknown> = {}) => {
        if (cmd.startsWith("plugin:")) return Promise.resolve(null);
        calls.push({ cmd, args });
        sessionStorage.setItem("__NX_CALLS__", JSON.stringify(calls));
        const current = store.state;

        switch (cmd) {
          case "get_billing_entitlement":
            return Promise.resolve({ ...current.entitlement });
          case "get_active_profile":
            return Promise.resolve({
              dataset_id: current.profile === "household" ? "hh-ds" : `ds-${current.profile}`,
              kind:
                current.profile === "household"
                  ? { household: { household_id: "hh-1" } }
                  : current.profile === "cloud"
                    ? "cloud-linked"
                    : "local",
              label: current.profile === "local" ? "Personal" : "me@example.com",
              is_signed_in: current.isSignedIn,
            });
          case "get_active_dataset_id":
            return Promise.resolve(
              current.profile === "household" ? "hh-ds" : `ds-${current.profile}`,
            );
          case "get_auth_session":
            return Promise.resolve(
              current.session === "LoggedIn"
                ? { status: "LoggedIn", email: "me@example.com", name: null }
                : { status: "LoggedOut" },
            );
          case "household_status":
            return Promise.resolve(
              current.profile === "household"
                ? {
                    household_id: "hh-1",
                    household_name: "Our home",
                    member_status: "active",
                    dataset_id: "hh-ds",
                    read_only: false,
                    eligible: true,
                    sync_ready: true,
                    departure: null,
                  }
                : {
                    household_id: null,
                    household_name: null,
                    member_status: null,
                    dataset_id: null,
                    read_only: false,
                    eligible: false,
                    sync_ready: false,
                  },
            );
          case "start_login":
          case "open_billing_checkout":
            return Promise.resolve(null);
          case "check_picker_gate":
            return Promise.resolve({ needs_picker: false });
          case "check_onboarding_status":
            return Promise.resolve({ needs_onboarding: false });
          case "sync_status":
            return Promise.resolve({
              state: "unlinked",
              dataset_id: "default",
              enabled: false,
              paused: false,
              last_sync_ms: null,
              error_code: null,
              recoverable: true,
              prompt: null,
            });
          case "get_user_avatar":
            return Promise.resolve(null);
          case "get_cloud_ai_premium":
            return Promise.resolve(false);
          case "get_spending_trends":
            return Promise.resolve({
              by_category: [
                { month: "2026-01", category_id: 1, category_name: "Food", spent_cents: 90000 },
              ],
              totals: Array.from({ length: 6 }, (_, i) => ({
                month: `2026-0${i + 1}`,
                total_cents: 80000 + i * 1000,
              })),
              category_compare: [],
            });
          case "get_yearly_summary":
            return Promise.resolve({
              year: 2026,
              is_current_year: true,
              total_spent_cents: 450000,
              total_income_cents: 600000,
              cash_flow_net_cents: 150000,
              net_worth_gain_cents: 2500000,
              net_worth_gain_available: true,
              top_categories: [{ category_id: 1, category_name: "Housing", spent_cents: 120000 }],
              monthly_totals: [{ month: "2026-01", total_cents: 80000 }],
              all_categories: [{ category_id: 1, category_name: "Housing", spent_cents: 120000 }],
              available_years: [2026],
            });
          case "get_projection_input":
            return Promise.resolve({
              account_balances: [{ account_type: "tfsa", balance_cents: 1978000 }],
              asset_values: [{ asset_type: "real_estate", value_cents: 800000 }],
              avg_monthly_income_cents: 520000,
              avg_monthly_expense_cents: 249840,
              income_month_count: 5,
              expense_month_count: 5,
            });
          case "get_retirement_input":
            return Promise.resolve({
              account_balances: [{ account_type: "tfsa", total_cents: 5_000_000 }],
              avg_monthly_income_cents: 800_000,
              avg_monthly_expense_cents: 500_000,
              income_month_count: 12,
              expense_month_count: 12,
            });
          case "get_retirement_age_override":
            return Promise.resolve(store.retirementAge);
          case "set_retirement_age_override":
            store.retirementAge = args.years as number;
            return Promise.resolve(null);
          case "get_retirement_pension_cents":
          case "get_retirement_employer_pension_cents":
          case "get_retirement_employer_pension_start_age":
          case "get_retirement_pension_tax_rate_percent":
          case "get_profile_source":
          case "get_user_profile":
            return Promise.resolve(null);
          // Today's cards, for the year-to-date entry point into Insights.
          case "get_budget_summary":
            return Promise.resolve({
              total_target_cents: 300000,
              total_spent_cents: 249840,
              remaining_cents: 50160,
              month: "2026-03",
            });
          case "get_current_net_worth":
            return Promise.resolve({
              total_cents: 4210000,
              cash_cents: 1432000,
              investments_cents: 1978000,
              assets_cents: 800000,
            });
          case "get_income_total":
            return Promise.resolve({ total_cents: 210000 });
          case "get_financial_health_summary":
            return Promise.resolve({
              data_sufficient: false,
              emergency_fund: null,
              savings: null,
              waterfall: { current_step: "build_emergency_fund", action_line_key: "build_emergency_fund" },
            });
          case "get_latest_expense":
          case "get_tfsa_accumulated_limit":
            return Promise.resolve(null);
          case "get_savings_projects_summary":
            return Promise.resolve({ active_project_count: 0, total_saved_cents: 0, total_target_cents: 0 });
          case "get_ai_config":
            return Promise.resolve({ provider: null, configured: false, region: "us-east-1" });
          default:
            return Promise.resolve([]);
        }
      },
    };
  }, initial);
}

export async function setInsightsState(
  page: Page,
  patch: Partial<InsightsMockState>,
): Promise<void> {
  await page.evaluate((next) => {
    const store = (window as unknown as { __NX__: { state: Record<string, unknown> } }).__NX__;
    store.state = { ...store.state, ...next };
    sessionStorage.setItem("__NX_STATE__", JSON.stringify(store.state));
  }, patch);
}

export async function invokeLog(page: Page): Promise<InvokeCall[]> {
  return page.evaluate(
    () => (window as unknown as { __NX__: { calls: InvokeCall[] } }).__NX__.calls.slice(),
  );
}

export async function clearInvokeLog(page: Page): Promise<void> {
  await page.evaluate(() => {
    (window as unknown as { __NX__: { calls: InvokeCall[] } }).__NX__.calls.length = 0;
  });
}

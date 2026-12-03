export interface BudgetGroup {
  id: number;
  name: string;
  sort_order: number;
  created_at: string;
  is_deleted: boolean;
}

export interface BudgetCategory {
  id: number;
  group_id: number;
  name: string;
  target_cents: number;
  sort_order: number;
  created_at: string;
  project_id: number | null;
}

// For a category linked to a savings project, `target_cents` is the month's computed commitment and
// `spent_cents` is the money set aside for the project that month, never expenses.
export interface BudgetCategoryStatus {
  id: number;
  group_id: number;
  name: string;
  target_cents: number;
  spent_cents: number;
  is_deleted: boolean;
  project_id: number | null;
}

export interface ApplyBudgetTemplateResult {
  groups_created: number;
  categories_created: number;
  skipped_groups: string[];
}

export interface SystemBudgetTemplateSummary {
  id: string;
  name: string;
  description: string | null;
}

export interface TemplateCategoryDetail {
  name: string;
  target_cents: number | null;
}

export interface TemplateGroupDetail {
  name: string;
  categories: TemplateCategoryDetail[];
}

export interface SystemBudgetTemplateDetail {
  id: string;
  name: string;
  description: string | null;
  groups: TemplateGroupDetail[];
}

// camelCase, unlike the wire shapes above: useApplySystemTemplate maps this to
// the Rust struct's snake_case fields at the IPC boundary.
export interface TemplateTargetOverride {
  groupName: string;
  categoryName: string;
  targetCents: number;
}

export interface Expense {
  id: number;
  merchant: string;
  amount_cents: number;
  budget_category_id: number;
  account_id?: number | null;
  date: string;
  source: string;
  created_at: string;
}

export interface CreateExpenseInput {
  merchant: string;
  amount_cents: number;
  budget_category_id: number;
  date: string;
  account_id?: number | null;
}

export interface UpdateExpenseInput {
  id: number;
  merchant: string;
  amount_cents: number;
  budget_category_id: number;
  date: string;
  account_id?: number | null;
}

export interface Account {
  id: number;
  name: string;
  institution: string;
  account_type: string;
  currency: string;
  balance_cents: number;
  created_at: string;
  updated_at: string;
  /** FR-17: whether this account is published to the household its owner belongs to. */
  share_with_household: boolean;
}

export interface CreateAccountInput {
  name: string;
  institution: string;
  account_type: string;
  currency: string;
}

export interface UpdateAccountBalanceInput {
  id: number;
  balance_cents: number;
}

export interface UpdateAccountInput {
  id: number;
  name: string;
  institution: string;
  account_type: string;
  currency: string;
}

export interface PassiveAsset {
  id: number;
  name: string;
  asset_type: string;
  value_cents: number;
  created_at: string;
  updated_at: string;
  /** FR-17: whether this asset is published to the household its owner belongs to. */
  share_with_household: boolean;
  /** Present exactly when `asset_type` is `"stock"`. */
  stock: StockHolding | null;
}

export interface StockHolding {
  passive_asset_id: number;
  symbol: string;
  exchange: string;
  currency: string | null;
  /** 1e-6 shares, so a fractional holding stays an integer across IPC. */
  quantity_micros: number;
  last_price_cents: number | null;
  last_price_at: string | null;
  /** 1e-6 of base currency per unit of `currency`. */
  fx_rate_to_base_micros: number | null;
  /** The account whose row shows this holding's market value, or `null` when unlinked. */
  account_id: number | null;
  created_at: string;
  updated_at: string;
}

export interface CreateStockAssetInput {
  symbol: string;
  name: string;
  exchange: string;
  quantity_micros: number;
  account_id: number | null;
}

export interface UpdateStockQuantityInput {
  id: number;
  quantity_micros: number;
}

export interface UpdateStockAccountInput {
  id: number;
  account_id: number | null;
}

export interface StockSearchResult {
  symbol: string;
  name: string;
  exchange: string;
}

export interface StockQuotePreview {
  price_cents: number;
  currency: string;
  fx_rate_to_base_micros: number;
}

export interface StockRefreshResult {
  asset_id: number;
  symbol: string;
  ok: boolean;
}

export interface CreateAssetInput {
  name: string;
  asset_type: string;
  value_cents: number;
}

export interface UpdateAssetInput {
  id: number;
  name: string;
  asset_type: string;
}

export interface UpdateAssetValueInput {
  id: number;
  value_cents: number;
}

export interface BudgetSummary {
  total_target_cents: number;
  total_spent_cents: number;
  remaining_cents: number;
  month: string;
  average_monthly_income_cents: number;
  income_month_count: number;
}

export interface DashboardBudgetCategory {
  id: number;
  name: string;
  group_name: string;
  target_cents: number;
  spent_cents: number;
  percentage: number;
}

export interface NetWorthCurrent {
  total_cents: number;
  cash_cents: number;
  investments_cents: number;
  assets_cents: number;
  liabilities_cents: number;
  /**
   * FR-21: each member's shared items, net, in household view only.
   *
   * Empty for a personal net worth — the member's own figures never move because they joined a
   * household, shared an item, or received their partner's shares.
   */
  members: MemberContribution[];
}

/** `models::MemberContribution`: one member's shared items as a single net figure. */
export interface MemberContribution {
  member_sub: string;
  net_cents: number;
}

export interface NetWorthSnapshotSummary {
  total_cents: number;
  snapshot_date: string;
}

export interface SpendingByCategory {
  category_id: number;
  category_name: string;
  spent_cents: number;
}

export interface NetWorthSnapshot {
  id: number;
  total_cents: number;
  snapshot_date: string;
  breakdown_json: string;
  created_at: string;
}

export interface NetWorthChange {
  absolute_change_cents: number;
  percentage_change: number;
  direction: string;
}

export interface NetWorthBreakdownCategory {
  name: string;
  cents: number;
  percentage: number;
  color: string;
}

export interface IncomeSource {
  id: number;
  name: string;
  income_type: string;
  created_at: string;
  updated_at: string;
}

export interface IncomeSourceWithLastEntry {
  id: number;
  name: string;
  income_type: string;
  last_amount_cents: number | null;
  last_month: string | null;
  created_at: string;
  updated_at: string;
}

export interface IncomeSourceYearTotal {
  source_id: number;
  year: number;
  total_cents: number;
}

export interface CreateIncomeSourceInput {
  name: string;
  income_type: string;
}

export interface UpdateIncomeSourceInput {
  id: number;
  name: string;
  income_type: string;
}

export interface IncomeEntry {
  id: number;
  source_id: number;
  source_name: string;
  income_type: string;
  amount_cents: number;
  date: string;
  month: string;
  account_id?: number | null;
  created_at: string;
  updated_at: string;
}

export interface CreateIncomeEntryInput {
  source_id: number;
  amount_cents: number;
  date: string;
  account_id?: number | null;
}

export interface UpdateIncomeEntryInput {
  id: number;
  source_id: number;
  amount_cents: number;
  date: string;
  account_id?: number | null;
}

export interface IncomeTotal {
  total_cents: number;
  month: string;
}

export interface MonthlySpendByCategory {
  month: string;
  category_id: number;
  category_name: string;
  spent_cents: number;
}

export interface MonthlySpendTotal {
  month: string;
  total_cents: number;
}

export type CategoryCompareStatus = "under" | "on_track" | "over" | "no_target";

export interface CategoryCompareRow {
  category_id: number;
  category_name: string;
  avg_cents: number;
  target_cents: number | null;
  delta_pct: number | null;
  status: CategoryCompareStatus;
}

export interface SpendingTrendsData {
  by_category: MonthlySpendByCategory[];
  totals: MonthlySpendTotal[];
  category_compare: CategoryCompareRow[];
}

export interface TrendsInsightRequest {
  months: number;
  window_label: string;
  locale: string;
  categories: CategoryCompareRow[];
}

export interface TrendsInsightResponse {
  headline: string;
  body: string;
  tone: "calm" | "caution" | "positive";
  window_label: string;
}

export interface YearlyCategorySpend {
  category_id: number;
  category_name: string;
  spent_cents: number;
}

export interface YearlySummaryData {
  year: number;
  is_current_year: boolean;
  total_spent_cents: number;
  total_income_cents: number;
  cash_flow_net_cents: number;
  net_worth_gain_cents: number | null;
  net_worth_gain_available: boolean;
  top_categories: YearlyCategorySpend[];
  monthly_totals: MonthlySpendTotal[];
  all_categories: YearlyCategorySpend[];
  available_years: number[];
}

export interface AccountBalanceByType {
  account_type: string;
  total_cents: number;
}

export interface AssetValueByType {
  asset_type: string;
  total_cents: number;
}

export type WaterfallStep =
  | "build_emergency_fund"
  | "pay_high_interest_debt"
  | "contribute_registered_accounts"
  | "invest_surplus";

export type EmergencyFundStatus = "underfunded" | "approaching" | "funded";

export interface EmergencyFundSummary {
  coverage_months: number | null;
  target_months: number;
  progress_ratio: number;
  status: EmergencyFundStatus;
}

export interface SavingsSummary {
  savings_rate_percent: number | null;
  avg_monthly_surplus_cents: number | null;
}

export interface WaterfallSummary {
  current_step: WaterfallStep;
  action_line_key: string;
}

export interface ReasoningParams {
  coverage_months: number | null;
  target_months: number;
  credit_card_debt_cents: number;
  avg_monthly_surplus_cents: number;
  liquid_savings_cents: number;
  avg_monthly_expenses_cents: number;
}

export interface WaterfallDetail {
  current_step: WaterfallStep;
  completed_steps: WaterfallStep[];
  reasoning_key: string;
  reasoning_params: ReasoningParams;
}

export interface FinancialHealthFigures {
  liquid_savings_cents: number;
  avg_monthly_expenses_cents: number;
  avg_monthly_income_cents: number;
  credit_card_debt_cents: number;
  expense_month_count: number;
  income_month_count: number;
}

export interface DiscretionaryCategory {
  category_id: number;
  category_name: string;
  group_name: string;
  avg_monthly_spend_cents: number;
}

export interface MonthlySurplusPoint {
  month: string;
  income_cents: number;
  expense_cents: number;
  surplus_cents: number;
}

export interface FinancialHealthSummary {
  data_sufficient: boolean;
  emergency_fund: EmergencyFundSummary | null;
  savings: SavingsSummary | null;
  waterfall: WaterfallSummary | null;
}

export interface FinancialHealthDetail {
  data_sufficient: boolean;
  emergency_fund: EmergencyFundSummary | null;
  savings: SavingsSummary | null;
  figures: FinancialHealthFigures;
  waterfall: WaterfallDetail;
  top_discretionary_categories: DiscretionaryCategory[];
  monthly_surplus_trend: MonthlySurplusPoint[];
}

export interface ProjectionInput {
  account_balances: AccountBalanceByType[];
  asset_values: AssetValueByType[];
  avg_monthly_income_cents: number;
  avg_monthly_expense_cents: number;
  income_month_count: number;
  expense_month_count: number;
}

// Deliberately not `ProjectionInput`: averages here are a 12-month trailing window, not the
// unbounded lifetime average `ProjectionInput` uses — see `RetirementInput` in `models/mod.rs`.
export interface RetirementInput {
  account_balances: AccountBalanceByType[];
  avg_monthly_income_cents: number;
  avg_monthly_expense_cents: number;
  income_month_count: number;
  expense_month_count: number;
}

/** How often a recurring template repeats. Week-based cadences count from `start_date`. */
export type RecurrenceFrequency = "monthly" | "weekly" | "biweekly" | "every_four_weeks";

export interface RecurringExpenseTemplate {
  id: number;
  merchant: string;
  amount_cents: number;
  budget_category_id: number;
  day_of_month: number;
  frequency: RecurrenceFrequency;
  start_date: string | null;
  is_active: boolean;
  created_at: string;
  updated_at: string;
}

export interface CreateRecurringExpenseTemplateInput {
  merchant: string;
  amount_cents: number;
  budget_category_id: number;
  day_of_month: number;
  frequency: RecurrenceFrequency;
  start_date: string | null;
}

export interface UpdateRecurringExpenseTemplateInput {
  id: number;
  merchant: string;
  amount_cents: number;
  budget_category_id: number;
  day_of_month: number;
  frequency: RecurrenceFrequency;
  start_date: string | null;
  is_active: boolean;
}

export interface RecurringIncomeTemplate {
  id: number;
  source_id: number;
  source_name: string;
  income_type: string;
  amount_cents: number;
  day_of_month: number;
  frequency: RecurrenceFrequency;
  start_date: string | null;
  account_id: number | null;
  is_active: boolean;
  created_at: string;
  updated_at: string;
}

export interface CreateRecurringIncomeTemplateInput {
  source_id: number;
  amount_cents: number;
  day_of_month: number;
  frequency: RecurrenceFrequency;
  start_date: string | null;
  account_id: number | null;
}

export interface UpdateRecurringIncomeTemplateInput {
  id: number;
  source_id: number;
  amount_cents: number;
  day_of_month: number;
  frequency: RecurrenceFrequency;
  start_date: string | null;
  account_id: number | null;
  is_active: boolean;
}

export interface RecurringTransferTemplate {
  id: number;
  from_account_id: number;
  to_account_id: number;
  amount_cents: number;
  day_of_month: number;
  frequency: RecurrenceFrequency;
  start_date: string | null;
  is_active: boolean;
  created_at: string;
  updated_at: string;
}

export interface CreateRecurringTransferTemplateInput {
  from_account_id: number;
  to_account_id: number;
  amount_cents: number;
  day_of_month: number;
  frequency: RecurrenceFrequency;
  start_date: string | null;
}

export interface UpdateRecurringTransferTemplateInput extends CreateRecurringTransferTemplateInput {
  id: number;
  is_active: boolean;
}

export interface ChatConversation {
  id: number;
  title: string | null;
  agent_id: string;
  created_at: string;
  updated_at: string;
}

export interface VehicleCatalogStatus {
  available: boolean;
  cached_at?: string;
  stale: boolean;
}

export interface VehicleMake {
  name: string;
}

export interface VehicleModel {
  name: string;
}

export interface Vehicle {
  id: number;
  nickname: string;
  make: string | null;
  model: string | null;
  year: number | null;
  odometer_km: number;
  created_at: string;
  updated_at: string;
}

export interface MaintenanceTaskBaseline {
  task_type_key: string;
  interval_km: number;
  interval_months: number;
}

export interface CreateMaintenanceTaskInput {
  task_type_key: string;
  interval_km: number;
  interval_months: number;
}

export interface CreateVehicleInput {
  make?: string | null;
  model?: string | null;
  year?: number | null;
  odometer_km: number;
  use_default_template?: boolean;
  custom_tasks?: CreateMaintenanceTaskInput[];
}

export interface UpdateVehicleInput {
  id: number;
  make?: string | null;
  model?: string | null;
  year?: number | null;
}

export type MaintenanceTaskStatus = "ok" | "upcoming" | "due" | "overdue";

export interface MaintenanceTaskWithStatus {
  id: number;
  vehicle_id: number;
  task_type_key: string;
  interval_km: number;
  interval_months: number;
  default_interval_km: number;
  default_interval_months: number;
  last_service_date: string | null;
  last_service_odometer_km: number | null;
  custom_task_name?: string | null;
  created_at: string;
  updated_at: string;
  status: MaintenanceTaskStatus;
  km_remaining: number | null;
  days_remaining: number | null;
  next_due_date: string | null;
  next_due_odometer_km: number | null;
}

export interface AddMaintenanceTaskInput {
  vehicle_id: number;
  task_type_key?: string | null;
  custom_task_name?: string | null;
  interval_km?: number | null;
  interval_months?: number | null;
}

export interface VehicleWithTasks {
  vehicle: Vehicle;
  tasks: MaintenanceTaskWithStatus[];
}

export interface MaintenanceServiceLog {
  id: number;
  vehicle_id: number;
  task_id: number | null;
  custom_service_name?: string | null;
  service_date: string;
  odometer_km: number;
  notes: string | null;
  created_at: string;
}

export interface MaintenanceServiceLogEntry {
  id: number;
  vehicle_id: number;
  task_id: number | null;
  task_type_key?: string | null;
  custom_service_name?: string | null;
  service_date: string;
  odometer_km: number;
  notes: string | null;
  created_at: string;
}

export interface LogMaintenanceServiceInput {
  task_id: number;
  service_date: string;
  odometer_km: number;
  notes?: string | null;
}

export interface LogCustomServiceInput {
  vehicle_id: number;
  custom_service_name: string;
  service_date: string;
  odometer_km: number;
  notes?: string | null;
}

export interface LogCustomServiceResult {
  log: MaintenanceServiceLog;
  odometer_updated: boolean;
  previous_odometer_km?: number;
  new_odometer_km?: number;
}

export interface LogServiceResult {
  log: MaintenanceServiceLog;
  task: MaintenanceTaskWithStatus;
  odometer_updated: boolean;
  previous_odometer_km?: number;
  new_odometer_km?: number;
}

export interface UpdateServiceLogInput {
  log_id: number;
  service_date: string;
  odometer_km: number;
  notes?: string | null;
  custom_service_name?: string | null;
}

export interface UpdateServiceLogResult {
  log: MaintenanceServiceLog;
  task?: MaintenanceTaskWithStatus;
  odometer_updated: boolean;
  previous_odometer_km?: number;
  new_odometer_km?: number;
}

export interface DeleteServiceLogResult {
  deleted_log_id: number;
  vehicle_id: number;
  task?: MaintenanceTaskWithStatus;
}

export interface MostUrgentTask {
  task_type_key: string;
  status: MaintenanceTaskStatus;
  days_remaining?: number;
  km_remaining?: number;
}

export interface VehicleAlertRow {
  vehicle_id: number;
  nickname: string;
  alert_count: number;
  most_urgent_task: MostUrgentTask;
}

export interface MaintenanceAlertSummary {
  total_alerts: number;
  total_vehicles: number;
  vehicles_with_alerts: number;
  worst_status: MaintenanceTaskStatus;
  vehicles: VehicleAlertRow[];
}

export type AiProvider = "bedrock" | "openai";

export interface AiConfig {
  provider: AiProvider | null;
  configured: boolean;
  region: string;
}

export type AuthState =
  | { status: "LoggedOut" }
  | { status: "LoggedIn"; email: string; name: string | null }
  | { status: "SessionExpired" };

// Mirrors `models::ProfileView`: the demographic field set of whichever home the
// Rust resolver named, for BOTH a local profile and a Nixus Cloud copy. It carries
// the opaque `source_key` instead of a `cognito_sub` — the Cognito subject is
// resolved in Rust and never crosses IPC in either direction.
export interface UserProfile {
  source_key: string;
  first_name: string | null;
  last_name: string | null;
  birth_date: string | null;
  income_bracket: string | null;
  income_bracket_currency: string | null;
  country_code: string | null;
  subdivision_code: string | null;
  created_at: string;
  updated_at: string;
}

export interface UpdateUserProfileInput {
  first_name: string | null;
  last_name: string | null;
  birth_date: string | null;
  income_bracket: string | null;
  income_bracket_currency: string | null;
  country_code: string | null;
  subdivision_code: string | null;
}

// Mirrors `cloud_profile::CloudProfileStatus`: the lifecycle state of a Nixus Cloud
// profile, and nothing about its contents. No subject, no field value, no version —
// `/profile` branches on it and never derives an identity from it (AD-7, AD-12).
export type CloudProfileState =
  | "ready"
  | "offline_with_copy"
  | "offline_no_copy"
  | "reauthentication_required"
  | "signed_out";

export interface CloudProfileStatus {
  state: CloudProfileState;
  consent_pending: boolean;
  has_copy: boolean;
}

// Mirrors `models::UserAvatar`: the stored 256px/64 KiB derivative, ready for an
// `<img src="data:...">`. Deliberately carries no `cognito_sub` — the subject is
// resolved in Rust and never crosses IPC — and no filename, because the source the
// user picked is never retained.
export interface UserAvatar {
  mime_type: string;
  image_base64: string;
  uploaded_at: string;
}

// name_fr is optional by design: FR coverage of the bundled ISO 3166 dataset is
// incomplete, so the UI falls back to the always-present name_en.
export interface Country {
  code: string;
  name_en: string;
  name_fr?: string;
}

export interface Subdivision {
  code: string;
  name_en: string;
  name_fr?: string;
}

// Mirrors `models::TfsaAccumulatedLimit`. Total room ACCUMULATED, never
// remaining room: the frontend renders this figure or renders nothing, and
// performs no arithmetic on it.
export interface TfsaAccumulatedLimit {
  total_cents: number;
  eligible_from_year: number;
  known_through_year: number;
}

export interface Project {
  id: number;
  name: string;
  target_cents: number;
  target_date: string | null;
  priority: number;
  icon: string | null;
  color: string | null;
  archived_at: string | null;
  created_at: string;
  updated_at: string;
}

// Mirrors `models::ProjectImage`. Deliberately NOT a field on `Project`: the payload is up to
// ~4 MiB of base64 per project, so it travels only on the dedicated per-project read and never
// inside a list response. `mime_type` is only "image/png" or "image/jpeg", derived in Rust from
// the proven file format — the frontend never sends it.
//
// `image_base64` is `null` when this computer does not hold the full picture yet: the image is
// content-addressed by `image_sha256` and fetched from the cloud on demand. That is a STATE, which
// is why `full_image_available` says so explicitly instead of leaving a reader to infer it from a
// null, and why the thumbnail travels alongside — a card renders the placeholder tile of the right
// picture rather than an error or a blank.
export interface ProjectImage {
  project_id: number;
  mime_type: string;
  original_filename: string;
  byte_size: number;
  uploaded_at: string;
  image_sha256: string;
  full_image_available: boolean;
  image_base64: string | null;
  thumbnail_base64: string | null;
  thumbnail_mime: string | null;
}

// Mirrors `models::ProjectImageMeta`: the same row WITHOUT the payload, which is what a write
// returns. `uploaded_at` is SQLite's clock value read back from the stored row.
export interface ProjectImageMeta {
  project_id: number;
  mime_type: string;
  original_filename: string;
  byte_size: number;
  uploaded_at: string;
}

// Mirrors `models::ProjectThumbnail`: the downscaled derivative the collapsed project row shows.
// Three fields and no more, because this is the only image shape that travels for EVERY row at
// once — `image_base64` decodes to at most 64 KiB, which is what keeps one batch read bounded
// however many projects there are. The full-size `ProjectImage` stays behind an expanded row.
export interface ProjectThumbnail {
  project_id: number;
  mime_type: string;
  image_base64: string;
}

export interface CreateProjectInput {
  name: string;
  target_cents: number;
  target_date: string | null;
  priority: number | null;
  icon: string | null;
  color: string | null;
}

export interface UpdateProjectInput {
  id: number;
  name: string;
  target_cents: number;
  target_date: string | null;
  priority: number | null;
  icon: string | null;
  color: string | null;
}

export interface ProjectContribution {
  id: number;
  project_id: number;
  account_id: number;
  amount_cents: number;
  source: string;
  date: string;
  created_at: string;
}

export interface CreateProjectContributionInput {
  project_id: number;
  account_id: number;
  amount_cents: number;
  date: string;
}

// No `source`: the Rust command writes `"suggested"` itself, so the wire shape cannot name one.
export interface ProjectAllocationInput {
  project_id: number;
  account_id: number;
  amount_cents: number;
  date: string;
}

export interface ProjectBudgetLink {
  project_id: number;
  category_id: number;
  group_id: number;
  month_target_cents: number;
  set_aside_cents: number;
}

export interface ProjectSavedTotal {
  project_id: number;
  saved_cents: number;
}

export interface AccountEarmarkSegment {
  project_id: number;
  project_name: string;
  earmarked_cents: number;
}

export interface AccountEarmarkBreakdown {
  account_id: number;
  balance_cents: number;
  earmarked_cents: number;
  unallocated_cents: number;
  segments: AccountEarmarkSegment[];
}

export interface SavingsProjectsSummary {
  active_project_count: number;
  total_saved_cents: number;
  total_target_cents: number;
}

// Mirrors `models::ProjectPace`. `status` is the `Badge` variant the row renders, so the union is
// exhaustive by contract: Rust emits exactly these four strings and nothing else. Both rates are
// nullable — `null` is "no rate", never 0. A `neutral` project without a deadline has neither; one
// with a deadline that is too new to judge has a required rate but no actual average.
export interface ProjectPace {
  project_id: number;
  required_monthly_cents: number | null;
  actual_monthly_cents: number | null;
  status: "good" | "caution" | "over" | "neutral";
}

// Mirrors `models::ProjectAdviceRequest`. Deliberately carries no budget data: the command reads the
// month's over-target categories itself, so nothing the frontend sends can name a category.
export interface ProjectAdviceRequest {
  project_name: string;
  remaining_cents: number;
  required_monthly_cents: number;
  actual_monthly_cents: number | null;
  months_to_target: number | null;
  locale: string;
}

// Mirrors `models::ProjectAdviceResponse`. `tone` is the same machine enum `TrendsInsightResponse`
// uses, so the two panels can share the Badge variant mapping without sharing a component.
export interface ProjectAdviceResponse {
  headline: string;
  body: string;
  tone: "calm" | "caution" | "positive";
  project_name: string;
}

export interface ProjectAllocationSuggestion {
  project_id: number;
  project_name: string;
  suggested_cents: number;
  remaining_cents: number;
  target_cents: number;
  saved_cents: number;
  target_date: string | null;
  months_to_target: number | null;
  priority_rank: number;
  weight: number;
}

// Mirrors `models::SuggestionSettlement`, tagged on `settled_by`. `confirm` is derived from the
// contribution ledger and `skip` is the stored `config` marker, so a settlement is never both.
export type SuggestionSettlement =
  | {
      settled_by: "confirm";
      settled_date: string;
      settled_month: string;
      confirmed_total_cents: number;
      confirmed_project_count: number;
    }
  | {
      settled_by: "skip";
      settled_month: string;
    };

export interface SuggestedAllocationResponse {
  suggestions: ProjectAllocationSuggestion[];
  available_surplus_cents: number;
  remaining_surplus_cents: number;
  current_month: string;
  next_suggestion_date: string;
  settlement: SuggestionSettlement | null;
}

/**
 * `sync::manager::SyncState`, snake_case off the wire (AD-16).
 *
 * `update_needed`, `link_choice_required` and `remote_changed` are states rather than errors
 * because the cloud copy is intact in all three and the next move is the user's, not a retry.
 */
export type SyncState =
  | "unlinked"
  | "idle"
  | "syncing"
  | "offline"
  | "frozen"
  | "update_needed"
  | "clock_skew"
  | "link_choice_required"
  | "remote_changed"
  | "error";

/**
 * `sync::manager::SyncPrompt`, internally tagged on `kind`. Counts and timings only — AD-16 keeps
 * values out of anything the status layer carries.
 */
export type SyncPrompt =
  | {
      kind: "link_choice";
      local_rows: number;
      remote_created_ms: number;
      remote_schema_version: number;
    }
  | {
      kind: "remote_changed";
      remote_created_ms: number;
      remote_schema_version: number;
    };

/** `sync_status`'s return value, and the payload of the `sync:status` event. */
export interface SyncStatusPayload {
  state: SyncState;
  dataset_id: string;
  enabled: boolean;
  /**
   * The user's durable "sync across my computers" switch. Distinct from `!enabled`, which is also
   * true while an automatic join is still waiting for a network or a session.
   */
  paused: boolean;
  last_sync_ms: number | null;
  error_code: string | null;
  recoverable: boolean;
  prompt: SyncPrompt | null;
}

/**
 * `sync_enable`'s return value, tagged on `outcome`. `link_choice_required` means CAP-5: call
 * `sync_enable` again carrying the answer. `separate_profile_created` does NOT activate the new
 * profile — `select_dataset` does (AD-6, one hot-swap path).
 */
export type SyncEnableOutcome =
  | { outcome: "enabled"; state: SyncState }
  | {
      outcome: "link_choice_required";
      local_rows: number;
      remote_created_ms: number;
      remote_schema_version: number;
    }
  | { outcome: "separate_profile_created"; dataset_id: string }
  | { outcome: "waiting" };

/** One entry of the bounded transition history `sync_diagnostics` carries (AD-16). */
export interface SyncTransition {
  state: SyncState;
  at_ms: number;
  error_code: string | null;
}

/** `sync_diagnostics`: counts, states, timings and error codes, never values (AD-16). */
export interface SyncDiagnostics {
  dataset_id: string;
  capability: string;
  state: SyncState;
  transitions: SyncTransition[];
  enabled: boolean;
  has_pulled_latest: boolean;
  pending_prompt: SyncPrompt | null;
  uploads: number;
  parked_segments: number;
  pending_messages: number;
  quarantined_messages: number;
  clock_skews: number;
  last_clock_skew_ms: number | null;
  conflicts: number;
  restores: number;
  failures: number;
  blocked: number;
  last_error_code: string | null;
  last_sync_ms: number | null;
  last_build_ms: number | null;
  last_object_bytes: number | null;
  last_payload_bytes: number | null;
  local_rows: number | null;
  schema_version: number;
  frozen_reason: string | null;
  backoff_ms: number | null;
  settle_window_ms: number;
  min_upload_interval_ms: number;
  poll_interval_ms: number;
}

/**
 * `sync_export_diagnostics`: where the redacted report was written, or `null` when the user
 * cancelled the save dialog — the same contract as `export_backup`.
 */
export interface SyncDiagnosticsExport {
  path: string;
}

/**
 * One restorable delete (AD-5: 30 days), as `list_recently_deleted` returns it.
 *
 * `id` is `<table>:<uuid hex>` and is the only handle the frontend holds: the row's local integer
 * id died with the row, and the uuid is what the backend restores by (AD-2).
 */
export interface RecentlyDeletedItem {
  id: string;
  table_name: string;
  label: string;
  deleted_at: string;
  days_left: number;
  child_count: number;
}

/**
 * `sync_available` is false for a local-only profile: it records no delete at all, so the view
 * explains that instead of showing an empty list that would read as "nothing was ever deleted".
 */
export interface RecentlyDeletedView {
  sync_available: boolean;
  items: RecentlyDeletedItem[];
}

export interface RestoreOutcome {
  table_name: string;
  restored_rows: number;
}

/**
 * Records that exist twice because two computers each saved their own copy, as counts per table.
 * Never a value: a person decides whether to remove them from "how many", not from "which".
 * `sync_available` is false for a profile that is not synced, which has nothing to compare.
 */
export interface DuplicatesView {
  sync_available: boolean;
  total: number;
  tables: { table: string; records: number }[];
}

/** One row of a Home data source, resolved locally at render time. Every value is in cents. */
export interface HomeDatasetRow {
  /** `YYYY-MM` for a month, `__other__` for a folded remainder, otherwise a stable row id. */
  key: string;
  label: string;
  /** Text cells aligned with the dataset's `detail_columns`; empty for aggregate sources. */
  details: string[];
  values: number[];
}

export interface HomeDataset {
  dimension: "month" | "category" | "account" | "asset" | "expense" | "flow";
  /** Text columns shown between the label and the figures, e.g. `date` and `category`. */
  detail_columns: string[];
  /** Series keys, aligned with every row's `values`. */
  series: string[];
  rows: HomeDatasetRow[];
}

/** A widget node with its data binding already resolved by `get_home_surface`. */
export interface HomeRenderNode {
  component: string;
  title: string | null;
  columns: number | null;
  source: string | null;
  data: HomeDataset | null;
  /** Names a component or data source this build does not know. */
  unsupported: boolean;
  children: HomeRenderNode[];
}

export interface HomeWidget {
  /** The stable `widget_key`. The identity every customization command is addressed to. */
  id: string;
  position: number;
  /**
   * The EFFECTIVE title: `title_override` when the user set one, otherwise the AI's spec title.
   * Render this; never compose it from the two fields at the call site.
   */
  title: string;
  /** The user's rename, or `null` when the AI's title is still in force. */
  title_override: string | null;
  /** 1 = half width, 2 = full width. */
  span: number;
  /**
   * A palette OFFSET into the rank-ordered chart ramp (0-7), not a colour. `null` means the
   * default ramp. See `rampColor` for why rotating the whole ramp keeps adjacency readable.
   */
  accent: number | null;
  root: HomeRenderNode;
}

/** Which Composer Home draws. `unavailable` is transient (FR-7); the others lock it (FR-11),
 * except `available_byo`: a configured BYO provider unlocks the composer and the Home Surface
 * section on any profile, exactly like hosted `available` — named separately only so it is
 * never mistaken elsewhere for the premium entitlement a BYO key does not grant. */
export type HomeComposerAccess =
  | "available"
  | "available_byo"
  | "local_profile"
  | "signed_out"
  | "not_premium"
  | "quota_exhausted"
  | "reauthentication_required"
  | "unavailable";

export interface HomeComposerReply {
  conversation_id: number;
  outcome: "proposal" | "message" | "ambiguous" | "no_match" | "failed";
  content: string;
  candidates: string[];
}

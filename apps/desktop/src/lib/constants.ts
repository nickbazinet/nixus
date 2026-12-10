/**
 * Mirrors `ai::hosted_state::CACHE_TTL`, which is what actually bounds an entitlement re-read.
 *
 * Declared here rather than in a hook because both entitlement readers need it — the hosted-AI
 * boolean in `hooks/useAuth.ts` and the capability answer in `lib/billing.ts` — and importing it
 * from either one into the other would close an import cycle.
 */
export const HOSTED_AI_STATUS_TTL_MS = 5 * 60 * 1000;

export const queryKeys = {
  budgetGroups: ["budget-groups"] as const,
  budgetGroupsForMonth: (year: number, month: number) =>
    ["budget-groups", year, month] as const,
  budgetCategories: (groupId: number) =>
    ["budget-categories", groupId] as const,
  budgetStatus: (year: number, month: number) =>
    ["budget-status", year, month] as const,
  allBudgetCategories: ["all-budget-categories"] as const,
  systemBudgetTemplates: ["system-budget-templates"] as const,
  systemBudgetTemplateDetail: (templateId: string) =>
    ["system-budget-templates", templateId] as const,
  expenses: ["expenses"] as const,
  latestExpense: ["expenses", "latest"] as const,
  expensesByMonth: (year: number, month: number) =>
    ["expenses", year, month] as const,
  accounts: ["accounts"] as const,
  assets: ["assets"] as const,
  stockSearch: (query: string) => ["stock-search", query] as const,
  stockQuote: (symbol: string) => ["stock-quote", symbol] as const,
  budgetSummary: (year: number, month: number) =>
    ["budget-summary", year, month] as const,
  topBudgetCategories: (year: number, month: number) =>
    ["top-budget-categories", year, month] as const,
  netWorthCurrent: ["net-worth-current"] as const,
  netWorthSnapshotsRecent: ["net-worth-snapshots-recent"] as const,
  spendingBreakdown: (year: number, month: number) =>
    ["spending-breakdown", year, month] as const,
  netWorthHistory: (period: string) =>
    ["net-worth-history", period] as const,
  netWorthChange: (period: string) =>
    ["net-worth-change", period] as const,
  onboardingStatus: ["onboarding-status"] as const,
  datasets: ["datasets"] as const,
  activeProfile: ["active-profile"] as const,
  activeDatasetId: ["active-dataset-id"] as const,
  incomeSources: ["income-sources"] as const,
  incomeEntries: (sourceId?: number) =>
    sourceId !== undefined
      ? (["income-entries", sourceId] as const)
      : (["income-entries"] as const),
  incomeEntriesByMonth: (year: number, month: number) =>
    ["income-entries-by-month", year, month] as const,
  incomeTotal: (year: number, month: number) =>
    ["income-total", year, month] as const,
  incomeSourceYearTotals: (year: number) =>
    ["income-source-year-totals", year] as const,
  spendingTrends: (months: number) =>
    ["spending-trends", months] as const,
  trendsInsight: (months: number, locale: string) =>
    ["trends-insight", months, locale] as const,
  yearlySummary: (year: number) => ["yearly-summary", year] as const,
  projectionInput: ["projection-input"] as const,
  recurringTemplates: ["recurring-templates"] as const,
  recurringIncomeTemplates: ["recurring-income-templates"] as const,
  recurringTransferTemplates: ["recurring-transfer-templates"] as const,
  chatConversations: (agentId: string) =>
    ["chat-conversations", agentId] as const,
  /** The memory switch and how many notes the assistants hold (Settings). */
  aiMemoryStatus: ["ai-memory-status"] as const,
  agents: ["agents"] as const,
  maintenance: ["maintenance"] as const,
  maintenanceVehicle: (vehicleId: number) =>
    ["maintenance", vehicleId] as const,
  maintenanceHistory: (vehicleId: number) =>
    ["maintenance-history", vehicleId] as const,
  maintenanceTaskBaselines: ["maintenance-task-baselines"] as const,
  vehicleCatalog: ["vehicle-catalog"] as const,
  vehicleMakes: ["vehicle-catalog", "makes"] as const,
  vehicleModels: (make: string, year: number) =>
    ["vehicle-catalog", "models", make, year] as const,
  financialHealth: ["financial-health"] as const,
  financialHealthSummary: ["financial-health", "summary"] as const,
  financialHealthDetail: ["financial-health", "detail"] as const,
  retirementPension: ["retirement-pension"] as const,
  retirementEmployerPension: ["retirement-employer-pension"] as const,
  retirementEmployerPensionStartAge: [
    "retirement-employer-pension-start-age",
  ] as const,
  retirementPensionTaxRate: ["retirement-pension-tax-rate"] as const,
  retirementAgeOverride: ["retirement-age-override"] as const,
  retirementInput: ["retirement-input"] as const,
  auth: {
    session: ["auth", "session"] as const,
  },
  cloudAiPremium: ["cloud-ai-premium"] as const,
  billingEntitlement: ["billing-entitlement"] as const,
  homeSurface: ["home-surface"] as const,
  homeComposerAccess: ["home-composer-access"] as const,
  // Every profile-family key shares the `profile` prefix, so one `removeQueries`
  // on that prefix sweeps the whole family on an identity change (D5) — a
  // hand-maintained list is what let a key be forgotten. The source key is part
  // of each one, so one source's cached document can never be served to another.
  profile: ["profile"] as const,
  profileSource: ["profile", "source"] as const,
  profileCloudStatus: (sourceKey: string) =>
    ["profile", "cloud-status", sourceKey] as const,
  profileDocument: (sourceKey: string) =>
    ["profile", "document", sourceKey] as const,
  userAvatar: (sourceKey: string) => ["profile", "avatar", sourceKey] as const,
  countries: ["countries"] as const,
  subdivisions: (countryCode: string) =>
    ["subdivisions", countryCode] as const,
  tfsaAccumulatedLimit: ["profile", "tfsa"] as const,
  projects: ["projects"] as const,
  project: (id: number) => ["projects", id] as const,
  projectContributions: (projectId: number) =>
    ["project-contributions", projectId] as const,
  projectAdvice: (projectId: number) =>
    ["project-advice", projectId] as const,
  projectImage: (id: number) => ["project-image", id] as const,
  projectThumbnails: ["project-thumbnails"] as const,
  projectSavedTotals: ["project-saved-totals"] as const,
  accountEarmarks: (accountId: number) =>
    ["account-earmarks", accountId] as const,
  savingsProjectsSummary: ["savings-projects-summary"] as const,
  suggestedAllocation: ["suggested-allocation"] as const,
  projectPace: ["project-pace"] as const,
  projectBudgetLinks: ["project-budget-links"] as const,
  syncStatus: ["sync-status"] as const,
  syncDiagnostics: ["sync-diagnostics"] as const,
  recentlyDeleted: ["recently-deleted"] as const,
  syncDuplicates: ["sync-duplicates"] as const,
  // One prefix for the whole household family, the reasoning `profile` already records: a later
  // household surface's key joins the family instead of being a key somebody has to remember to
  // list, and `removeQueries({ queryKey: queryKeys.household.all })` sweeps all of it at once.
  household: {
    all: ["household"] as const,
    status: ["household", "status"] as const,
    /** `GET /v1/household/me`: the roster and the invites addressed to this person. */
    me: ["household", "me"] as const,
    /** The invitations THIS computer sent, from its own local record (36.10). */
    sentInvites: ["household", "sent-invites"] as const,
    /**
     * HD-6's row attribution for one money table (36.11). Per table, because the command answers
     * a whole list in one read and a per-row key would be one IPC round trip per account.
     *
     * Under the `household` prefix even though it is a read of the OPEN dataset: the switcher's
     * sweep keeps that prefix, and attribution is a fact about the household's roster. The
     * `dataset:switched` invalidation of the kept roots is what re-reads it after a switch.
     */
    rowAttribution: (table: string) =>
      ["household", "row-attribution", table] as const,
    /**
     * The members' cached shared items (38.3). Under the `household` prefix for the same two
     * reasons attribution is: the switcher's sweep keeps that prefix, and a refresh reaches the
     * household's own objects rather than the open dataset's rows.
     */
    contributions: ["household", "contributions"] as const,
    /**
     * Story 39.2. Both under the `household` prefix the switcher's sweep keeps and invalidates:
     * one is a read of the open dataset's links, the other of this computer's category cache, and
     * both are answers about the household rather than about the ledger on screen.
     */
    assignedExpenses: ["household", "assigned-expenses"] as const,
    budgetCategories: ["household", "budget-categories"] as const,
    /**
     * Story 39.3: which household expenses a member added from a personal card, by local row id.
     * One key for the whole open dataset — the command answers every such row in one read, so a
     * month of budget rows costs one invoke — and under the `household` prefix the switcher keeps.
     */
    memberAddedExpenses: ["household", "member-added-expenses"] as const,
    /**
     * Story 39.4's move. Three keys: which personal items are in flight (the `Moving…` chip), one
     * item's review (loaded only while that dialog is open, because it counts the item's whole
     * history), and the completed moves the toast drains. All under the `household` prefix the
     * switcher's sweep keeps.
     */
    movingItems: ["household", "moving-items"] as const,
    moveReview: (kind: string, itemId: number) =>
      ["household", "move-review", kind, itemId] as const,
    completedMoves: ["household", "completed-moves"] as const,
    /**
     * Story 39.5's duplicate callouts on household Accounts (FR-33). Under the `household` prefix
     * the switcher's sweep keeps and invalidates, which is what draws the callout right after the
     * swap that cached the personal side it compares against.
     */
    duplicatePrompts: ["household", "duplicate-prompts"] as const,
    /**
     * Story 38.5's cached glance on PERSONAL Today. Under the `household` prefix like the rest:
     * it is a fact about the household rather than a reading of the ledger on screen, so the
     * switcher's sweep keeps it and re-reads it after a swap — which is the swap that just wrote
     * it.
     */
    summary: ["household", "summary"] as const,
    /**
     * Story 40.1's "what changed since you last looked" on household Today. Under the `household`
     * prefix like the rest, so the switcher's sweep keeps and invalidates it — which is what
     * re-reads the feed against the mark the swap out of household view has just written.
     */
    todayFeed: ["household", "today-feed"] as const,
  },
};

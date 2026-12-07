import { test, expect, type Page } from "@playwright/test";

/**
 * `AuthState` as the Rust side serialises it — `#[serde(tag = "status")]`, plain tagged JSON with no
 * envelope. Redeclared locally rather than imported: `apps/desktop/tests/` has no shared helper
 * module and a spec must not reach into `src/`.
 */
type MockAuthState =
  | { status: "LoggedOut" }
  | { status: "LoggedIn"; email: string; name: string | null }
  | { status: "SessionExpired" };

/**
 * `ProfileView` as `commands::profile` returns it, for BOTH homes — snake_case, carrying the
 * resolver's opaque `source_key`. A `cognito_sub` on this shape would be the regression the Rust
 * boundary exists to prevent, so the mock cannot express one.
 */
interface MockUserProfile {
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

/** `Country` as `get_countries` returns it — `name_fr` omitted entirely where no French name exists. */
interface MockCountry {
  code: string;
  name_en: string;
  name_fr?: string;
}

/** `Subdivision` as `get_subdivisions` returns it — same omit-don't-null contract as `MockCountry`. */
interface MockSubdivision {
  code: string;
  name_en: string;
  name_fr?: string;
}

/**
 * `UserAvatar` as `commands::profile` serialises it: the stored derivative and nothing else.
 *
 * Redeclared here with exactly three fields on purpose. A `cognito_sub` on this shape would be the
 * regression the Rust boundary exists to prevent, so the mock cannot express one.
 */
interface MockUserAvatar {
  mime_type: string;
  image_base64: string;
  uploaded_at: string;
}

/** `get_profile_source`'s wire shape: which home the resolver named, and its opaque key (AD-6). */
interface MockProfileSource {
  kind: "local" | "cloud" | "none";
  source_key: string | null;
}

/**
 * `cloud_profile::CloudProfileStatus` as the three new commands answer it (AD-7): a lifecycle
 * state, whether AD-8's prompt is owed, and whether there is a copy. No subject, no field value
 * and no version — a `cognito_sub` on this shape would be the regression the Rust boundary exists
 * to prevent, so the mock cannot express one.
 */
interface MockCloudProfileStatus {
  state:
    | "ready"
    | "offline_with_copy"
    | "offline_no_copy"
    | "reauthentication_required"
    | "signed_out";
  consent_pending: boolean;
  has_copy: boolean;
}

/**
 * `get_billing_entitlement`'s wire shape, mirroring Rust's `BillingEntitlementView`.
 *
 * `tier` is carried because the command carries it, and is asserted nowhere: a client may display
 * an opaque label and may never compare one (AD-13). There is no usage figure, because none
 * crosses IPC (AD-9).
 */
interface MockBillingEntitlement {
  established: boolean;
  tier: string | null;
  capabilities: string[];
}

/** `get_active_profile`'s wire shape. The Cognito subject is deliberately absent from it (AD-10). */
interface MockActiveProfile {
  dataset_id: string;
  kind: "local" | "cloud-linked";
  label: string;
  is_signed_in: boolean;
}

/** One entry of the dataset registry as `list_datasets` serialises it, for the `/picker` destination. */
interface MockDataset {
  id: string;
  label: string;
  kind: "local" | "cloud-linked";
  cognito_sub: string | null;
  linked_from: string | null;
  is_default: boolean;
  created_at: string;
}

/** `TfsaAccumulatedLimit` no longer renders on this surface — see `tfsa-room.spec.ts`. */

type CommandOutcome =
  | { kind: "resolve"; value: unknown; delayMs?: number }
  | {
      kind: "reject";
      error: { type: string; message: string; recoverable?: boolean };
      delayMs?: number;
    };

interface AuthOptions {
  /**
   * What `get_auth_session` answers. Omit to leave the command unstubbed so it falls through to the
   * reject fallback — the state every pre-existing spec in this directory runs in.
   */
  session?: MockAuthState;
  /** Delays the `get_auth_session` answer so the query's pending window is assertable. */
  sessionDelayMs?: number;
  start_login?: CommandOutcome;
  sign_out?: CommandOutcome;
  /** What `get_user_profile` answers. Omit for "no profile yet" (`null`). */
  profile?: MockUserProfile | null;
  get_user_profile?: CommandOutcome;
  save_user_profile?: CommandOutcome;
  /** What `get_countries` answers. Omit for the small default fixture. */
  countries?: MockCountry[];
  /** What `get_subdivisions` answers, keyed by country code. An absent key answers `[]`, as Rust does. */
  subdivisions?: Record<string, MockSubdivision[]>;
  /**
   * What `get_active_profile` answers. Omit to leave it unstubbed so it falls through to the reject
   * fallback — the state every pre-existing spec in this directory runs in, and the one the guard
   * must degrade to "Switch profile" under, since a Login would activate a cloud dataset instead.
   */
  activeProfile?: MockActiveProfile;
  /**
   * What `get_profile_source` answers. Omit to derive it from `activeProfile` exactly as the Rust
   * resolver would — and, when that is unstubbed too, to answer with a Nixus Cloud source, which
   * is the state every pre-existing spec in this file runs in.
   */
  profileSource?: MockProfileSource;
  /** What `list_datasets` answers, so the `/picker` destination renders its list rather than an error. */
  datasets?: MockDataset[];
  /**
   * What `get_cloud_ai_premium` answers. Omit for a non-premium account: an entitlement is never
   * assumed, so the default is the answer that makes no claim.
   */
  cloudAiPremium?: CommandOutcome;
  /**
   * What `get_billing_entitlement` answers. Omit for the unestablished answer, which is what
   * every pre-existing test in this file runs under: no manage link and no upsell.
   */
  billingEntitlement?: MockBillingEntitlement;
  /** Seeds `i18nextLng` before the app boots, so the FR locale is active on first paint. */
  language?: string;
  /**
   * What `get_user_avatar` answers on the first read. Omit for "no picture yet" (`null`).
   *
   * The mock keeps this in `sessionStorage`, so a successful upload survives the page loads the
   * assertions below cost — which is what makes the "survives restart" half of AC #1 assertable
   * rather than merely inferred from the write having been sent.
   */
  avatar?: MockUserAvatar | null;
  get_user_avatar?: CommandOutcome;
  /** What the native picker resolves. `null` is a dismissed dialog, which is the default. */
  pickedPath?: string | null;
  /**
   * The `field` `validate_project_image` refuses with, or omit to accept the picked file. Every
   * file-level refusal belongs here rather than on the write: the picker validates before anything
   * is stored, so a refusal on this path can never reach `set_user_avatar`.
   */
  validateRejectField?: string | null;
  /**
   * What `refresh_cloud_profile_now` and `get_cloud_profile_status` answer. Omit for a reachable
   * profile with nothing owed, which is the state every pre-existing spec in this file runs in.
   */
  cloudStatus?: MockCloudProfileStatus;
  /** Delays the status answer so the page's own pending window is assertable. */
  cloudStatusDelayMs?: number;
  refresh_cloud_profile_now?: CommandOutcome;
  /**
   * What `answer_profile_upload` answers. Omit to settle the prompt exactly as Rust does — accept
   * and decline both retire it, and only accept turns an absent copy into a present one.
   */
  answer_profile_upload?: CommandOutcome;
  /**
   * The `field` `set_user_avatar` refuses with, or omit to let the write land. Validation has
   * already passed by the time this fires, which is the only way to reach the
   * derivative-failure guard (`user_avatar_unprocessable`) with a picture already on screen.
   */
  writeRejectField?: string | null;
}

interface IpcCall {
  cmd: string;
  args: unknown;
}

/**
 * Boots the real app shell against a mocked Tauri IPC layer.
 *
 * Two omissions here would take the whole page down rather than fail one assertion, so both guards
 * are copied verbatim from the established in-repo shape:
 *
 * - Every `plugin:` command MUST resolve null. A truthy `plugin:updater` response makes
 *   `UpdateChecker` render an always-open Dialog, and Base UI's focus trap then puts
 *   `aria-hidden="true"` on the whole app — every getByRole/getByTestId elsewhere finds nothing.
 * - `transformCallback` and `__TAURI_EVENT_PLUGIN_INTERNALS__.unregisterListener` MUST exist.
 *   `RecurringApplyListener` and `useAuthSession` both call `event.listen()` on mount, which throws
 *   without them and takes the surface with it.
 *
 * Only already-shipped commands are stubbed. `get_user_profile` / `save_user_profile` are stubbed
 * because Story 28.2's ProfileForm invokes them from the `/profile` route's LoggedIn branch.
 */
async function setupTauriMock(page: Page, options: AuthOptions = {}) {
  await page.addInitScript((opts: AuthOptions) => {
    if (opts.language !== undefined) {
      window.localStorage.setItem("i18nextLng", opts.language);
    }

    const settle = (outcome: CommandOutcome): Promise<unknown> => {
      const run = () =>
        outcome.kind === "reject"
          ? Promise.reject(outcome.error)
          : Promise.resolve(outcome.value);
      if (outcome.delayMs === undefined) return run();
      return new Promise((resolve, reject) => {
        setTimeout(() => run().then(resolve, reject), outcome.delayMs);
      });
    };

    const session = opts.session;

    // Kept in `sessionStorage` so one upload outlives the page loads the assertions cost, which is
    // what turns "survives restart" into something a locator can see. The init script re-runs on
    // every navigation, so rehydrating here is what makes the run one continuous session.
    const AVATAR_KEY = "__nixus_profile_avatar__";
    const loadAvatar = (): MockUserAvatar | null => {
      try {
        const raw = sessionStorage.getItem(AVATAR_KEY);
        if (raw !== null) return JSON.parse(raw) as MockUserAvatar | null;
      } catch {
        // Storage unavailable: the seeded value still serves this page load.
      }
      return opts.avatar ?? null;
    };
    // Kept in `sessionStorage` for the same reason the avatar is: the init script re-runs on every
    // navigation, and an answered consent has to outlive a reload or "never asked again" (AD-8) is
    // not something a locator can see. Rust persists the same fact on the document itself.
    const CLOUD_STATUS_KEY = "__nixus_profile_cloud_status__";
    const seededStatus: MockCloudProfileStatus = opts.cloudStatus ?? {
      state: "ready",
      consent_pending: false,
      has_copy: true,
    };
    const loadCloudStatus = (): MockCloudProfileStatus => {
      try {
        const raw = sessionStorage.getItem(CLOUD_STATUS_KEY);
        if (raw !== null) return JSON.parse(raw) as MockCloudProfileStatus;
      } catch {
        // Storage unavailable: the seeded value still serves this page load.
      }
      return seededStatus;
    };
    let cloudStatus = loadCloudStatus();
    const persistCloudStatus = () => {
      try {
        sessionStorage.setItem(CLOUD_STATUS_KEY, JSON.stringify(cloudStatus));
      } catch {
        // Nothing to do: the in-memory value still serves this page load.
      }
    };
    let storedAvatar = loadAvatar();
    const persistAvatar = () => {
      try {
        sessionStorage.setItem(AVATAR_KEY, JSON.stringify(storedAvatar));
      } catch {
        // Nothing to do: the in-memory value still serves this page load.
      }
    };

    /** A real 73-byte 2x2 RGB PNG, deliberately a DIFFERENT payload from any seeded one. */
    const WRITTEN_AVATAR_BASE64 =
      "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR42mP4z8AARAwQCgAf7gP9Y167WwAAAABJRU5ErkJggg==";

    const refusal = (field: string) => ({
      type: "validation",
      message: `refused: ${field}`,
      field,
    });

    const ipcCalls: IpcCall[] = [];
    (window as unknown as Record<string, unknown>).__IPC_CALLS = ipcCalls;

    const groups = [
      { id: 1, name: "Essentials", sort_order: 0, created_at: "2026-01-01" },
    ];
    const categories = [
      {
        id: 1,
        group_id: 1,
        name: "Groceries",
        target_cents: 70000,
        sort_order: 0,
        created_at: "2026-01-01",
      },
    ];
    const accounts = [
      {
        id: 1,
        name: "Main Chequing",
        institution: "TD Bank",
        account_type: "chequing",
        currency: "CAD",
        balance_cents: 150000,
        created_at: "2026-01-01",
        updated_at: "2026-01-01",
      },
    ];
    const assets = [
      {
        id: 1,
        name: "Family Home",
        asset_type: "real_estate",
        value_cents: 50000000,
        created_at: "2026-01-01",
        updated_at: "2026-01-01",
      },
    ];
    const yearlySummary = {
      year: 2026,
      is_current_year: true,
      total_spent_cents: 0,
      total_income_cents: 0,
      cash_flow_net_cents: 0,
      net_worth_gain_cents: null,
      net_worth_gain_available: false,
      top_categories: [],
      monthly_totals: [],
      all_categories: [],
      available_years: [2026],
    };
    const financialHealth = {
      data_sufficient: false,
      emergency_fund: null,
      savings: null,
      waterfall: {
        current_step: "build_emergency_fund",
        action_line_key: "build_emergency_fund",
      },
    };

    (window as unknown as Record<string, unknown>).__TAURI_EVENT_PLUGIN_INTERNALS__ =
      { unregisterListener: () => {} };

    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {
      transformCallback: () => 1,
      invoke: (cmd: string, args: Record<string, unknown>) => {
        // Must precede the blanket plugin branch, or every pick resolves null and no file can ever
        // be selected. Not logged, matching how every other plugin call is handled.
        if (cmd === "plugin:dialog|open") {
          return Promise.resolve(opts.pickedPath ?? null);
        }
        if (cmd.startsWith("plugin:")) return Promise.resolve(null);

        ipcCalls.push({ cmd, args: args ?? null });

        switch (cmd) {

          case "get_auth_session":
            return session === undefined
              ? Promise.reject(`Unknown command: ${cmd}`)
              : settle({
                  kind: "resolve",
                  value: session,
                  delayMs: opts.sessionDelayMs,
                });

          case "get_active_profile":
            return opts.activeProfile === undefined
              ? Promise.reject(`Unknown command: ${cmd}`)
              : Promise.resolve(opts.activeProfile);

          // The resolver's answer, mirrored from the active dataset the same way Rust derives it:
          // a local dataset names its own document, a cloud-linked one names its copy only while
          // its own account is signed in, and anything else resolves to nothing.
          case "get_profile_source": {
            if (opts.profileSource !== undefined) {
              return Promise.resolve(opts.profileSource);
            }
            const active = opts.activeProfile;
            if (active === undefined) {
              return Promise.resolve({
                kind: "cloud",
                source_key: "cloud:default",
              });
            }
            if (active.kind === "local") {
              return Promise.resolve({
                kind: "local",
                source_key: `local:${active.dataset_id}`,
              });
            }
            return Promise.resolve(
              active.is_signed_in
                ? { kind: "cloud", source_key: `cloud:${active.dataset_id}` }
                : { kind: "none", source_key: null },
            );
          }

          case "get_cloud_ai_premium":
            return opts.cloudAiPremium === undefined
              ? Promise.resolve(false)
              : settle(opts.cloudAiPremium);

          // Always mounted: the account menu reads this on load, so a mock that omitted it would
          // fall through to the Unknown-command rejection and render the shell in its error
          // state (D11). The default is the answer that makes no claim.
          case "get_billing_entitlement":
            return Promise.resolve(
              opts.billingEntitlement ?? {
                established: false,
                tier: null,
                capabilities: [],
              },
            );

          case "list_datasets":
            return opts.datasets === undefined
              ? Promise.reject(`Unknown command: ${cmd}`)
              : Promise.resolve(opts.datasets);

          case "start_login":
            return opts.start_login === undefined
              ? Promise.resolve(null)
              : settle(opts.start_login);

          case "sign_out":
            return opts.sign_out === undefined
              ? Promise.resolve(null)
              : settle(opts.sign_out);

          case "get_user_profile":
            return opts.get_user_profile === undefined
              ? Promise.resolve(opts.profile ?? null)
              : settle(opts.get_user_profile);

          case "save_user_profile":
            if (opts.save_user_profile !== undefined) {
              return settle(opts.save_user_profile);
            }
            return Promise.resolve({
              source_key: (args.source_key as string | null) ?? "cloud:default",
              first_name: (args.first_name as string | null) ?? null,
              last_name: (args.last_name as string | null) ?? null,
              birth_date: (args.birth_date as string | null) ?? null,
              income_bracket: (args.income_bracket as string | null) ?? null,
              income_bracket_currency:
                (args.income_bracket_currency as string | null) ?? null,
              country_code: (args.country_code as string | null) ?? null,
              subdivision_code: (args.subdivision_code as string | null) ?? null,
              created_at: "2026-01-01T00:00:00+00:00",
              updated_at: "2026-06-01T00:00:00+00:00",
            });

          case "get_countries":
            return Promise.resolve(
              opts.countries ?? [
                { code: "CA", name_en: "Canada", name_fr: "Canada" },
                { code: "FR", name_en: "France", name_fr: "France" },
                { code: "JP", name_en: "Japan", name_fr: "Japon" },
              ],
            );

          case "get_subdivisions": {
            const byCountry = opts.subdivisions ?? {
              CA: [
                { code: "CA-QC", name_en: "Quebec", name_fr: "Québec" },
                { code: "CA-ON", name_en: "Ontario" },
              ],
              US: [
                { code: "US-NY", name_en: "New York" },
                { code: "US-CA", name_en: "California" },
              ],
              VA: [],
            };
            return Promise.resolve(
              byCountry[args.country_code as string] ?? [],
            );
          }

          case "check_picker_gate":
            return Promise.resolve({ needs_picker: false });
          // Story 36.9: the household switcher is mounted on every screen and asks on load.
          case "household_status":
            return Promise.resolve({ household_id: null, household_name: null, member_status: null, dataset_id: null, read_only: false, eligible: false, sync_ready: false });
          case "check_onboarding_status":
            return Promise.resolve({
              needs_onboarding: false,
              setup_incomplete: false,
            });
          case "get_budget_groups":
            return Promise.resolve(groups);
          case "get_budget_categories":
            return Promise.resolve(
              categories.filter((c) => c.group_id === (args.group_id as number)),
            );
          case "get_budget_status":
            return Promise.resolve(
              categories.map((c) => ({
                id: c.id,
                group_id: c.group_id,
                name: c.name,
                target_cents: c.target_cents,
                spent_cents: 35000,
              })),
            );
          case "get_budget_summary":
            return Promise.resolve({
              total_target_cents: 70000,
              total_spent_cents: 35000,
              remaining_cents: 35000,
              month: "2026-03",
            });
          case "get_top_budget_categories":
            return Promise.resolve([]);
          case "get_all_budget_categories":
            return Promise.resolve(categories);
          case "get_accounts":
            return Promise.resolve(accounts);
          case "get_assets":
            return Promise.resolve(assets);
          case "get_current_net_worth":
            return Promise.resolve({
              total_cents: 50150000,
              cash_cents: 150000,
              investments_cents: 0,
              assets_cents: 50000000,
            });
          case "get_recent_net_worth_snapshots":
            return Promise.resolve([]);
          case "get_net_worth_history":
            return Promise.resolve([]);
          case "get_net_worth_change":
            return Promise.resolve({
              absolute_change_cents: 0,
              percentage_change: 0,
              direction: "flat",
            });
          case "get_spending_breakdown":
            return Promise.resolve([]);
          case "get_expenses":
            return Promise.resolve([]);
          case "get_latest_expense":
            return Promise.resolve(null);
          case "get_income_total":
            return Promise.resolve({ total_cents: 0, month: "2026-03" });
          case "get_yearly_summary":
            return Promise.resolve(yearlySummary);
          case "get_financial_health_summary":
            return Promise.resolve(financialHealth);
          case "get_db_status":
            return Promise.resolve({
              db_path: "mock.db",
              wal_mode: true,
              schema_version: 10,
              migrations_applied: 10,
            });
          case "get_savings_projects_summary":
            return Promise.resolve({
              active_project_count: 0,
              total_saved_cents: 0,
              total_target_cents: 0,
            });
          // The sync status indicator is mounted in the app shell on every screen, so this read
          // must be answered even where the surface under test has nothing to do with sync (see
          // project-context.md, Testing). `unlinked` renders no indicator, so no surface changes.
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
          // The Nixus Cloud lifecycle, held in a mutable local so an answered consent prompt stays
          // answered for the rest of the page's life — exactly as Rust's per-subject state does.
          case "refresh_cloud_profile_now":
          case "get_cloud_profile_status":
            if (opts.refresh_cloud_profile_now !== undefined) {
              return settle(opts.refresh_cloud_profile_now);
            }
            return settle({
              kind: "resolve",
              value: cloudStatus,
              delayMs: opts.cloudStatusDelayMs,
            });

          case "answer_profile_upload":
            if (opts.answer_profile_upload !== undefined) {
              return settle(opts.answer_profile_upload);
            }
            cloudStatus = {
              state: "ready",
              consent_pending: false,
              has_copy:
                cloudStatus.has_copy || (args.accept as boolean) === true,
            };
            persistCloudStatus();
            return Promise.resolve(cloudStatus);

          // The account trigger is mounted on every screen, so this read must be answered even where
          // the surface under test has nothing to do with an account (see project-context.md, Testing).
          case "get_user_avatar":
            return opts.get_user_avatar === undefined
              ? Promise.resolve(storedAvatar)
              : settle(opts.get_user_avatar);

          // Returns a bare basename, so no directory component can reach the UI. Shared with the
          // project-image path on purpose: `avatar_store::derive_from_file` reuses the same
          // validator, so a second command here would be a fork the product does not have.
          case "validate_project_image":
            if (opts.validateRejectField != null)
              return Promise.reject(refusal(opts.validateRejectField));
            return Promise.resolve(
              (args.file_path as string).split(/[/\\]/).pop() ?? "",
            );

          case "set_user_avatar":
            // Refused after validation already passed, so any picture already stored must survive
            // untouched — which is exactly what the failed-replace spec reads back.
            if (opts.writeRejectField != null)
              return Promise.reject(refusal(opts.writeRejectField));
            storedAvatar = {
              mime_type: "image/png",
              image_base64: WRITTEN_AVATAR_BASE64,
              uploaded_at: "2026-09-10T10:15:00+00:00",
            };
            persistAvatar();
            return Promise.resolve(storedAvatar);

          default:
            return Promise.reject(`Unknown command: ${cmd}`);
        }
      },
      convertFileSrc: (path: string) => path,
    };
  }, options);
}

/** Every command the page has invoked so far, in order. */
function readIpcCommands(page: Page): Promise<string[]> {
  return page.evaluate(() =>
    (
      (window as unknown as { __IPC_CALLS?: { cmd: string }[] }).__IPC_CALLS ?? []
    ).map((call) => call.cmd),
  );
}

/** The argument payloads of every call to one command, in order. */
function readIpcArgs(page: Page, cmd: string): Promise<unknown[]> {
  return page.evaluate((name) => {
    const calls =
      (window as unknown as { __IPC_CALLS?: { cmd: string; args: unknown }[] })
        .__IPC_CALLS ?? [];
    return calls.filter((call) => call.cmd === name).map((call) => call.args);
  }, cmd);
}

/** Sonner renders each toast as an `li[data-sonner-toast]` outside the router subtree. */
function toastCount(page: Page) {
  return page.locator("[data-sonner-toast]");
}

const LOGGED_IN: MockAuthState = {
  status: "LoggedIn",
  email: "user@example.com",
  name: "Test User",
};

const LOCAL_PROFILE: MockActiveProfile = {
  dataset_id: "00000000-0000-4000-8000-000000000001",
  kind: "local",
  label: "Local Profile 1",
  is_signed_in: false,
};

/**
 * Signed out, and cloud-linked: the one state in which the guard may offer a one-click Login, because
 * the profile it would land on is the one already open.
 */
const CLOUD_PROFILE: MockActiveProfile = {
  dataset_id: "00000000-0000-4000-8000-0000000000c1",
  kind: "cloud-linked",
  label: "user@example.com",
  is_signed_in: false,
};

/**
 * The same profile with its account attached. The account menu reads the session only for a
 * cloud-linked profile, so every spec that drives the menu's signed-in panel supplies this.
 */
const CLOUD_PROFILE_SIGNED_IN: MockActiveProfile = {
  ...CLOUD_PROFILE,
  is_signed_in: true,
};

/** The registry `/picker` reads once the guard's Switch profile action has navigated there. */
const PICKER_DATASETS: MockDataset[] = [
  {
    id: LOCAL_PROFILE.dataset_id,
    label: LOCAL_PROFILE.label,
    kind: "local",
    cognito_sub: null,
    linked_from: null,
    is_default: false,
    created_at: "2026-01-01T00:00:00+00:00",
  },
];

/** Commands later stories introduce. None of them may be reachable from this story's code. */
const FUTURE_PROFILE_COMMANDS = ["get_location_catalog"];

/** Includes the subdivision-less country and the two subdivision-bearing ones the specs below switch between. */
const LOCATION_COUNTRIES: MockCountry[] = [
  { code: "CA", name_en: "Canada", name_fr: "Canada" },
  { code: "US", name_en: "United States", name_fr: "États-Unis" },
  { code: "VA", name_en: "Holy See", name_fr: "Saint-Siège" },
];

const SAVED_PROFILE: MockUserProfile = {
  source_key: "cloud:default",
  first_name: "Ada",
  last_name: "Lovelace",
  birth_date: "1985-03-14",
      income_bracket: "100k_149k",
      income_bracket_currency: "CAD",
  country_code: "CA",
  subdivision_code: "CA-QC",
  created_at: "2026-01-01T00:00:00+00:00",
  updated_at: "2026-02-01T00:00:00+00:00",
};

test.describe("profile entry point", () => {
  test("the signed-in dropdown offers Profile and navigates to /profile", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
    });
    await page.goto("/");

    const trigger = page.getByTestId("profile-menu-trigger");
    await expect(trigger).toHaveAttribute("data-auth-state", "logged-in");
    await trigger.click();

    await expect(page.getByTestId("profile-menu-panel")).toBeVisible();
    const profileItem = page.getByTestId("profile-menu-profile");
    await expect(profileItem).toBeVisible();
    await expect(page.getByTestId("profile-menu-sign-out")).toBeVisible();

    await profileItem.click();

    await expect(page).toHaveURL(/\/profile$/);
    await expect(page.getByTestId("profile-page")).toHaveAttribute(
      "data-auth-state",
      "logged-in",
    );
    await expect(page.getByTestId("profile-email")).toHaveText(
      "user@example.com",
    );
  });

  test("reaching /profile requests the profile and nothing a later story owns", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
    });
    await page.goto("/");

    await page.getByTestId("profile-menu-trigger").click();
    await page.getByTestId("profile-menu-profile").click();
    await expect(page.getByTestId("profile-email")).toBeVisible();
    await expect(page.getByTestId("profile-form")).toBeVisible();

    const commands = await readIpcCommands(page);
    expect(commands).toContain("get_user_profile");
    expect(commands).toContain("get_countries");
    // The accumulated TFSA figure moved off this surface onto Where-to-put-your-money and
    // Insights, so this surface asking for it again would be the regression.
    expect(commands).not.toContain("get_tfsa_accumulated_limit");
    for (const command of FUTURE_PROFILE_COMMANDS) {
      expect(commands).not.toContain(command);
    }
  });

  test("the account dropdown itself requests no profile data", async ({ page }) => {
    // ProfileMenu is always mounted, so an invoke() added there would force every other spec's
    // Tauri mock to grow a case. The form must be the only consumer, and it lives behind a route.
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
    });
    await page.goto("/");

    await page.getByTestId("profile-menu-trigger").click();
    await expect(page.getByTestId("profile-menu-panel")).toBeVisible();

    const requested = await readIpcCommands(page);
    expect(requested).not.toContain("get_user_profile");
    expect(requested).not.toContain("get_tfsa_accumulated_limit");
    // The header derives the source key from the active profile it already reads, so the panel
    // adds no command of its own either (D11) — the rule that keeps every other spec's mock from
    // having to grow a case.
    expect(requested).not.toContain("get_profile_source");
  });

  test("a local profile's header offers its own Profile item and no account panel", async ({
    page,
  }) => {
    // A local profile keeps demographics on this computer, so the Profile entry is visible for it
    // (AD-6) — while the account rows stay absent, because there is no account to describe.
    await setupTauriMock(page, {
      session: { status: "LoggedOut" },
      activeProfile: LOCAL_PROFILE,
    });
    await page.goto("/");

    const trigger = page.getByTestId("profile-menu-trigger");
    await expect(trigger).toHaveAttribute("data-profile-kind", "local");
    await expect(page.getByTestId("profile-menu-panel")).toHaveCount(0);

    await trigger.click();
    await expect(page.getByTestId("profile-menu-panel")).toBeVisible();
    await expect(page.getByTestId("profile-menu-profile")).toBeVisible();
    for (const absent of [
      "profile-menu-email",
      "profile-menu-sign-out",
      "profile-menu-cloud-action",
    ]) {
      await expect(page.getByTestId(absent), absent).toHaveCount(0);
    }
    expect(await readIpcArgs(page, "get_auth_session")).toHaveLength(0);
  });
});

test.describe("account menu plan tier", () => {
  const TIER_ROW = "profile-menu-tier";

  /* The plan named in the menu comes from the billing entitlement's tier label, and the gold avatar
   * ring from the hosted-AI read. An Advance account has both, so most tests here state both. */
  const ADVANCE_PLAN = {
    established: true,
    tier: "advance",
    capabilities: ["car_module", "hosted_ai", "household_net_worth", "insights", "multi_device_sync"],
  };

  async function openAccountMenu(page: Page) {
    await page.goto("/");
    await page.getByTestId("profile-menu-trigger").click();
    await expect(page.getByTestId("profile-menu-panel")).toBeVisible();
  }

  test("an Advance account shows its tier name and never the word Premium", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudAiPremium: { kind: "resolve", value: true },
      billingEntitlement: ADVANCE_PLAN,
    });
    await openAccountMenu(page);

    const row = page.getByTestId(TIER_ROW);
    await expect(row).toBeVisible();
    await expect(row).toHaveText("Advance");
    await expect(page.getByTestId("profile-menu-panel").getByText(/premium/i)).toHaveCount(0);

    // Beneath the identity it qualifies, not above it: an entitlement announced before the account
    // it belongs to reads as a property of the app.
    const emailIsFirst = await page.evaluate(() => {
      const email = document.querySelector('[data-testid="profile-menu-email"]');
      const premium = document.querySelector('[data-testid="profile-menu-tier"]');
      if (email === null || premium === null) return null;
      return Boolean(
        email.compareDocumentPosition(premium) & Node.DOCUMENT_POSITION_FOLLOWING,
      );
    });
    expect(emailIsFirst).toBe(true);
  });

  // Each step up the ladder takes a richer colour from the existing palette. Amber is the specific
  // mis-signal this placement rejects: it already means attention-required everywhere else in the
  // product, and a plan demands nothing of the user.
  for (const [tier, name, variant, capabilities] of [
    ["free", "Free", "neutral", []],
    ["classic", "Classic", "brand", ["car_module", "household_net_worth", "insights", "multi_device_sync"]],
    ["advance", "Advance", "advance", ADVANCE_PLAN.capabilities],
  ] as const) {
    test(`a ${tier} account is named ${name} and coloured ${variant}`, async ({ page }) => {
      await setupTauriMock(page, {
        session: LOGGED_IN,
        activeProfile: CLOUD_PROFILE_SIGNED_IN,
        cloudAiPremium: { kind: "resolve", value: tier === "advance" },
        billingEntitlement: { established: true, tier, capabilities: [...capabilities] },
      });
      await openAccountMenu(page);

      const badge = page.getByTestId(TIER_ROW).locator("[data-slot='badge']");
      await expect(badge).toHaveText(name);
      await expect(badge).toHaveAttribute("data-variant", variant);
      await expect(page.getByTestId("profile-menu-trigger")).toHaveAttribute("data-tier", tier);
      await expect(page.getByTestId("profile-menu-trigger")).toHaveAccessibleName(
        new RegExp(`${name} plan`),
      );
    });
  }

  test("the plan belongs to the account control, not the wordmark", async ({ page }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudAiPremium: { kind: "resolve", value: true },
      billingEntitlement: ADVANCE_PLAN,
    });
    await page.goto("/");

    const lockup = page.locator("aside").getByTestId("rail-brand-lockup");
    // The lockup is a plain element, not a control: collapsing moved to the rail's own toggle at
    // the bottom, so the header carries the brand and nothing else.
    await expect(lockup).toHaveCount(1);
    // The rail mark is the charte's glossy `BrandMark` artwork now, not a drawn `<svg>`.
    await expect(lockup.locator("img")).toHaveCount(1);
    // The redesigned rail pairs the glossy mark with the full "Nixus" wordmark.
    expect(
      await lockup.evaluate((node) => (node.textContent ?? "").replace(/\s/g, ""))
    ).toBe("Nixus");
    await expect(page.getByTestId("sidebar-premium")).toHaveCount(0);

    const trigger = page.getByTestId("profile-menu-trigger");
    await expect(trigger).toHaveAttribute("data-premium", "true");
    await expect(trigger).toHaveAccessibleName(/Advance/);
  });

  test("the account ring is the Nixus gradient and the trigger border is untouched", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudAiPremium: { kind: "resolve", value: true },
      billingEntitlement: ADVANCE_PLAN,
    });
    await openAccountMenu(page);

    const ring = page.locator(
      '[data-testid="profile-menu-trigger"] [data-slot="avatar-ring"]',
    );
    await expect(ring).toHaveCount(1);
    const styles = await page.evaluate(() => {
      const trigger = document.querySelector('[data-testid="profile-menu-trigger"]');
      const ringNode = trigger?.querySelector('[data-slot="avatar-ring"]');
      if (trigger === null || ringNode === null || ringNode === undefined) return null;
      return {
        triggerBorder: getComputedStyle(trigger).borderTopColor,
        ringImage: getComputedStyle(ringNode).backgroundImage,
        ringPadding: getComputedStyle(ringNode).paddingTop,
      };
    });

    expect(styles).not.toBeNull();
    if (styles === null) return;
    // A gradient, not a flat colour — and with width, which a colour-only check would miss.
    expect(styles.ringImage).toContain("linear-gradient");
    expect(styles.ringPadding).toBe("2px");
    // The trigger keeps its ordinary transparent border, so the ring cannot be mistaken for focus.
    expect(styles.triggerBorder).toBe("rgba(0, 0, 0, 0)");
  });

  test("the trigger and menu render from a single entitlement request", async ({ page }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudAiPremium: { kind: "resolve", value: true },
      billingEntitlement: ADVANCE_PLAN,
    });
    await openAccountMenu(page);

    await expect(page.getByTestId("profile-menu-trigger")).toHaveAttribute(
      "data-premium",
      "true",
    );
    await expect(page.getByTestId(TIER_ROW)).toBeVisible();

    const commands = await readIpcCommands(page);
    expect(commands.filter((cmd) => cmd === "get_cloud_ai_premium")).toHaveLength(1);
  });

  test("the tier row takes no keyboard focus and leaves the menu order unchanged", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudAiPremium: { kind: "resolve", value: true },
      billingEntitlement: ADVANCE_PLAN,
    });
    await openAccountMenu(page);

    // Every actuable item, in the order they ship, and the wrap back to the first. A status row
    // that had joined the roving focus would insert itself in this sequence and strand a keyboard
    // user on a label.
    for (const testId of [
      "profile-menu-profile",
      "profile-menu-household",
      "profile-menu-manage-plan",
      "profile-menu-switch-profile",
      "profile-menu-sign-out",
      "profile-menu-profile",
    ]) {
      await page.keyboard.press("ArrowDown");
      await expect(page.getByTestId(testId), testId).toBeFocused();
    }
  });

  test("an account with no established entitlement makes no claim and gets no tier label", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudAiPremium: { kind: "resolve", value: false },
    });
    await openAccountMenu(page);

    await expect(page.getByTestId(TIER_ROW)).toHaveCount(0);
    expect(
      await page.getByTestId("profile-menu-trigger").getAttribute("data-premium"),
    ).toBeNull();
    await expect(page.getByText(/premium/i)).toHaveCount(0);
    await expect(page.getByText(/^free$/i)).toHaveCount(0);
    // The account is still fully usable: silence about the entitlement is not degradation.
    await expect(page.getByTestId("profile-menu-profile")).toBeVisible();
    await expect(page.getByTestId("profile-menu-sign-out")).toBeVisible();
  });

  test("a rejected status read stays silent and leaves every account action usable", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudAiPremium: {
        kind: "reject",
        error: { type: "auth", message: "boom", recoverable: true },
      },
    });
    await openAccountMenu(page);

    await expect(page.getByTestId(TIER_ROW)).toHaveCount(0);
    expect(
      await page.getByTestId("profile-menu-trigger").getAttribute("data-premium"),
    ).toBeNull();
    await expect(page.getByTestId("profile-menu-profile")).toBeVisible();
    await expect(page.getByTestId("profile-menu-sign-out")).toBeVisible();
    // No toast and no error panel: this menu is mounted on every screen, so a failure surfaced here
    // would follow the user around the whole app.
    await expect(toastCount(page)).toHaveCount(0);
  });

  test("a slow hosted-AI read never flashes the gold ring it has not confirmed", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudAiPremium: { kind: "resolve", value: true, delayMs: 1500 },
    });
    await openAccountMenu(page);

    expect(
      await page.getByTestId("profile-menu-trigger").getAttribute("data-premium"),
    ).toBeNull();
    await expect(page.getByTestId("profile-menu-trigger")).toHaveAttribute(
      "data-premium",
      "true",
    );
  });

  test("a local profile never asks for the entitlement at all", async ({ page }) => {
    // NFR7: a local profile is a purely local concept, and this command resolves a Cognito token.
    await setupTauriMock(page, {
      session: { status: "LoggedOut" },
      activeProfile: LOCAL_PROFILE,
      cloudAiPremium: { kind: "resolve", value: true },
    });
    await page.goto("/");
    await expect(page.getByTestId("profile-menu-trigger")).toHaveAttribute(
      "data-profile-kind",
      "local",
    );

    expect(
      await page.getByTestId("profile-menu-trigger").getAttribute("data-premium"),
    ).toBeNull();
    expect(await readIpcCommands(page)).not.toContain("get_cloud_ai_premium");
    // The capability read is gated identically, and for the identical reason: it resolves a
    // call-time Cognito token, so a profile with no account must never reach it (NFR7, AD-10).
    expect(await readIpcCommands(page)).not.toContain("get_billing_entitlement");
  });

  test("a signed-out cloud profile never asks for the entitlement", async ({ page }) => {
    await setupTauriMock(page, {
      session: { status: "LoggedOut" },
      activeProfile: CLOUD_PROFILE,
      cloudAiPremium: { kind: "resolve", value: true },
    });
    await openAccountMenu(page);

    await expect(page.getByTestId("profile-menu-cloud-status")).toBeVisible();
    await expect(page.getByTestId(TIER_ROW)).toHaveCount(0);
    expect(await readIpcCommands(page)).not.toContain("get_cloud_ai_premium");
    // The capability read is gated identically, and for the identical reason: it resolves a
    // call-time Cognito token, so a profile with no account must never reach it (NFR7, AD-10).
    expect(await readIpcCommands(page)).not.toContain("get_billing_entitlement");
  });

  test("a logged-in session belonging to another account claims nothing here", async ({
    page,
  }) => {
    // The subject-mismatch row of the matrix, and the one a kind+status gate lets through: the
    // session is machine-wide and says LoggedIn, while `is_signed_in` says that session is not
    // this profile's account. Without the extra condition a second cloud profile would paint the
    // first one's entitlement.
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE,
      cloudAiPremium: { kind: "resolve", value: true },
    });
    await openAccountMenu(page);

    expect(
      await page.getByTestId("profile-menu-trigger").getAttribute("data-premium"),
    ).toBeNull();
    await expect(page.getByTestId(TIER_ROW)).toHaveCount(0);
    await expect(page.getByText(/premium/i)).toHaveCount(0);
    expect(await readIpcCommands(page)).not.toContain("get_cloud_ai_premium");
    // The capability read is gated identically, and for the identical reason: it resolves a
    // call-time Cognito token, so a profile with no account must never reach it (NFR7, AD-10).
    expect(await readIpcCommands(page)).not.toContain("get_billing_entitlement");
  });

  test("an expired session never asks for the entitlement", async ({ page }) => {
    await setupTauriMock(page, {
      session: { status: "SessionExpired" },
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudAiPremium: { kind: "resolve", value: true },
    });
    await openAccountMenu(page);

    await expect(page.getByTestId(TIER_ROW)).toHaveCount(0);
    expect(
      await page.getByTestId("profile-menu-trigger").getAttribute("data-premium"),
    ).toBeNull();
    expect(await readIpcCommands(page)).not.toContain("get_cloud_ai_premium");
    // The capability read is gated identically, and for the identical reason: it resolves a
    // call-time Cognito token, so a profile with no account must never reach it (NFR7, AD-10).
    expect(await readIpcCommands(page)).not.toContain("get_billing_entitlement");
  });

  test("in French the row resolves its label and leaks no raw key", async ({ page }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudAiPremium: { kind: "resolve", value: true },
      billingEntitlement: ADVANCE_PLAN,
      language: "fr",
    });
    await openAccountMenu(page);

    // Classic and Advance are product names and read the same in both languages, so the failure
    // this catches is a key going missing from fr.json, which i18next renders as the bare
    // `profile.tier.advance` string.
    const row = page.getByTestId(TIER_ROW);
    await expect(row).toHaveText("Advance");
    await expect(row).not.toContainText("profile.");
    await expect(page.getByTestId("profile-menu-trigger")).toHaveAccessibleName(
      /forfait Advance/,
    );
  });

  test("in French the free tier is Gratuit", async ({ page }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      billingEntitlement: { established: true, tier: "free", capabilities: [] },
      language: "fr",
    });
    await openAccountMenu(page);

    await expect(page.getByTestId(TIER_ROW)).toHaveText("Gratuit");
  });

  test("the row holds at the enforced minimum window without clipping the badge", async ({
    page,
  }) => {
    // 1024 x 680 is the enforced minimum, and the badge is `whitespace-nowrap`, so a panel too
    // narrow for a translated label truncates the only thing carrying the claim.
    await page.setViewportSize({ width: 1024, height: 680 });
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudAiPremium: { kind: "resolve", value: true },
      billingEntitlement: ADVANCE_PLAN,
      language: "fr",
    });
    await openAccountMenu(page);

    const badge = page.getByTestId(TIER_ROW).locator("[data-slot='badge']");
    await expect(badge).toBeVisible();
    const clipped = await badge.evaluate(
      (node) => node.scrollWidth > node.clientWidth + 1,
    );
    expect(clipped).toBe(false);

    // And it sits inside the panel rather than overflowing it, which a clip check alone misses.
    const badgeBox = (await badge.boundingBox())!;
    const panelBox = (await page.getByTestId("profile-menu-panel").boundingBox())!;
    expect(badgeBox.x).toBeGreaterThanOrEqual(panelBox.x);
    expect(badgeBox.x + badgeBox.width).toBeLessThanOrEqual(
      panelBox.x + panelBox.width + 1,
    );
  });

});

/* The capability gate, which is a DIFFERENT question from the hosted-AI entitlement above and the
 * reason the menu reads two commands. "Has a plan to manage" is "holds at least one capability";
 * "can use hosted AI" is specifically `hosted_ai`. Gating the Portal on the latter locked a paying
 * Classic subscriber out of managing or cancelling their own subscription. */
test.describe("account menu plan management", () => {
  const MANAGE = "profile-menu-manage-plan";
  const TIER_BADGE_ROW = "profile-menu-tier";

  async function openAccountMenu(page: Page) {
    await page.goto("/");
    await page.getByTestId("profile-menu-trigger").click();
    await expect(page.getByTestId("profile-menu-panel")).toBeVisible();
  }

  /* The regression this whole change exists for: Classic grants `multi_device_sync` and
   * `household_net_worth` and no hosted AI, so the hosted-AI boolean reported this paying customer
   * as entitled to nothing and hid the one route to cancelling their subscription. */
  test("a Classic subscriber can reach the Portal to manage their plan", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      // Explicitly NOT entitled to hosted AI, which is the whole point of this row.
      cloudAiPremium: { kind: "resolve", value: false },
      billingEntitlement: {
        established: true,
        tier: "classic",
        capabilities: ["car_module", "household_net_worth", "insights", "multi_device_sync"],
      },
    });
    await openAccountMenu(page);

    await expect(page.getByTestId(MANAGE)).toBeVisible();
    await expect(page.getByTestId(TIER_BADGE_ROW)).toHaveText("Classic");
  });

  test("an Advance subscriber can reach it too", async ({ page }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudAiPremium: { kind: "resolve", value: true },
      billingEntitlement: {
        established: true,
        tier: "advance",
        capabilities: ["car_module", "hosted_ai", "household_net_worth", "insights", "multi_device_sync"],
      },
    });
    await openAccountMenu(page);

    await expect(page.getByTestId(MANAGE)).toBeVisible();
  });

  /* A verified free account: an answer, and one that holds nothing. There is no plan to manage and
   * the Portal would refuse the session, so offering the row would be a dead end. */
  test("a verified free account is offered nothing to manage", async ({ page }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      billingEntitlement: { established: true, tier: "free", capabilities: [] },
    });
    await openAccountMenu(page);

    await expect(page.getByTestId(MANAGE)).toHaveCount(0);
  });

  /* The row the fail-closed boolean could not express: not an answer. An upgrade cannot repair an
   * unreachable server, and a Portal session cannot be minted against an unknown entitlement, so
   * this state claims nothing in either direction (AD-9). */
  test("an unestablished answer offers neither management nor a claim", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      billingEntitlement: { established: false, tier: null, capabilities: [] },
    });
    await openAccountMenu(page);

    await expect(page.getByTestId(MANAGE)).toHaveCount(0);
    await expect(page.getByTestId(TIER_BADGE_ROW)).toHaveCount(0);
  });

  /* The tier is named from a closed lookup, so the raw opaque code is never echoed: only the
   * localised plan name ("Classic") reaches the panel. The regex is case-sensitive on purpose. */
  test("the opaque tier code never reaches the panel as text", async ({ page }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      billingEntitlement: {
        established: true,
        tier: "classic",
        capabilities: ["multi_device_sync"],
      },
    });
    await openAccountMenu(page);

    await expect(page.getByTestId(MANAGE)).toBeVisible();
    await expect(
      page.getByTestId("profile-menu-panel").getByText(/classic/),
    ).toHaveCount(0);
  });
});

test.describe("/profile session guard", () => {
  test("a pending session shows the skeleton and never flashes the guard", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, sessionDelayMs: 2000 });
    await page.goto("/profile");

    const surface = page.getByTestId("profile-page");
    await expect(surface).toHaveAttribute("data-auth-state", "loading");
    await expect(page.getByTestId("profile-skeleton")).toBeVisible();
    await expect(page.getByTestId("profile-sign-in-required")).toHaveCount(0);

    await expect(surface).toHaveAttribute("data-auth-state", "logged-in");
    await expect(page.getByTestId("profile-email")).toHaveText(
      "user@example.com",
    );
  });

  test("signed out on /profile shows the sign-in required state and no email", async ({
    page,
  }) => {
    // Cloud-linked, so the direct action is the correct offer: signing back in reopens the profile
    // already open rather than switching the user off a local one.
    await setupTauriMock(page, {
      session: { status: "LoggedOut" },
      activeProfile: CLOUD_PROFILE,
    });
    await page.goto("/profile");

    const guard = page.getByTestId("profile-sign-in-required");
    await expect(guard).toBeVisible();
    await expect(guard).toHaveAttribute("data-auth-state", "logged-out");
    await expect(page.getByTestId("profile-sign-in-action")).toHaveText(
      "Sign in with Nixus Cloud",
    );
    await expect(page.getByTestId("profile-email")).toHaveCount(0);
  });

  test("an expired session reuses the shipped expired copy", async ({ page }) => {
    await setupTauriMock(page, {
      session: { status: "SessionExpired" },
      activeProfile: CLOUD_PROFILE,
    });
    await page.goto("/profile");

    const guard = page.getByTestId("profile-sign-in-required");
    await expect(guard).toBeVisible();
    await expect(guard).toHaveAttribute("data-auth-state", "session-expired");
    await expect(page.getByTestId("profile-sign-in-action")).toHaveText(
      /Session expired/,
    );
  });

  test("a local profile edits its own demographics with no session at all", async ({
    page,
  }) => {
    // The branch is on the dataset KIND, before any session is considered (AD-6): a local profile's
    // demographics live on this computer, so the form is editable with no account — and reading the
    // session here would open the OS secure store for a profile that has none.
    await setupTauriMock(page, {
      activeProfile: LOCAL_PROFILE,
      profile: {
        ...SAVED_PROFILE,
        source_key: `local:${LOCAL_PROFILE.dataset_id}`,
      },
    });
    await page.goto("/profile");

    const page_ = page.getByTestId("profile-page");
    await expect(page_).toHaveAttribute("data-auth-state", "local");
    await expect(page_).toHaveAttribute("data-profile-source", "local");
    await expect(page.getByTestId("profile-sign-in-required")).toHaveCount(0);
    await expect(page.getByTestId("profile-local-description")).toBeVisible();

    const firstName = page.getByTestId("profile-first-name");
    await expect(firstName).toHaveValue("Ada");
    await firstName.fill("Grace");
    await page.getByTestId("profile-save").click();
    await expect(toastCount(page)).toHaveCount(1);

    const [args] = await readIpcArgs(page, "save_user_profile");
    expect((args as Record<string, unknown>).source_key).toBe(
      `local:${LOCAL_PROFILE.dataset_id}`,
    );
    expect((args as Record<string, unknown>).first_name).toBe("Grace");

    // The whole claim of the branch: no keyring read, and no identity on screen.
    expect(await readIpcArgs(page, "get_auth_session")).toHaveLength(0);
    expect(await readIpcArgs(page, "start_login")).toHaveLength(0);
    await expect(page.getByTestId("profile-email")).toHaveCount(0);
  });

  test("a local profile is offered no profile picture", async ({ page }) => {
    // Avatars are Nixus Cloud-only (AD-6), so the control is absent rather than present-and-failing
    // — and nothing on this surface asks for a picture that cannot exist.
    await setupTauriMock(page, {
      activeProfile: LOCAL_PROFILE,
      profile: {
        ...SAVED_PROFILE,
        source_key: `local:${LOCAL_PROFILE.dataset_id}`,
      },
    });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-form")).toBeVisible();
    await expect(page.getByTestId("profile-avatar")).toHaveCount(0);
    await expect(page.getByTestId("profile-avatar-upload")).toHaveCount(0);
    expect(await readIpcArgs(page, "get_user_avatar")).toHaveLength(0);
    expect(await readIpcArgs(page, "set_user_avatar")).toHaveLength(0);
  });

  // The only row of this guard that still offers switching rather than signing in: a local profile
  // no longer reaches the guard at all — it gets its own editable form above (AD-6) — so an
  // unreadable kind is the remaining case where a one-click Login could cost the user their open
  // profile.
  test("an unreadable active profile withholds the direct sign-in too", async ({
    page,
  }) => {
    // `activeProfile` left unstubbed, so `get_active_profile` rejects: an unknown kind is treated as
    // possibly-local, because guessing wrong here costs the user their open profile.
    await setupTauriMock(page, {
      session: { status: "LoggedOut" },
      datasets: PICKER_DATASETS,
    });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-sign-in-required")).toBeVisible();
    await expect(
      page.getByTestId("profile-switch-profile-action"),
    ).toBeVisible();
    await expect(page.getByTestId("profile-sign-in-action")).toHaveCount(0);
  });

  test("an unusable session payload fails closed and stays silent", async ({
    page,
  }) => {
    // `session` left unstubbed reproduces the 24 specs that never stub `get_auth_session`.
    await setupTauriMock(page);
    await page.goto("/profile");

    // The default QueryClient retries a rejected query three times with exponential backoff, so
    // `isError` lands ~7s in. The whole retry window must already fail closed, which is what the
    // skeleton assertion below proves: pending renders no profile content either.
    await expect(page.getByTestId("profile-skeleton")).toBeVisible();
    await expect(page.getByTestId("profile-email")).toHaveCount(0);

    const guard = page.getByTestId("profile-sign-in-required");
    await expect(guard).toBeVisible({ timeout: 20000 });
    await expect(guard).toHaveAttribute("data-auth-state", "unavailable");
    await expect(page.getByTestId("profile-email")).toHaveCount(0);
    await expect(toastCount(page)).toHaveCount(0);
  });

  test("no raw i18n key leaks onto the surface", async ({ page }) => {
    await setupTauriMock(page, { session: LOGGED_IN });
    await page.goto("/profile");

    const surface = page.getByTestId("profile-page");
    await expect(surface).toBeVisible();
    await expect(surface).not.toContainText("profile.");
  });

  test("/profile is not part of the navigation IA", async ({ page }) => {
    await setupTauriMock(page, { session: LOGGED_IN });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-page")).toBeVisible();
    await expect(
      page
        .locator('nav[aria-label="Finance navigation"]')
        .getByRole("link", { name: /profil/i }),
    ).toHaveCount(0);
    await expect(
      page.locator("nav").first().getByRole("link", { name: /profil/i }),
    ).toHaveCount(0);
  });
});

test.describe("/profile Nixus Cloud lifecycle", () => {
  /** The signed-in cloud profile every test here runs in, so only the lifecycle state varies. */
  const signedIn = {
    session: LOGGED_IN,
    activeProfile: CLOUD_PROFILE_SIGNED_IN,
  } as const;

  test("opening the page refreshes the copy in Rust before it renders anything", async ({
    page,
  }) => {
    // AD-7's "when the Profile page opens" trigger. Asserted as the command the page issues
    // rather than as an effect, because the refresh itself is Rust's and leaves no DOM trace.
    await setupTauriMock(page, signedIn);
    await page.goto("/profile");
    await expect(page.getByTestId("profile-form")).toBeVisible();

    const refreshes = (await readIpcCommands(page)).filter(
      (cmd) => cmd === "refresh_cloud_profile_now",
    );
    expect(refreshes).toHaveLength(1);
    expect(await readIpcArgs(page, "refresh_cloud_profile_now")).toEqual([
      { source_key: `cloud:${CLOUD_PROFILE.dataset_id}` },
    ]);
  });

  test("the refresh carries no identity across IPC", async ({ page }) => {
    // D3: the subject is resolved in Rust and the page is handed the dataset-keyed source key
    // instead, so a sub reaching this argument would be the leak the boundary exists to prevent.
    await setupTauriMock(page, signedIn);
    await page.goto("/profile");
    await expect(page.getByTestId("profile-form")).toBeVisible();

    const serialized = JSON.stringify(
      await readIpcArgs(page, "refresh_cloud_profile_now"),
    );
    expect(serialized).not.toContain("sub");
    expect(serialized).not.toContain("cognito");
  });

  test("a pending refresh shows a skeleton and never flashes the form", async ({
    page,
  }) => {
    await setupTauriMock(page, { ...signedIn, cloudStatusDelayMs: 2000 });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-cloud-skeleton")).toBeVisible();
    await expect(page.getByTestId("profile-form")).toHaveCount(0);
    await expect(page.getByTestId("profile-cloud-state")).toHaveCount(0);

    await expect(page.getByTestId("profile-form")).toBeVisible();
  });

  test("a session without the profile scope offers a fresh sign-in instead of the form", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      ...signedIn,
      cloudStatus: {
        state: "reauthentication_required",
        consent_pending: false,
        has_copy: true,
      },
    });
    await page.goto("/profile");

    const state = page.getByTestId("profile-cloud-state");
    await expect(state).toBeVisible();
    await expect(state).toHaveAttribute(
      "data-cloud-state",
      "reauthentication-required",
    );
    await expect(page.getByTestId("profile-form")).toHaveCount(0);
    await expect(page.getByTestId("profile-avatar")).toHaveCount(0);
    await expect(state).toContainText("Nixus Cloud");

    // The one action, and it is the browser sign-in: a refresh grant cannot add a scope, so
    // nothing short of a fresh sign-in repairs this state.
    await page.getByTestId("profile-reauth-action").click();
    expect(await readIpcArgs(page, "start_login")).toEqual([
      { intent: { kind: "Login" }, entry: "SignIn" },
    ]);
  });

  test("offline with a copy shows the copy, disables Save, and says why", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      ...signedIn,
      profile: {
        source_key: `cloud:${CLOUD_PROFILE.dataset_id}`,
        first_name: "Ada",
        last_name: "Lovelace",
        birth_date: null,
        income_bracket: null,
        income_bracket_currency: null,
        country_code: null,
        subdivision_code: null,
        created_at: "2026-01-01T00:00:00+00:00",
        updated_at: "2026-01-01T00:00:00+00:00",
      },
      cloudStatus: {
        state: "offline_with_copy",
        consent_pending: false,
        has_copy: true,
      },
    });
    await page.goto("/profile");

    // The copy is still worth reading, so the form renders and stays editable.
    await expect(page.getByTestId("profile-first-name")).toHaveValue("Ada");
    await expect(page.getByTestId("profile-offline-notice")).toBeVisible();
    await expect(page.getByTestId("profile-save")).toBeDisabled();
  });

  test("offline with no copy asks for a connection and offers no form", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      ...signedIn,
      cloudStatus: {
        state: "offline_no_copy",
        consent_pending: false,
        has_copy: false,
      },
    });
    await page.goto("/profile");

    const state = page.getByTestId("profile-cloud-state");
    await expect(state).toBeVisible();
    await expect(state).toHaveAttribute("data-cloud-state", "offline-no-copy");
    await expect(page.getByTestId("profile-form")).toHaveCount(0);
    // No retry button: there is nothing to retry from inside the app.
    await expect(state.getByRole("button")).toHaveCount(0);
  });

  test("a signed-out answer from the refresh falls back to the sign-in state", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      ...signedIn,
      cloudStatus: {
        state: "signed_out",
        consent_pending: false,
        has_copy: false,
      },
    });
    await page.goto("/profile");

    const guard = page.getByTestId("profile-sign-in-required");
    await expect(guard).toBeVisible();
    await expect(guard).toHaveAttribute("data-auth-state", "logged-out");
    await expect(page.getByTestId("profile-form")).toHaveCount(0);
  });

  test("the lifecycle states are fully localized in French", async ({ page }) => {
    await setupTauriMock(page, {
      ...signedIn,
      language: "fr",
      cloudStatus: {
        state: "reauthentication_required",
        consent_pending: false,
        has_copy: true,
      },
    });
    await page.goto("/profile");

    const state = page.getByTestId("profile-cloud-state");
    await expect(state).toBeVisible();
    await expect(state).not.toContainText("profile.");
    // AD-16: the brand term stays untranslated on every surface.
    await expect(state).toContainText("Nixus Cloud");
    await expect(page.getByTestId("profile-reauth-action")).toHaveText(
      "Se reconnecter",
    );
  });

  test("a local profile never asks for a cloud lifecycle at all", async ({
    page,
  }) => {
    // A local profile has no cloud lifecycle, and asking for one would be an IPC round trip for
    // a profile that has no account.
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: LOCAL_PROFILE,
    });
    await page.goto("/profile");
    await expect(page.getByTestId("profile-form")).toBeVisible();

    expect(await readIpcCommands(page)).not.toContain(
      "refresh_cloud_profile_now",
    );
    await expect(page.getByTestId("profile-cloud-state")).toHaveCount(0);
    await expect(page.getByTestId("profile-upload-consent")).toHaveCount(0);
  });
});

test.describe("/profile first-upload consent", () => {
  const pendingConsent = {
    session: LOGGED_IN,
    activeProfile: CLOUD_PROFILE_SIGNED_IN,
    cloudStatus: {
      state: "ready" as const,
      consent_pending: true,
      has_copy: true,
    },
  };

  test("a pending consent asks once, above the details it is about", async ({
    page,
  }) => {
    await setupTauriMock(page, pendingConsent);
    await page.goto("/profile");

    const consent = page.getByTestId("profile-upload-consent");
    await expect(consent).toBeVisible();

    // AD-16: the in-app copy names the account, never a provider or a region.
    await expect(consent).toContainText("Nixus Cloud");
    for (const forbidden of ["AWS", "Amazon", "DynamoDB", "us-east-1", "United States"]) {
      await expect(consent).not.toContainText(forbidden);
    }

    // The form stays on screen below it: a prompt that hid the details would ask the user to
    // consent to something they cannot see.
    const form = page.getByTestId("profile-form");
    await expect(form).toBeVisible();
    const consentBox = (await consent.boundingBox())!;
    const formBox = (await form.boundingBox())!;
    expect(consentBox.y).toBeLessThan(formBox.y);
  });

  test("accepting uploads and retires the prompt", async ({ page }) => {
    await setupTauriMock(page, pendingConsent);
    await page.goto("/profile");

    await page.getByTestId("profile-upload-consent-accept").click();

    await expect(page.getByTestId("profile-upload-consent")).toHaveCount(0);
    expect(await readIpcArgs(page, "answer_profile_upload")).toEqual([
      { source_key: `cloud:${CLOUD_PROFILE.dataset_id}`, accept: true },
    ]);
    await expect(page.getByTestId("profile-form")).toBeVisible();
  });

  test("declining retires the prompt and is never asked again", async ({
    page,
  }) => {
    await setupTauriMock(page, pendingConsent);
    await page.goto("/profile");

    await page.getByTestId("profile-upload-consent-decline").click();

    await expect(page.getByTestId("profile-upload-consent")).toHaveCount(0);
    expect(await readIpcArgs(page, "answer_profile_upload")).toEqual([
      { source_key: `cloud:${CLOUD_PROFILE.dataset_id}`, accept: false },
    ]);

    // The mock settles the answer the way Rust's per-subject state does, so a re-read of the
    // status is what would resurrect the prompt if the decline were not recorded.
    await page.reload();
    await expect(page.getByTestId("profile-form")).toBeVisible();
    await expect(page.getByTestId("profile-upload-consent")).toHaveCount(0);
  });

  test("a refused answer reports the contract refusal and leaves the prompt up", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      ...pendingConsent,
      answer_profile_upload: {
        kind: "reject",
        error: {
          type: "cloud_profile",
          message: "Your Nixus Cloud profile is temporarily unavailable.",
          recoverable: true,
        },
      },
    });
    await page.goto("/profile");

    await page.getByTestId("profile-upload-consent-accept").click();

    await expect(toastCount(page)).toHaveCount(1);
    await expect(toastCount(page).first()).toContainText(
      "Your Nixus Cloud profile is unavailable right now. Try again shortly.",
    );
    // Nothing was uploaded, so the question still stands.
    await expect(page.getByTestId("profile-upload-consent")).toBeVisible();
  });

  test("the consent prompt is fully localized in French", async ({ page }) => {
    await setupTauriMock(page, { ...pendingConsent, language: "fr" });
    await page.goto("/profile");

    const consent = page.getByTestId("profile-upload-consent");
    await expect(consent).toBeVisible();
    await expect(consent).not.toContainText("profile.");
    await expect(consent).toContainText("Nixus Cloud");
    await expect(
      page.getByTestId("profile-upload-consent-accept"),
    ).toHaveText("Enregistrer dans mon compte");
  });
});

/**
 * GATE (AD-15): "an `ai.invoke`-only session shows re-sign-in, then the AD-8 prompt after
 * re-sign-in" — the UI half of the Rust gate in `cloud_profile::e2e`.
 *
 * The two states in one test on purpose: the failure this gate exists for is the composition. A
 * pre-upgrade user whose refresh is silently a no-op is never prompted and never told, so proving
 * each state in isolation would prove nothing about the path between them (adversary C1).
 */
test.describe("/profile scope upgrade gate", () => {
  test("an ai.invoke-only session shows re-sign-in, then the upload prompt after signing in again", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudStatus: {
        state: "reauthentication_required",
        consent_pending: false,
        has_copy: true,
      },
    });
    await page.goto("/profile");

    const state = page.getByTestId("profile-cloud-state");
    await expect(state).toHaveAttribute(
      "data-cloud-state",
      "reauthentication-required",
    );
    // The legacy details are NOT offered for upload yet: the prompt is owed only after a GET that
    // actually reached the API, which this session cannot make.
    await expect(page.getByTestId("profile-upload-consent")).toHaveCount(0);
    await expect(page.getByTestId("profile-save")).toHaveCount(0);

    await page.getByTestId("profile-reauth-action").click();
    expect(await readIpcArgs(page, "start_login")).toEqual([
      { intent: { kind: "Login" }, entry: "SignIn" },
    ]);

    // The fresh sign-in grants the scope, so the next refresh reaches the API, finds no cloud
    // profile, and owes the AD-8 prompt for the legacy document still on disk.
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      cloudStatus: {
        state: "ready",
        consent_pending: true,
        has_copy: true,
      },
    });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-cloud-state")).toHaveCount(0);
    await expect(page.getByTestId("profile-upload-consent")).toBeVisible();
    await expect(
      page.getByTestId("profile-upload-consent-accept"),
    ).toBeVisible();
  });
});

test.describe("/profile name form", () => {
  test("no profile yet renders empty fields and no error", async ({ page }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: null });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-form")).toBeVisible();
    await expect(page.getByTestId("profile-first-name")).toHaveValue("");
    await expect(page.getByTestId("profile-last-name")).toHaveValue("");
    await expect(page.getByTestId("profile-save")).toBeEnabled();
    await expect(toastCount(page)).toHaveCount(0);
  });

  test("an existing profile populates both fields once the query resolves", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: SAVED_PROFILE });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-first-name")).toHaveValue("Ada");
    await expect(page.getByTestId("profile-last-name")).toHaveValue("Lovelace");
  });

  test("saving submits every field, passing through the ones it does not render", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: SAVED_PROFILE });
    await page.goto("/profile");

    const firstName = page.getByTestId("profile-first-name");
    await expect(firstName).toHaveValue("Ada");
    await firstName.fill("Grace");
    await page.getByTestId("profile-save").click();

    await expect(toastCount(page)).toHaveCount(1);

    const [args] = await readIpcArgs(page, "save_user_profile");
    expect(args).toEqual({
      // Threaded back so Rust can refuse a write aimed at a source that is no longer active; the
      // Cognito subject is deliberately absent from it (D3).
      source_key: "cloud:default",
      first_name: "Grace",
      last_name: "Lovelace",
      birth_date: "1985-03-14",
      income_bracket: "100k_149k",
      income_bracket_currency: "CAD",
      country_code: "CA",
      subdivision_code: "CA-QC",
    });
  });

  test("clearing a field submits null rather than an empty string", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: SAVED_PROFILE });
    await page.goto("/profile");

    const lastName = page.getByTestId("profile-last-name");
    await expect(lastName).toHaveValue("Lovelace");
    await lastName.fill("");
    await page.getByTestId("profile-save").click();

    await expect(toastCount(page)).toHaveCount(1);

    const [args] = await readIpcArgs(page, "save_user_profile");
    expect((args as Record<string, unknown>).last_name).toBeNull();
  });

  test("a field validation error lands on the field, not on a toast", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: SAVED_PROFILE,
      // The refusal carries no submitted value (AD-12): `field` and `reason` are the whole
      // machine-readable cause, and the UI resolves its own EN/FR sentence from them. A `first_name`
      // refusal has no reason-specific copy, so it lands on the generic one.
      save_user_profile: {
        kind: "reject",
        error: {
          type: "cloud_profile",
          code: "validation",
          message: "A profile field was refused.",
          field: "first_name",
          reason: "invalid_format",
          recoverable: true,
        },
      },
    });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-first-name")).toHaveValue("Ada");
    await page.getByTestId("profile-save").click();

    await expect(
      page.getByText("Nixus could not accept that value. Check it and try again."),
    ).toBeVisible();
    // The fixed Rust sentence is never rendered: it is an internal diagnostic, not copy.
    await expect(
      page.getByText("A profile field was refused."),
    ).toHaveCount(0);
    await expect(page.getByTestId("profile-first-name")).toHaveAttribute(
      "aria-invalid",
      "true",
    );
    await expect(toastCount(page)).toHaveCount(0);
  });

  test("a non-field error falls back to the save-failed toast", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: SAVED_PROFILE,
      save_user_profile: {
        kind: "reject",
        error: { type: "file", message: "Failed to write profile" },
      },
    });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-first-name")).toHaveValue("Ada");
    await page.getByTestId("profile-save").click();

    await expect(toastCount(page)).toHaveCount(1);
    await expect(
      page.locator("[data-sonner-toast]").getByText(/Failed to save/i),
    ).toBeVisible();
  });

  test("the save button reports its pending state and re-enables", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: SAVED_PROFILE,
      save_user_profile: {
        kind: "resolve",
        value: SAVED_PROFILE,
        delayMs: 1500,
      },
    });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-first-name")).toHaveValue("Ada");
    const save = page.getByTestId("profile-save");
    await save.click();

    await expect(save).toBeDisabled();
    await expect(save).toHaveText(/Saving/);
    await expect(save).toBeEnabled({ timeout: 10000 });
    await expect(save).toHaveText("Save");
  });

  test("the form is absent in every non-signed-in state of a cloud-linked profile", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: { status: "SessionExpired" },
      activeProfile: CLOUD_PROFILE,
    });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-sign-in-required")).toBeVisible();
    await expect(page.getByTestId("profile-form")).toHaveCount(0);
    const requested = await readIpcCommands(page);
    expect(requested).not.toContain("get_user_profile");
    expect(requested).not.toContain("get_tfsa_accumulated_limit");
  });
});

test.describe("/profile country selector", () => {
  test("the selector offers every country from get_countries plus an explicit unset option", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: null });
    await page.goto("/profile");

    const trigger = page.getByTestId("profile-country");
    await expect(trigger).toBeVisible();
    await expect(trigger).toHaveText("Select a country");

    await trigger.click();
    for (const label of ["Not specified", "Canada", "France", "Japan"]) {
      await expect(
        page.getByRole("option", { name: label, exact: true }),
      ).toBeVisible();
    }
  });

  test("an existing country_code populates the trigger and saves unchanged", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: SAVED_PROFILE });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-country")).toHaveText("Canada");

    await page.getByTestId("profile-save").click();
    await expect(toastCount(page)).toHaveCount(1);

    const [args] = await readIpcArgs(page, "save_user_profile");
    expect((args as Record<string, unknown>).country_code).toBe("CA");
  });

  test("selecting a country submits its alpha-2 code", async ({ page }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: null });
    await page.goto("/profile");

    await page.getByTestId("profile-country").click();
    await page.getByRole("option", { name: "Japan", exact: true }).click();
    await expect(page.getByTestId("profile-country")).toHaveText("Japan");

    await page.getByTestId("profile-save").click();
    await expect(toastCount(page)).toHaveCount(1);

    const [args] = await readIpcArgs(page, "save_user_profile");
    expect((args as Record<string, unknown>).country_code).toBe("JP");
  });

  test("choosing not specified submits null rather than an empty string", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: SAVED_PROFILE });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-country")).toHaveText("Canada");
    await page.getByTestId("profile-country").click();
    await page.getByRole("option", { name: "Not specified", exact: true }).click();

    await page.getByTestId("profile-save").click();
    await expect(toastCount(page)).toHaveCount(1);

    const [args] = await readIpcArgs(page, "save_user_profile");
    expect((args as Record<string, unknown>).country_code).toBeNull();
  });

  test("a country_code validation error lands on the field, not on a toast", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: SAVED_PROFILE,
      save_user_profile: {
        kind: "reject",
        error: {
          type: "cloud_profile",
          code: "validation",
          message: "A profile field was refused.",
          field: "country_code",
          reason: "not_allowed",
          recoverable: true,
        },
      },
    });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-country")).toHaveText("Canada");
    await page.getByTestId("profile-save").click();

    // The code the user picked is never echoed back at them: the refusal carries `not_allowed`
    // and the UI owns the sentence (AD-12).
    await expect(page.getByText("Pick a country from the list.")).toBeVisible();
    await expect(page.getByText(/ZZ/)).toHaveCount(0);
    await expect(page.getByTestId("profile-country")).toHaveAttribute(
      "aria-invalid",
      "true",
    );
    await expect(toastCount(page)).toHaveCount(0);
  });

  // A country whose dataset entry carries no name_fr must still render its English
  // name: name_en is the only guaranteed-non-empty display field (G6).
  test("a country with no French name falls back to its English name", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: null,
      countries: [
        { code: "CA", name_en: "Canada", name_fr: "Canada" },
        { code: "NU", name_en: "Niue" },
      ],
    });
    await page.goto("/profile");

    await page.getByTestId("profile-country").click();
    await expect(
      page.getByRole("option", { name: "Niue", exact: true }),
    ).toBeVisible();
  });
});

test.describe("/profile subdivision selector", () => {
  test("a country with subdivisions offers exactly its own, plus an unset option", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: null,
      countries: LOCATION_COUNTRIES,
    });
    await page.goto("/profile");

    await page.getByTestId("profile-country").click();
    await page.getByRole("option", { name: "Canada", exact: true }).click();

    await expect(page.getByTestId("profile-subdivision")).toBeVisible();
    const trigger = page.getByTestId("profile-subdivision-trigger");
    await expect(trigger).toHaveText("Select a state, province, or region");

    await trigger.click();
    // Scoped to the subdivision's own popup: the country popup stays mounted after
    // it closes, and it carries the same "Not specified" label.
    const popup = page.locator('[data-slot="select-content"][data-open]');
    await expect(popup).toHaveCount(1);
    for (const label of ["Not specified", "Quebec", "Ontario"]) {
      await expect(
        popup.getByRole("option", { name: label, exact: true }),
      ).toBeVisible();
    }
    for (const label of ["New York", "California"]) {
      await expect(
        page.getByRole("option", { name: label, exact: true }),
      ).toHaveCount(0);
    }
  });

  test("a country with no subdivisions does not offer the field at all", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: null,
      countries: LOCATION_COUNTRIES,
    });
    await page.goto("/profile");

    await page.getByTestId("profile-country").click();
    await page.getByRole("option", { name: "Holy See", exact: true }).click();
    await expect(page.getByTestId("profile-country")).toHaveText("Holy See");

    await expect(page.getByTestId("profile-subdivision")).toHaveCount(0);
  });

  test("no country selected means no field and no get_subdivisions call at all", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: null,
      countries: LOCATION_COUNTRIES,
    });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-form")).toBeVisible();
    await expect(page.getByTestId("profile-country")).toHaveText(
      "Select a country",
    );
    await expect(page.getByTestId("profile-subdivision")).toHaveCount(0);

    // The absent field alone would also pass with a query that ran and was merely
    // hidden; the recorded call count is what proves `enabled` is false.
    expect(await readIpcArgs(page, "get_subdivisions")).toEqual([]);
  });

  test("changing the country clears the subdivision and submits null", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: null,
      countries: LOCATION_COUNTRIES,
    });
    await page.goto("/profile");

    await page.getByTestId("profile-country").click();
    await page.getByRole("option", { name: "Canada", exact: true }).click();
    await page.getByTestId("profile-subdivision-trigger").click();
    await page.getByRole("option", { name: "Quebec", exact: true }).click();
    await expect(page.getByTestId("profile-subdivision-trigger")).toHaveText(
      "Quebec",
    );

    await page.getByTestId("profile-country").click();
    await page
      .getByRole("option", { name: "United States", exact: true })
      .click();

    await expect(page.getByTestId("profile-subdivision-trigger")).toHaveText(
      "Select a state, province, or region",
    );

    await page.getByTestId("profile-save").click();
    await expect(toastCount(page)).toHaveCount(1);

    const [args] = await readIpcArgs(page, "save_user_profile");
    expect((args as Record<string, unknown>).country_code).toBe("US");
    expect((args as Record<string, unknown>).subdivision_code).toBeNull();
  });

  test("returning to a country already viewed makes no second call", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: null,
      countries: LOCATION_COUNTRIES,
    });
    await page.goto("/profile");

    for (const country of ["Canada", "United States", "Canada"]) {
      await page.getByTestId("profile-country").click();
      await page.getByRole("option", { name: country, exact: true }).click();
      await expect(page.getByTestId("profile-country")).toHaveText(country);
      await expect(page.getByTestId("profile-subdivision")).toBeVisible();
    }

    expect(await readIpcArgs(page, "get_subdivisions")).toEqual([
      { country_code: "CA" },
      { country_code: "US" },
    ]);
  });

  test("in French a subdivision with no French name falls back to its English name", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: SAVED_PROFILE,
      countries: LOCATION_COUNTRIES,
      language: "fr",
    });
    await page.goto("/profile");

    await expect(page.locator("html")).toHaveAttribute("lang", "fr");
    await expect(page.getByTestId("profile-subdivision")).toBeVisible();

    await page.getByTestId("profile-subdivision-trigger").click();
    await expect(
      page.getByRole("option", { name: "Québec", exact: true }),
    ).toBeVisible();
    await expect(
      page.getByRole("option", { name: "Ontario", exact: true }),
    ).toBeVisible();

    for (const option of await page.getByRole("option").all()) {
      expect(((await option.textContent()) ?? "").trim()).not.toBe("");
    }
  });

  test("a subdivision_code validation error lands on the field, not on a toast", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: SAVED_PROFILE,
      countries: LOCATION_COUNTRIES,
      save_user_profile: {
        kind: "reject",
        error: {
          type: "cloud_profile",
          code: "validation",
          message: "A profile field was refused.",
          field: "subdivision_code",
          reason: "not_allowed",
          recoverable: true,
        },
      },
    });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-subdivision-trigger")).toHaveText(
      "Quebec",
    );
    await page.getByTestId("profile-save").click();

    await expect(
      page.getByText("Pick a state, province, or region from the list."),
    ).toBeVisible();
    await expect(page.getByTestId("profile-subdivision-trigger")).toHaveAttribute(
      "aria-invalid",
      "true",
    );
    await expect(toastCount(page)).toHaveCount(0);
  });
});

/** The five allow-listed ranges, in the order `profile_store.rs` declares them. */
const BRACKET_LABELS = [
  "Under 50,000",
  "50,000 – 99,999",
  "100,000 – 149,999",
  "150,000 – 249,999",
  "250,000 or more",
];

/** Mirrors `VALID_INCOME_BRACKET_CURRENCIES` — 20 codes, uppercase, unsorted. */
const CURRENCY_CODES = [
  "CAD",
  "USD",
  "EUR",
  "GBP",
  "AUD",
  "CHF",
  "JPY",
  "CNY",
  "INR",
  "MXN",
  "BRL",
  "SEK",
  "NOK",
  "DKK",
  "NZD",
  "SGD",
  "HKD",
  "ZAR",
  "KRW",
  "PLN",
];

/**
 * Base UI leaves a closed Select popup mounted, so once a spec has opened two selects an unscoped
 * `getByRole("option")` matches the shared "Not specified" label twice. The scope is `[data-open]`
 * rather than `:visible` deliberately: a closing popup keeps a non-empty box for the length of its
 * exit animation, so a visibility-based scope races that animation under load.
 */
function openPopup(page: Page) {
  return page.locator('[data-slot="select-content"][data-open]');
}

async function chooseOption(page: Page, triggerTestId: string, name: string) {
  await page.getByTestId(triggerTestId).click();
  await expect(openPopup(page)).toHaveCount(1);
  await openPopup(page)
    .getByRole("option", { name, exact: true })
    .click();
  await expect(openPopup(page)).toHaveCount(0);
}

test.describe("/profile income bracket and currency", () => {
  test("the bracket selector offers exactly the five allow-listed ranges plus an unset option", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: null });
    await page.goto("/profile");

    const trigger = page.getByTestId("profile-income-bracket");
    await expect(trigger).toBeVisible();
    await expect(trigger).toHaveText("Select an income range");

    await trigger.click();
    for (const label of BRACKET_LABELS) {
      await expect(
        page.getByRole("option", { name: label, exact: true }),
      ).toBeVisible();
    }
    // Five ranges plus the unset option and nothing else: a sixth range would be a
    // cut point Rust's allow-list rejects on save.
    await expect(page.getByRole("option")).toHaveCount(
      BRACKET_LABELS.length + 1,
    );
    await expect(
      page.getByRole("option", { name: "Not specified", exact: true }),
    ).toBeVisible();
  });

  test("bracket labels carry no currency symbol, because the currency is its own field", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: null });
    await page.goto("/profile");

    await page.getByTestId("profile-income-bracket").click();
    for (const option of await page.getByRole("option").all()) {
      const text = (await option.textContent()) ?? "";
      expect(text.trim()).not.toBe("");
      for (const symbol of ["$", "€", "£", "¥", "CAD", "USD"]) {
        expect(text).not.toContain(symbol);
      }
    }
  });

  test("the currency selector is present, unfilled, and offers the curated list", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: null });
    await page.goto("/profile");

    // Rendered without a bracket being chosen: a currency without a bracket is a
    // permitted state, and gating would make it unreachable.
    const trigger = page.getByTestId("profile-income-currency");
    await expect(trigger).toBeVisible();
    await expect(trigger).toHaveText("Select a currency");

    await trigger.click();
    await expect(page.getByRole("option")).toHaveCount(
      CURRENCY_CODES.length + 1,
    );
    // The unset entry is what is selected, so nothing was pre-filled from the
    // locale, from an account, or from any other derived guess (G3).
    await expect(
      page.locator('[role="option"][aria-selected="true"]'),
    ).toHaveText("Not specified");
    for (const code of CURRENCY_CODES) {
      await expect(
        page.getByRole("option", { name: code, exact: true }),
      ).toHaveCount(1);
    }
  });

  test("an untouched form submits null for both income fields rather than a guess", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: null });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-income-currency")).toBeVisible();
    await page.getByTestId("profile-save").click();
    await expect(toastCount(page)).toHaveCount(1);

    const [args] = await readIpcArgs(page, "save_user_profile");
    expect((args as Record<string, unknown>).income_bracket).toBeNull();
    expect(
      (args as Record<string, unknown>).income_bracket_currency,
    ).toBeNull();
  });

  test("selecting a bracket and a currency submits the code and the uppercase currency", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: null });
    await page.goto("/profile");

    await chooseOption(page, "profile-income-bracket", "150,000 – 249,999");
    await chooseOption(page, "profile-income-currency", "EUR");
    await expect(page.getByTestId("profile-income-currency")).toHaveText("EUR");

    await page.getByTestId("profile-save").click();
    await expect(toastCount(page)).toHaveCount(1);

    const [args] = await readIpcArgs(page, "save_user_profile");
    expect((args as Record<string, unknown>).income_bracket).toBe("150k_249k");
    expect((args as Record<string, unknown>).income_bracket_currency).toBe(
      "EUR",
    );
  });

  test("an existing pair populates both triggers and saves unchanged", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: SAVED_PROFILE });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-income-bracket")).toHaveText(
      "100,000 – 149,999",
    );
    await expect(page.getByTestId("profile-income-currency")).toHaveText("CAD");
    await expect(
      page.getByTestId("profile-income-currency-hint"),
    ).toHaveCount(0);

    await page.getByTestId("profile-save").click();
    await expect(toastCount(page)).toHaveCount(1);

    const [args] = await readIpcArgs(page, "save_user_profile");
    expect((args as Record<string, unknown>).income_bracket).toBe("100k_149k");
    expect((args as Record<string, unknown>).income_bracket_currency).toBe(
      "CAD",
    );
  });

  test("a bracket with no currency submits and the rejection lands on the currency field", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: null,
      save_user_profile: {
        kind: "reject",
        error: {
          type: "cloud_profile",
          code: "validation",
          message: "A profile field was refused.",
          field: "income_bracket_currency",
          reason: "required",
          recoverable: true,
        },
      },
    });
    await page.goto("/profile");

    await page.getByTestId("profile-income-bracket").click();
    await page.getByRole("option", { name: "Under 50,000", exact: true }).click();
    await expect(page.getByTestId("profile-income-currency")).toHaveText(
      "Select a currency",
    );

    await page.getByTestId("profile-save").click();

    const [args] = await readIpcArgs(page, "save_user_profile");
    expect((args as Record<string, unknown>).income_bracket).toBe("under_50k");
    expect(
      (args as Record<string, unknown>).income_bracket_currency,
    ).toBeNull();

    // The field-specific copy, not the generic sentence: a bracket without a currency is reported
    // against the currency the user has yet to pick, and the shipped wording says exactly that.
    await expect(
      page.getByText(
        "Pick the currency this range is in so Nixus reads the scale correctly.",
      ),
    ).toBeVisible();
    await expect(page.getByTestId("profile-income-currency")).toHaveAttribute(
      "aria-invalid",
      "true",
    );
    await expect(page.getByTestId("profile-income-bracket")).not.toHaveAttribute(
      "aria-invalid",
      "true",
    );
    await expect(toastCount(page)).toHaveCount(0);
  });

  test("an invalid bracket rejection lands on the bracket field, not on a toast", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: SAVED_PROFILE,
      save_user_profile: {
        kind: "reject",
        error: {
          type: "cloud_profile",
          code: "validation",
          message: "A profile field was refused.",
          field: "income_bracket",
          reason: "not_allowed",
          recoverable: true,
        },
      },
    });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-income-bracket")).toHaveText(
      "100,000 – 149,999",
    );
    await page.getByTestId("profile-save").click();

    await expect(
      page.getByText("Pick an income range from the list."),
    ).toBeVisible();
    await expect(page.getByText(/bracket-3/)).toHaveCount(0);
    await expect(page.getByTestId("profile-income-bracket")).toHaveAttribute(
      "aria-invalid",
      "true",
    );
    await expect(toastCount(page)).toHaveCount(0);
  });

  test("choosing not specified for a bracket submits null rather than an empty string", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: SAVED_PROFILE });
    await page.goto("/profile");

    await expect(page.getByTestId("profile-income-bracket")).toHaveText(
      "100,000 – 149,999",
    );
    await chooseOption(page, "profile-income-bracket", "Not specified");
    await chooseOption(page, "profile-income-currency", "Not specified");

    await page.getByTestId("profile-save").click();
    await expect(toastCount(page)).toHaveCount(1);

    const [args] = await readIpcArgs(page, "save_user_profile");
    expect((args as Record<string, unknown>).income_bracket).toBeNull();
    expect(
      (args as Record<string, unknown>).income_bracket_currency,
    ).toBeNull();
  });

  test("in French the bracket labels are translated and no raw key leaks", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      profile: null,
      language: "fr",
    });
    await page.goto("/profile");

    await expect(page.locator("html")).toHaveAttribute("lang", "fr");
    await expect(page.getByTestId("profile-income-bracket")).toHaveText(
      "Sélectionner une tranche de revenu",
    );

    await page.getByTestId("profile-income-bracket").click();
    for (const label of [
      "Moins de 50 000",
      "50 000 – 99 999",
      "250 000 ou plus",
    ]) {
      await expect(
        page.getByRole("option", { name: label, exact: true }),
      ).toBeVisible();
    }
    await expect(page.getByTestId("profile-page")).not.toContainText("profile.");
  });

  test("the hint appears only while a bracket has no currency", async ({
    page,
  }) => {
    await setupTauriMock(page, { session: LOGGED_IN, profile: null });
    await page.goto("/profile");

    const hint = page.getByTestId("profile-income-currency-hint");
    await expect(hint).toHaveCount(0);

    await chooseOption(page, "profile-income-bracket", "250,000 or more");
    await expect(hint).toBeVisible();

    await chooseOption(page, "profile-income-currency", "JPY");
    await expect(hint).toHaveCount(0);
  });
});

test.describe("profile picture", () => {
  /** A real 69-byte 1x1 RGB PNG. Decodable on purpose: a fake payload fires `onError` and every
   *  populated-state assertion below would silently be testing the broken-image fallback. */
  const SEEDED_AVATAR_BASE64 =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR42mO45ucEAANkAWfD6YMNAAAAAElFTkSuQmCC";
  /** What a successful upload stores, mirroring the mock. A DIFFERENT payload from the seeded one,
   *  so "the original survived a failed replace" cannot pass when the replace actually landed. */
  const WRITTEN_AVATAR_BASE64 =
    "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR42mP4z8AARAwQCgAf7gP9Y167WwAAAABJRU5ErkJggg==";

  const SEEDED_AVATAR: MockUserAvatar = {
    mime_type: "image/png",
    image_base64: SEEDED_AVATAR_BASE64,
    uploaded_at: "2026-09-01T08:00:00+00:00",
  };

  const PICKED_PATH = "/Users/tester/Pictures/2026/face.png";

  /** The signed-in, cloud-linked, entitlement-resolvable baseline every test here starts from. */
  const SIGNED_IN = {
    session: LOGGED_IN,
    activeProfile: CLOUD_PROFILE_SIGNED_IN,
  } as const;

  async function gotoProfile(page: Page, options: AuthOptions) {
    await setupTauriMock(page, options);
    await page.goto("/profile");
    await expect(page.getByTestId("profile-avatar")).toBeVisible();
  }

  /**
   * Whether an element is actually a circle, so "round" is asserted rather than assumed.
   *
   * Compared against the box rather than to a literal: `rounded-full` compiles to
   * `calc(infinity * 1px)` in Tailwind v4, so the computed value is a huge px figure and never the
   * `50%` a naive assertion would expect — while `rounded-md`'s 6px fails this on any avatar-sized
   * box, which is what makes it a real discriminator.
   */
  function isRound(page: Page, testId: string) {
    return page.getByTestId(testId).evaluate((node) => {
      const radius = Number.parseFloat(getComputedStyle(node).borderRadius);
      const { width, height } = node.getBoundingClientRect();
      return (
        Number.isFinite(radius) &&
        width > 0 &&
        radius >= Math.max(width, height) / 2
      );
    });
  }

  test("an account with no picture keeps the placeholder on both surfaces and reports nothing", async ({
    page,
  }) => {
    // Given a signed-in account that has never uploaded a picture
    await gotoProfile(page, { ...SIGNED_IN, avatar: null });

    // Then /profile offers the add action against the placeholder, with no error surface
    await expect(page.getByTestId("profile-avatar-placeholder")).toBeVisible();
    await expect(page.getByTestId("profile-avatar-image")).toHaveCount(0);
    await expect(page.getByTestId("profile-avatar-upload")).toHaveAccessibleName(
      "Add a picture",
    );
    await expect(page.getByTestId("profile-avatar-error")).toHaveCount(0);

    // And the account trigger keeps the CircleUser it always had
    await page.goto("/");
    await expect(page.getByTestId("profile-menu-icon")).toBeVisible();
    await expect(page.getByTestId("profile-menu-avatar")).toHaveCount(0);
  });

  test("a stored picture renders round on /profile and in the account trigger", async ({
    page,
  }) => {
    // Given the signed-in account already has a picture
    await gotoProfile(page, { ...SIGNED_IN, avatar: SEEDED_AVATAR });

    // Then the page shows it as a round image with real alt text, and the placeholder is gone
    const image = page.getByTestId("profile-avatar-image");
    await expect(image).toBeVisible();
    await expect(image).toHaveAttribute(
      "src",
      `data:image/png;base64,${SEEDED_AVATAR_BASE64}`,
    );
    await expect(image).toHaveAttribute("alt", "Your profile picture");
    await expect(page.getByTestId("profile-avatar-placeholder")).toHaveCount(0);
    expect(await isRound(page, "profile-avatar-image")).toBe(true);
    // The action becomes a replace, because there is now something to replace.
    await expect(page.getByTestId("profile-avatar-upload")).toHaveAccessibleName(
      "Replace picture",
    );

    // And the same face replaces the placeholder in the always-mounted trigger
    await page.goto("/");
    const trigger = page.getByTestId("profile-menu-avatar");
    await expect(trigger).toBeVisible();
    await expect(trigger).toHaveAttribute(
      "src",
      `data:image/png;base64,${SEEDED_AVATAR_BASE64}`,
    );
    await expect(page.getByTestId("profile-menu-icon")).toHaveCount(0);
    expect(await isRound(page, "profile-menu-avatar")).toBe(true);
    // Decorative there: the trigger's own accessible name already names the account.
    await expect(trigger).toHaveAttribute("alt", "");
  });

  test("uploading a valid picture sends only the path, then paints both surfaces and survives a reload", async ({
    page,
  }) => {
    // Given an account with no picture and a valid file waiting in the picker
    await gotoProfile(page, {
      ...SIGNED_IN,
      avatar: null,
      pickedPath: PICKED_PATH,
    });

    // When the user uploads it
    await page.getByTestId("profile-avatar-upload").click();

    // Then the stored derivative paints in place of the placeholder
    const image = page.getByTestId("profile-avatar-image");
    await expect(image).toBeVisible();
    await expect(image).toHaveAttribute(
      "src",
      `data:image/png;base64,${WRITTEN_AVATAR_BASE64}`,
    );
    await expect(page.getByTestId("profile-avatar-placeholder")).toHaveCount(0);
    await expect(page.getByTestId("profile-avatar-error")).toHaveCount(0);

    // And exactly the picked path plus the resolver's key crossed IPC — never bytes, and never a
    // subject: the key names the DATASET, which is what lets it cross at all (D3)
    expect(await readIpcArgs(page, "set_user_avatar")).toEqual([
      {
        source_key: `cloud:${CLOUD_PROFILE_SIGNED_IN.dataset_id}`,
        file_path: PICKED_PATH,
      },
    ]);
    // Validation ran before the write, so a bad file could never have reached the store
    const commands = await readIpcCommands(page);
    expect(commands.indexOf("validate_project_image")).toBeLessThan(
      commands.indexOf("set_user_avatar"),
    );

    // And it is still there after a reload, which is what "survives restart" means here
    await page.reload();
    await expect(page.getByTestId("profile-avatar-image")).toHaveAttribute(
      "src",
      `data:image/png;base64,${WRITTEN_AVATAR_BASE64}`,
    );

    // And the account trigger reads the same stored picture
    await page.goto("/");
    await expect(page.getByTestId("profile-menu-avatar")).toHaveAttribute(
      "src",
      `data:image/png;base64,${WRITTEN_AVATAR_BASE64}`,
    );
  });

  test("replacing a picture writes once and leaves the previous payload nowhere on screen", async ({
    page,
  }) => {
    // Given an account that already has a picture
    await gotoProfile(page, {
      ...SIGNED_IN,
      avatar: SEEDED_AVATAR,
      pickedPath: PICKED_PATH,
    });
    await expect(page.getByTestId("profile-avatar-image")).toHaveAttribute(
      "src",
      `data:image/png;base64,${SEEDED_AVATAR_BASE64}`,
    );

    // When the user replaces it
    await page.getByTestId("profile-avatar-upload").click();

    // Then the new derivative is on screen and the old payload is gone entirely
    await expect(page.getByTestId("profile-avatar-image")).toHaveAttribute(
      "src",
      `data:image/png;base64,${WRITTEN_AVATAR_BASE64}`,
    );
    await expect(
      page.locator(`img[src*="${SEEDED_AVATAR_BASE64}"]`),
    ).toHaveCount(0);
    // One write, not two: the replace is an upsert, never an add on top of a remove
    expect(await readIpcArgs(page, "set_user_avatar")).toEqual([
      {
        source_key: `cloud:${CLOUD_PROFILE_SIGNED_IN.dataset_id}`,
        file_path: PICKED_PATH,
      },
    ]);
  });

  /* The picker refuses before anything is stored, so this is the path that must NOT reach the
   * write — and must not cost the user the picture they already had. */
  test("a file the validator refuses is reported in profile copy with no write and no loss", async ({
    page,
  }) => {
    // Given a stored picture and an oversized file in the picker
    await gotoProfile(page, {
      ...SIGNED_IN,
      avatar: SEEDED_AVATAR,
      pickedPath: PICKED_PATH,
      validateRejectField: "project_image_too_large",
    });

    // When the user tries to replace with it
    await page.getByTestId("profile-avatar-upload").click();

    // Then the refusal names the cause in profile-owned copy, not project copy
    const error = page.getByTestId("profile-avatar-error");
    await expect(error).toHaveText(
      "That picture is larger than 4 MB. Pick a smaller one.",
    );
    await expect(error).not.toContainText("project");
    // And nothing was written, and the previous picture is still exactly as it was
    expect(await readIpcCommands(page)).not.toContain("set_user_avatar");
    await expect(page.getByTestId("profile-avatar-image")).toHaveAttribute(
      "src",
      `data:image/png;base64,${SEEDED_AVATAR_BASE64}`,
    );
    // The page stays usable: the rest of the profile is untouched by a picture refusal
    await expect(page.getByTestId("profile-first-name")).toBeVisible();
  });

  /* The one refusal with no project counterpart: the source passed every check and no derivative
   * under the stored ceiling could be produced from it. */
  test("a picture that cannot be downscaled reports its own cause and keeps the previous one", async ({
    page,
  }) => {
    await gotoProfile(page, {
      ...SIGNED_IN,
      avatar: SEEDED_AVATAR,
      pickedPath: PICKED_PATH,
      writeRejectField: "user_avatar_unprocessable",
    });

    await page.getByTestId("profile-avatar-upload").click();

    await expect(page.getByTestId("profile-avatar-error")).toHaveText(
      "That picture could not be prepared for use. Pick another one.",
    );
    await expect(page.getByTestId("profile-avatar-image")).toHaveAttribute(
      "src",
      `data:image/png;base64,${SEEDED_AVATAR_BASE64}`,
    );
  });

  test("an unmapped rejection degrades to the generic profile failure, never to a file diagnosis", async ({
    page,
  }) => {
    // Given a write that fails for a reason this build has no wording for. A database fault is not
    // a bad file, so naming a file cause would send the user to replace a picture that was fine.
    await gotoProfile(page, {
      ...SIGNED_IN,
      avatar: null,
      pickedPath: PICKED_PATH,
      writeRejectField: "some_field_this_build_never_heard_of",
    });

    await page.getByTestId("profile-avatar-upload").click();

    await expect(page.getByTestId("profile-avatar-error")).toHaveText(
      "That picture couldn't be saved. Please try again.",
    );
  });

  test("a dismissed picker changes nothing and reports nothing", async ({
    page,
  }) => {
    // Given a stored picture and a picker the user dismisses
    await gotoProfile(page, {
      ...SIGNED_IN,
      avatar: SEEDED_AVATAR,
      pickedPath: null,
    });

    await page.getByTestId("profile-avatar-upload").click();

    await expect(page.getByTestId("profile-avatar-error")).toHaveCount(0);
    expect(await readIpcCommands(page)).not.toContain("validate_project_image");
    expect(await readIpcCommands(page)).not.toContain("set_user_avatar");
    await expect(page.getByTestId("profile-avatar-image")).toHaveAttribute(
      "src",
      `data:image/png;base64,${SEEDED_AVATAR_BASE64}`,
    );
  });

  test("an Advance account's picture carries the Nixus gradient ring", async ({
    page,
  }) => {
    await gotoProfile(page, {
      ...SIGNED_IN,
      avatar: SEEDED_AVATAR,
      cloudAiPremium: { kind: "resolve", value: true },
    });

    const ring = await page.evaluate(() => {
      const image = document.querySelector('[data-testid="profile-avatar-image"]');
      const wrapper = image?.closest('[data-slot="avatar-ring"]');
      if (image === null || wrapper === null || wrapper === undefined) return null;
      return {
        image: getComputedStyle(wrapper).backgroundImage,
        width: getComputedStyle(wrapper).paddingTop,
        radius: getComputedStyle(wrapper).borderTopLeftRadius,
      };
    });

    expect(ring).not.toBeNull();
    if (ring === null) return;
    expect(ring.image).toContain("linear-gradient");
    // A gradient with no width would be invisible, which is the failure a colour-only check misses.
    expect(ring.width).not.toBe("0px");
    expect(ring.radius).not.toBe("0px");
    await expect(page.getByTestId("profile-avatar-image")).toHaveAttribute(
      "data-premium",
      "true",
    );
  });

  test("a non-Advance account's picture gets no ring on either surface", async ({
    page,
  }) => {
    await gotoProfile(page, {
      ...SIGNED_IN,
      avatar: SEEDED_AVATAR,
      cloudAiPremium: { kind: "resolve", value: false },
    });

    await expect(page.getByTestId("profile-avatar-image")).toBeVisible();
    await expect(page.locator('[data-slot="avatar-ring"]')).toHaveCount(0);
    expect(
      await page.getByTestId("profile-avatar-image").getAttribute("data-premium"),
    ).toBeNull();

    await page.goto("/");
    expect(
      await page.getByTestId("profile-menu-avatar").getAttribute("data-premium"),
    ).toBeNull();
  });

  /* The gate that closes the "another subject signs in" row from the other side: a surface with no
   * confirmed account may not read an avatar at all, so there is never a face to leak. */
  test("no avatar is read while the session is not a confirmed logged-in account", async ({
    page,
  }) => {
    for (const session of [
      { status: "LoggedOut" } as const,
      { status: "SessionExpired" } as const,
    ]) {
      await setupTauriMock(page, {
        session,
        activeProfile: CLOUD_PROFILE,
        datasets: PICKER_DATASETS,
        avatar: SEEDED_AVATAR,
      });
      await page.goto("/profile");
      await expect(page.getByTestId("profile-page")).toBeVisible();

      expect(await readIpcCommands(page)).not.toContain("get_user_avatar");
      await expect(page.getByTestId("profile-avatar-image")).toHaveCount(0);
      await expect(
        page.locator(`img[src*="${SEEDED_AVATAR_BASE64}"]`),
      ).toHaveCount(0);
    }
  });

  test("a local profile never reads an account picture from the always-mounted trigger", async ({
    page,
  }) => {
    // Given a local profile: it has no account, so the avatar command must never be reached
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: LOCAL_PROFILE,
      avatar: SEEDED_AVATAR,
    });
    await page.goto("/");
    await expect(page.getByTestId("profile-menu-trigger")).toBeVisible();

    expect(await readIpcCommands(page)).not.toContain("get_user_avatar");
    await expect(page.getByTestId("profile-menu-avatar")).toHaveCount(0);
  });

  test("the upload control and its refusals are fully localized in French", async ({
    page,
  }) => {
    await gotoProfile(page, {
      ...SIGNED_IN,
      avatar: null,
      pickedPath: PICKED_PATH,
      validateRejectField: "project_image_content_mismatch",
      language: "fr",
    });

    await expect(page.getByTestId("profile-avatar-upload")).toHaveAccessibleName(
      "Ajouter une photo",
    );
    await page.getByTestId("profile-avatar-upload").click();
    await expect(page.getByTestId("profile-avatar-error")).toHaveText(
      "Le contenu de ce fichier n'est pas une image PNG ou JPEG valide.",
    );
    // A raw key on screen means a missing FR entry, which the locale parity test cannot see in JSX.
    await expect(page.getByTestId("profile-avatar")).not.toContainText(
      "profile.avatar.",
    );
  });
});

/**
 * The header trigger's geometry, which is a contract rather than a styling preference: a face is
 * unreadable at the 20px the placeholder glyph used to be, and the enlarged picture may not buy its
 * legibility by shrinking the target it sits in or by moving the search field beside it.
 *
 * Measured from the live layout, never from class names: `size-9` on the picture and `size-10` on
 * the button are two independent decisions in two different files, and a shared-package change to
 * the `icon` variant could satisfy both class assertions while producing a 28px face in a 32px
 * button. Only the box the browser actually resolved proves the result.
 */
test.describe("account trigger geometry", () => {
  // 36px: the redesign's gradient monogram needs the extra 4px for two legible initials.
  const AVATAR_PX = 36;
  const MIN_TARGET_PX = 40;

  /** The rendered box of the trigger and whichever face it is currently painting. */
  async function measureTrigger(page: Page) {
    return page.evaluate(() => {
      const trigger = document.querySelector(
        '[data-testid="profile-menu-trigger"]',
      );
      const face =
        document.querySelector('[data-testid="profile-menu-avatar"]') ??
        document.querySelector('[data-testid="profile-menu-icon"]');
      if (trigger === null || face === null) return null;

      const box = (node: Element) => {
        const { width, height } = node.getBoundingClientRect();
        return { width, height };
      };
      // The padding box, not the border box: a ring drawn outside the declared size must not be
      // counted as picture, or a 28px face inside a 4px border would measure as a passing 32px.
      const style = getComputedStyle(face);
      const border =
        Number.parseFloat(style.borderTopWidth) +
        Number.parseFloat(style.borderBottomWidth);
      const faceBox = box(face);
      return {
        trigger: box(trigger),
        face: {
          width: faceBox.width - border,
          height: faceBox.height - border,
        },
      };
    });
  }

  const SEEDED: MockUserAvatar = {
    mime_type: "image/png",
    image_base64:
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR42mO45ucEAANkAWfD6YMNAAAAAElFTkSuQmCC",
    uploaded_at: "2026-09-01T08:00:00+00:00",
  };

  for (const [label, avatar] of [
    ["placeholder", null],
    ["picture", SEEDED],
  ] as const) {
    test(`renders a 32px ${label} inside a target of at least 40px`, async ({
      page,
    }) => {
      // Given a signed-in account, with and without a stored picture
      await setupTauriMock(page, {
        session: LOGGED_IN,
        activeProfile: CLOUD_PROFILE_SIGNED_IN,
        avatar,
      });

      // When the shell paints the always-mounted trigger
      await page.goto("/");
      await expect(page.getByTestId("profile-menu-trigger")).toBeVisible();
      const measured = await measureTrigger(page);

      // Then the face is 32px and the target it sits in is at least 40px in both axes
      expect(measured).not.toBeNull();
      if (measured === null) return;
      expect(Math.round(measured.face.width)).toBe(AVATAR_PX);
      expect(Math.round(measured.face.height)).toBe(AVATAR_PX);
      expect(measured.trigger.width).toBeGreaterThanOrEqual(MIN_TARGET_PX);
      expect(measured.trigger.height).toBeGreaterThanOrEqual(MIN_TARGET_PX);
    });
  }

  test("the ring costs the picture no pixels", async ({ page }) => {
    // Given the same account, entitled and not
    const measure = async (premium: boolean) => {
      await setupTauriMock(page, {
        session: LOGGED_IN,
        activeProfile: CLOUD_PROFILE_SIGNED_IN,
        avatar: SEEDED,
        cloudAiPremium: { kind: "resolve", value: premium },
      });
      await page.goto("/");
      await expect(page.getByTestId("profile-menu-avatar")).toBeVisible();
      return measureTrigger(page);
    };

    // When each renders
    const entitled = await measure(true);
    const plain = await measure(false);

    // Then the ring is drawn outside the picture rather than taken out of it
    expect(entitled).not.toBeNull();
    expect(plain).not.toBeNull();
    if (entitled === null || plain === null) return;
    expect(entitled.face).toEqual(plain.face);
    expect(Math.round(entitled.face.width)).toBe(AVATAR_PX);
    // And it still fits the target, so the ring cannot overflow the affordance it decorates
    expect(entitled.trigger.width).toBeGreaterThanOrEqual(MIN_TARGET_PX);
  });

  test("enlarging the trigger leaves the search field where it was", async ({
    page,
  }) => {
    // Given the header, whose search field is centred independently of this trigger
    const searchBox = async (avatar: MockUserAvatar | null) => {
      await setupTauriMock(page, {
        session: LOGGED_IN,
        activeProfile: CLOUD_PROFILE_SIGNED_IN,
        avatar,
      });
      await page.goto("/");
      await expect(page.getByTestId("profile-menu-trigger")).toBeVisible();
      return page.getByTestId("topbar-search-trigger").boundingBox();
    };

    // When the trigger carries a placeholder, then a picture
    const withPlaceholder = await searchBox(null);
    const withPicture = await searchBox(SEEDED);

    // Then the field is byte-identical in both, so the avatar never shifted the header
    expect(withPlaceholder).not.toBeNull();
    expect(withPicture).toEqual(withPlaceholder);
  });

  test("the trigger stays vertically centred in the header band", async ({
    page,
  }) => {
    await setupTauriMock(page, {
      session: LOGGED_IN,
      activeProfile: CLOUD_PROFILE_SIGNED_IN,
      avatar: SEEDED,
    });
    await page.goto("/");
    await expect(page.getByTestId("profile-menu-trigger")).toBeVisible();

    // The 40px target has to fit the 56px bar with even room above and below it, or the enlarged
    // trigger crops against the chrome edge instead of merely looking off-centre.
    const centred = await page.evaluate(() => {
      const trigger = document
        .querySelector('[data-testid="profile-menu-trigger"]')
        ?.getBoundingClientRect();
      const header = document.querySelector("header")?.getBoundingClientRect();
      if (trigger === undefined || header === undefined) return null;
      return {
        above: trigger.top - header.top,
        below: header.bottom - trigger.bottom,
        fits: trigger.height <= header.height,
      };
    });

    expect(centred).not.toBeNull();
    if (centred === null) return;
    expect(centred.fits).toBe(true);
    expect(Math.abs(centred.above - centred.below)).toBeLessThanOrEqual(1);
    expect(centred.above).toBeGreaterThan(0);
  });
});

test.describe("/profile birth-date picker", () => {
  test("the dropdown caption keeps its layout and controls, and shares the six-week grid", async ({
    page,
  }) => {
    // Given the one date field whose caption is month/year dropdowns
    await setupTauriMock(page, { session: LOGGED_IN, profile: SAVED_PROFILE });
    await page.goto("/profile");
    const trigger = page.getByTestId("profile-birth-date").getByRole("button").first();
    await expect(trigger).toContainText("Mar 14, 1985");

    // When it opens
    await trigger.click();
    const popup = page.locator("[data-slot=popover-content]");
    await expect(page.getByRole("grid")).toBeVisible();
    await expect
      .poll(() => popup.evaluate((el) => getComputedStyle(el).transform))
      .toBe("none");
    await popup
      .getByRole("combobox", { name: "Choose the Month" })
      .selectOption({ label: "September" });
    await expect(popup.locator("[role=status]")).toHaveText("September 1985");

    // Then both dropdowns are there, and both arrows stay compact on the caption
    // row and clear of them
    await expect(popup.getByRole("combobox")).toHaveCount(2);
    const arrows = await popup.evaluate((el) => {
      const dropdowns = el.querySelector("select")?.parentElement?.parentElement;
      if (dropdowns === undefined || dropdowns === null) throw new Error("no dropdown caption");
      const row = dropdowns.getBoundingClientRect();
      return Array.from(el.querySelectorAll("nav button")).map((arrow) => {
        const b = arrow.getBoundingClientRect();
        return {
          size: [Math.round(b.width), Math.round(b.height)],
          onCaptionRow: b.top + b.height / 2 > row.top && b.top + b.height / 2 < row.bottom,
          clearOfDropdowns: b.right <= row.left || b.left >= row.right,
        };
      });
    });
    const compactAndClear = { size: [28, 28], onCaptionRow: true, clearOfDropdowns: true };
    expect(arrows).toEqual([compactAndClear, compactAndClear]);

    // And a month that naturally spans five week rows still renders six
    await expect(popup.locator("tbody tr")).toHaveCount(6);
  });
});

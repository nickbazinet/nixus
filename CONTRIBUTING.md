# Contributing to Nixus

Thanks for your interest in Nixus. This guide covers how to clone the repo, run the apps locally, and understand the codebase.

For what Nixus is and who it's for, see the [README](README.md).

---

## Repository layout

This is a **pnpm monorepo** with three packages:

| Package | Path | Purpose |
| ------- | ---- | ------- |
| `@nixus/desktop` | `apps/desktop/` | Tauri desktop app — module shell + Finance module |
| `@nixus/web` | `apps/web/` | Public marketing site (TanStack Start) |
| `@nixus/shared` | `packages/shared/` | Shared UI primitives and design tokens |

---

## Prerequisites

- **[pnpm](https://pnpm.io/)** >= 9
- **Node.js** 26 LTS (see `.nvmrc`)
- **Rust** — install via [rustup](https://rustup.rs/). The repo pins its toolchain in
  `rust-toolchain.toml` (currently **1.94.1**, also declared as `rust-version` in
  `apps/desktop/src-tauri/Cargo.toml`), so rustup selects the right compiler for you
  automatically — there is nothing to choose.
- **bindgen + libclang** — required for every Rust build, not optional. `rusqlite`'s
  `preupdate_hook` feature turns on `buildtime_bindgen` in `libsqlite3-sys`, so the
  SQLite bindings are generated at build time by bindgen, which links libclang.
  - **macOS**: included in the Xcode Command Line Tools (below). Nothing else to do.
  - **Windows**: install [LLVM](https://github.com/llvm/llvm-project/releases) (or
    `choco install llvm`) and set `LIBCLANG_PATH` to its `bin` directory, e.g.
    `setx LIBCLANG_PATH "C:\Program Files\LLVM\bin"`. Without it the build fails with
    `Unable to find libclang`.
  - **Linux** (not a shipping target, but the app compiles): `apt install libclang-dev`.
- **macOS**: Xcode Command Line Tools (`xcode-select --install`)
- **Windows**: [Microsoft C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/), [WebView2](https://developer.microsoft.com/en-us/microsoft-edge/webview2/) (pre-installed on Windows 10+ since 2022)

---

## Quick start

For a new developer getting the desktop app running locally:

```bash
# 1. Clone and enter the repo
git clone https://github.com/nickbazinet/nixus.git && cd nixus

# 2. Install dependencies
pnpm install

# 3. Install Playwright browser for E2E tests (optional, recommended)
pnpm --filter @nixus/desktop exec playwright install chromium

# 4. Verify Rust toolchain
cargo --version

# 5. Launch the full desktop app (Tauri + Rust backend + hot reload)
pnpm desktop:tauri dev
```

That opens the native **Nixus** window (1280×800). The Vite dev server starts automatically on port 1420.

### Frontend-only (no Rust backend)

Useful for UI work when you don't need live data or Tauri IPC:

```bash
pnpm desktop:dev
```

Opens http://localhost:1420 in the browser. `invoke()` calls won't work — data-dependent features show empty states or errors.

### Marketing site

```bash
pnpm --filter @nixus/web dev
```

Opens http://localhost:3000. See [`apps/web/README.md`](apps/web/README.md) for web-specific details.

### First-run notes

- The SQLite database is created automatically on first desktop launch.
- AI features (chat, CC import) require credentials — configure them in **Settings** inside the app, or see [AI features](#ai-features-finance-module) below. The app works without AI; all other features are unaffected.

---

## Monorepo commands

Run these from the repo root. Use `pnpm --filter <package>` to target a specific workspace.

| Command | Description |
| ------- | ----------- |
| `pnpm desktop:dev` | Desktop frontend only (Vite on :1420) |
| `pnpm desktop:tauri dev` | Full Tauri desktop app |
| `pnpm desktop:tauri build` | Build desktop installer (.dmg / .msi) |
| `pnpm desktop:build` | Typecheck + Vite build for desktop frontend |
| `pnpm --filter @nixus/web dev` | Marketing site dev server (:3000) |
| `pnpm --filter @nixus/web build` | Static prerender to `apps/web/.output/public/` |
| `pnpm --filter @nixus/shared typecheck` | Typecheck shared package |

---

## Tech stack

| Layer | Technology |
| ----- | ---------- |
| Monorepo | pnpm workspaces |
| Framework | [Tauri 2](https://v2.tauri.app/) (Rust + webview) |
| Frontend | React 19, TypeScript 5.8, Vite 7 |
| Routing | TanStack Router (file-based) |
| State | TanStack React Query (server-state), React Hook Form (forms) |
| Styling | Tailwind CSS 4, shadcn/ui via `@nixus/shared`, Lucide icons |
| Charts | Recharts |
| i18n | i18next + react-i18next |
| Backend | Rust (edition 2021) |
| Database | SQLite via rusqlite (bundled), WAL mode |
| AI | AWS Bedrock and OpenAI (configurable in Settings) |
| Testing | Playwright (E2E), Vitest (unit) |
| Logging | tracing + tracing-appender (daily rolling log files) |
| Marketing site | TanStack Start v1, Nitro (static prerender) |

---

## Architecture

```
┌─────────────────────────────────────────────────┐
│                  Desktop Window                  │
│              (Tauri 2 Webview)                   │
├─────────────────────────────────────────────────┤
│  React 19 Frontend (@nixus/desktop)             │
│  ┌──────────┐ ┌────────────┐ ┌───────────────┐ │
│  │ TanStack │ │  TanStack  │ │ @nixus/shared │ │
│  │  Router  │ │React Query │ │  UI + tokens  │ │
│  └──────────┘ └────────────┘ └───────────────┘ │
├──────────────── Tauri IPC ──────────────────────┤
│  Rust Backend (apps/desktop/src-tauri/)         │
│  ┌──────────┐ ┌────────────┐ ┌───────────────┐ │
│  │ Commands │ │  Database   │ │  AI Module    │ │
│  │ (IPC     │ │  (rusqlite  │ │  (Bedrock /   │ │
│  │  handlers│ │   + SQLite) │ │   OpenAI)     │ │
│  └──────────┘ └────────────┘ └───────────────┘ │
└─────────────────────────────────────────────────┘
```

### Frontend (`apps/desktop/`)

- **Routing**: TanStack Router with file-based routes in `src/routes/`. Routes auto-generate `src/routeTree.gen.ts` via the Vite plugin.
- **Data fetching**: TanStack React Query hooks in `src/hooks/` wrap Tauri `invoke()` calls. Each domain (budget, expenses, accounts, etc.) has its own hook file.
- **UI components**: Shared shadcn/ui primitives live in `packages/shared/src/ui/`. Domain components live in `apps/desktop/src/components/<domain>/`.
- **Styling**: Tailwind CSS 4 with design tokens from `@nixus/shared/styles/tokens.css`. Dark mode via `next-themes`.

### Backend (`apps/desktop/src-tauri/`)

- **Commands** (`src/commands/`): Tauri IPC command handlers, one file per domain.
- **Database** (`src/db/`): Query functions organized by domain.
- **AI** (`src/ai/`): Bedrock and OpenAI integration for chat and credit card statement parsing.
- **Credentials** (`src/credentials.rs`): OS keyring storage for AI provider credentials.
- **Models** (`src/models/`): Shared serde-serializable data structures.
- **Error handling** (`src/error.rs`): Centralized `AppError` type.

### Shared package (`packages/shared/`)

- UI primitives (`Button`, `Card`, `Dialog`, etc.) consumed by both desktop and web.
- Design tokens (`src/styles/tokens.css`) registered against Tailwind v4's `@theme`.
- Exported via `@nixus/shared` and `@nixus/shared/ui`.

### Data flow

```
User action → React component → useQuery/useMutation hook
  → invoke("command_name", { args }) → Tauri IPC
  → Rust command handler → db query function → SQLite
  → Result<T, AppError> → JSON → React Query cache → UI update
```

---

## Testing

### Desktop E2E (Playwright)

Tests run against the Vite dev server with mocked Tauri IPC — no Rust backend needed.

```bash
# From repo root
pnpm --filter @nixus/desktop exec playwright test

# Headed browser
pnpm --filter @nixus/desktop exec playwright test --headed

# Single file
pnpm --filter @nixus/desktop exec playwright test tests/budget.spec.ts
```

Test files live in `apps/desktop/tests/` and cover: accessibility, accounts, assets, budget, chat, dashboard, design system, expenses, import, navigation, net worth, onboarding, and AI navigation.

### Type checking

```bash
# Desktop frontend
pnpm --filter @nixus/desktop exec tsc --noEmit

# Rust backend
cd apps/desktop/src-tauri && cargo check

# Shared package
pnpm --filter @nixus/shared typecheck

# Web marketing site
pnpm --filter @nixus/web typecheck
```

### Unit tests

```bash
pnpm --filter @nixus/desktop test      # Vitest
pnpm --filter @nixus/web test          # Vitest
pnpm --filter @nixus/web test:e2e      # Playwright
```

### Rust backend

```bash
cd apps/desktop/src-tauri
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
```

The **Desktop CI** workflow (`.github/workflows/desktop-ci.yml`) runs these commands on
`macos-latest` and `windows-latest` (`cargo build` on macOS only: it is the one
platform-independent check of the build without dev-dependency features), and the frontend
typecheck, unit tests and build once on Linux. What runs depends on what changed, as decided by
`scripts/desktop-ci-changes.sh` (run it with two commits to see what CI would do): a
frontend-only change skips Rust, a Rust-only change skips the frontend checks, a pure version
bump runs nothing, and the release latency gate, the cross-arch macOS build and the convergence
simulator on Windows run only when the sync engine, the database layer or the dependencies
changed. Windows has no other pre-merge coverage, so a red Windows leg is a real failure, not
flakiness.

### Multi-device sync tests

**The whole verification gate is one command.** `scripts/sync-verify.sh` runs every gate
multi-device sync is accepted against, in order, and prints a PASS/FAIL table with the wall time of
each step. It makes no AWS call and needs no secret, honours `CARGO_TARGET_DIR`, and exits non-zero
if any step failed.

```bash
./scripts/sync-verify.sh              # the gate
./scripts/sync-verify.sh --dry-run    # list the 18 steps and their commands, run nothing
SIM_SEEDS=200 ./scripts/sync-verify.sh        # a shorter simulator run while developing
SKIP_SIMULATOR=1 ./scripts/sync-verify.sh     # skip one step; the footer says it was skipped
```

The steps: zero Rust warnings, Clippy with `-D warnings`, the full `cargo test`, the capture
regression tests (`INSERT OR REPLACE`, `DELETE` without a `WHERE`, foreign-key cascades,
`WITHOUT ROWID`), the write-site budget ratchet, classification/registry coverage, the Milestone-1
and Milestone-2 end-to-end proofs, the release latency gate, the convergence simulator at
`SIM_SEEDS` seeds in release, the three offline infrastructure checks, the desktop typecheck and
unit tests, the web typecheck and unit tests, and the Playwright sync and recently-deleted specs.
A step whose tool is missing locally (`cfn-lint`, `boto3`) reports SKIP rather than FAIL — the
`sync-infra` workflow runs those on every push. **A skipped step is not a pass**, which is why the
footer counts them and the final line says so.

If the simulator fails it prints the failing seed and the `NIXUS_SIM_SEED=<n>` command that replays
exactly that scenario. A rare-seed failure is a real failure: never re-run at a different seed
count and call it green, and never relax a gate to ship.

The individual suites are also part of `cargo test` and need no AWS account: they run against an
in-process object-store fake and synthetic datasets in temp dirs.

```bash
cd apps/desktop/src-tauri
cargo test sync::                     # port, credentials, gate, snapshot, bootstrap, manager
cargo test sync_e2e -- --nocapture    # the Milestone-1 new-computer proof, with its numbers
cargo test sync_m2_e2e -- --nocapture # the Milestone-2 two-computer proof, with its numbers
cargo test sync:: -- --ignored        # the S3-endpoint conformance module (see below)
cd ../.. && pnpm --filter @nixus/desktop exec playwright test tests/sync.spec.ts
```

Both proof suites print one `PASS sync_e2e:` / `PASS sync_m2_e2e:` line per test, so the CI log on
macOS and on Windows *is* the report. In both of them the cloud is an in-process fake: the real S3
behaviour of the adapter is proven separately by `infra/sync/owner-object-test.py` against the
deployed bucket and by the adapter's own error-mapping tests.

`sync/tests_s3_endpoint.rs` is `#[ignore]`d because it needs a real S3-compatible endpoint. It
is parameterised entirely by `NIXUS_SYNC_TEST_{ENDPOINT,BUCKET,REGION,ACCESS_KEY_ID,SECRET_ACCESS_KEY,IDENTITY,RUN_ID}`;
without those it skips with a reason. The cloud infrastructure itself is never deployed from a
dev machine — `.github/workflows/sync-infra.yml` owns the `nixus-sync` stack, and
`infra/sync/verify-template.py` plus `cfn-lint` are the only sync-infra checks you can run
locally.

#### Convergence simulator

`sync/sim/` is the N-replica randomized convergence simulator. It builds 2–5 replicas, each
with its own install id, its own hybrid logical clock and its own real SQLite file on the real
migrated schema, drives randomized edits plus offline periods, reordering, duplicated delivery
and delayed segments over an in-memory transport, then asserts identical tables, balances equal
to the sum of their changes, no lost edits, idempotent re-apply, delete-wins and
double-delete-equals-single-delete.

```bash
cd apps/desktop/src-tauri
cargo test sync::sim                                 # 64 seeds, included in cargo test
NIXUS_SIM_SEEDS=1000 cargo test --release sync::sim   # the release gate (~70 s)
NIXUS_SIM_SEED=12345 cargo test sync::sim             # replay exactly one seed
```

A seed is a complete replay instruction: the replica count and the step count are derived from
it. A failing scenario writes its seed and resolved op trace as JSON under
`<temp>/nixus-sim-traces/` (override with `NIXUS_SIM_TRACE_DIR`) and prints both the path and
the one-seed command that reproduces it.

The merge rules live behind one trait, `sync::sim::engine::ReplicaEngine`, with a reference
implementation that is green today. Later sync work swaps in the real capture → segment → apply
pipeline **without changing the assertions**; the procedure is in the module docs of
`sync/sim/mod.rs`.

#### Capture gates

`sync/capture.rs` records every local write into `sync_log` from a SQLite pre-update hook, flushed
inside the same transaction by `ActiveDataset::write`. Three gates guard it, all inside
`cargo test`:

```bash
cd apps/desktop/src-tauri
cargo test tests_capture::                              # the regression tests (REPLACE, cascades,
                                                        # unqualified DELETE, WITHOUT ROWID, rollback)
cargo test tests_capture_latency -- --nocapture         # the latency gate; prints its measurements
cargo test --release tests_capture_latency -- --nocapture
cargo test write_site                                   # the uncaptured-write-site ratchet
NIXUS_WRITE_SITE_BUDGET=update cargo test write_site    # regenerate the budget after migrating one
```

The latency gate prints its measurements and asserts a ratio (capture on vs off, same work, same
process) plus an absolute ceiling, per build profile. Run it ALONE to see real numbers: inside the
full suite, contention inflates them about 1.6x.

`sync-write-site-budget.json` is the checked-in count of SQL writes that do not yet run through
`ActiveDataset::write`. It may only shrink: migrate the write site onto `ActiveDataset::write`,
mark the `db::*` function `CAPTURE-SANCTIONED (AD-3)`, then regenerate.

---

## Building and packaging

### Desktop (macOS / Windows)

```bash
pnpm desktop:tauri build
```

Outputs to `apps/desktop/src-tauri/target/release/bundle/`:

- **macOS**: `.app` bundle and `.dmg` installer
- **Windows**: `.msi` and `.exe` (NSIS) installers

The build runs `pnpm run build` (TypeScript check + Vite build) before compiling the Rust binary, as configured in `apps/desktop/src-tauri/tauri.conf.json`.

### Marketing site

```bash
pnpm --filter @nixus/web build
```

Produces a statically prerendered site under `apps/web/.output/public/`.

---

## Database (Finance module)

The Finance module stores data locally in SQLite.

**Engine**: SQLite via `rusqlite` (features `bundled`, `preupdate_hook`, `hooks`, `backup`).
`bundled` compiles SQLite from source, so there is no system SQLite dependency; `preupdate_hook`
pulls in `buildtime_bindgen`, so bindgen and libclang *are* a build dependency — see
[Prerequisites](#prerequisites).

**Location**: Tauri's app data directory, named from the bundle identifier `org.nixusapp.nixus`:

- macOS: `~/Library/Application Support/org.nixusapp.nixus/nixus.db`
- Windows: `%APPDATA%/org.nixusapp.nixus/nixus.db`

Only the Default profile's database sits at the root; every other profile owns
`datasets/<id>/nixus.db`. On first launch after upgrading from a pre-Nixus build,
`app_migration` moves the whole app-data root off the old bundle identifier and renames
each database — see [Legacy data migration](#legacy-data-migration).

**Configuration**: WAL journal mode and foreign keys enabled on every connection.

**Migrations**: Embedded in the binary via `include_str!()`. Run automatically on startup. Tracked in a `schema_version` table.

**Backup/Restore**: Manual backup export and import via the `commands::backup` module.

---

## AI features (Finance module)

The Finance module supports configurable AI providers for:

1. **Chat** — Natural language queries about your financial data, with write actions (with confirmation)
2. **Credit card statement import** — Parses uploaded CC statements, extracts transactions, and auto-categorizes them

### Setup

Configure credentials in the app's **Settings** page — they are stored in the OS keyring. Alternatively, set environment variables before launch:

```bash
# AWS Bedrock
export AWS_ACCESS_KEY_ID=...
export AWS_SECRET_ACCESS_KEY=...
export AWS_REGION=us-east-1

# OpenAI
export OPENAI_API_KEY=...
```

The AI client initializes asynchronously on app startup. If credentials are unavailable, the app still works — AI features return errors but all other functionality is unaffected.

---

## Account sign-in (Cognito)

Nixus supports an optional account (email/password) backed by an **AWS Cognito user pool**. Sign-in is entirely optional: **no feature is gated by it**, and the app is fully functional offline with no account. Google sign-in is **deferred** — it is not available yet.

The user pool, its hosted domain (`auth.nixusapp.com`), and the public app client are **provisioned out-of-band in the AWS Console — there is no infrastructure-as-code in this repo**, the same way AWS Bedrock is treated. The non-secret configuration (region, domain, app client id) is committed as build-time constants in `apps/desktop/src-tauri/src/commands/auth.rs`; a public OAuth client id and a hosted domain are public by design, since both travel in the browser's address bar on every authorization request.

**Contributors need no AWS credentials** to build or run the desktop app. Sign-in opens the Cognito hosted page in your system browser; tokens are stored in the OS keyring, never in the webview.

See `_bmad-output/planning-artifacts/architecture-login.md` for the full design — it is the **sole** authority on login. The Cognito + DynamoDB + Stripe design in `_bmad-output/planning-artifacts/architecture.md` (April 2026) is **superseded and must not be used as a reference**.

---

## Project structure

```
nixus/
├── apps/
│   ├── desktop/                  # @nixus/desktop — Tauri desktop app
│   │   ├── src/                  # React frontend
│   │   ├── src-tauri/            # Rust backend
│   │   └── tests/                # Playwright E2E tests
│   └── web/                      # @nixus/web — marketing site
├── packages/
│   └── shared/                   # @nixus/shared — shared UI + tokens
├── docs/                         # Guidelines, project context, roadmap
├── pnpm-workspace.yaml
├── package.json
└── pnpm-lock.yaml
```

---

## Legacy data migration

Builds before the Nixus rename shipped under the bundle identifier
`com.nbazinet.nkbaz-finance` and stored `nkbaz-finance.db` / `nkbaz-finance.log`, with AI
provider credentials under the `nkbaz-finance` keyring service. `src/app_migration/`
converts an existing install on first launch, from `lib.rs`'s `.setup()`:

1. **App-data root** — an atomic same-volume rename of the old identifier's directory onto
   the new one. It runs *before* the new root is created, because a directory already at the
   new name makes the rename impossible. There is deliberately no recursive-copy fallback: a
   copy is not atomic, so a partial failure would leave two roots and no way to tell which
   holds the user's data.
2. **Databases** — each dataset directory's `nkbaz-finance.db` is renamed to `nixus.db`
   after `PRAGMA wal_checkpoint(TRUNCATE)` and a clean close. The checkpoint is what makes
   the rename lossless: committed transactions can live only in the `-wal` sidecar, which is
   named after the file it belongs to. The walk covers the root (Default) plus each
   `datasets/<id>/` whose name passes `datasets::is_valid_dataset_id` — a directory the app
   could never resolve is left untouched rather than migrated.
3. **Credentials** — `credentials::migrate_legacy_ai_credentials` moves each AI secret to
   the `nixus` keyring service. Per-entry and convergent in both directions: an absent
   destination is filled and the legacy entry deleted only after the copy reads back
   identically, and an already-populated destination wins outright — never overwritten, with
   the redundant legacy copy discarded so the pair converges and the next launch has nothing
   to do. A keyring fault never blocks launch; whatever it prevented is retried next time.

Every step is idempotent, so an interrupted run finishes on the next launch and a converged
install is a true no-op. Collisions are never resolved automatically, and are reported
distinctly from a no-op so they cannot be mistaken for "nothing to migrate":

- **Root collision** (both app-data roots exist) — neither is merged, copied, deleted or
  overwritten. The existing root stays live and a warning names the stranded legacy one on
  every launch until a human resolves it.
- **Database collision** (both filenames in one dataset directory) — the Nixus database
  stays live, the legacy file is preserved untouched, and a warning names the directory.

Two Rust tests guard the rename itself:
`no_source_file_outside_the_allowlist_mentions_the_legacy_identity` fails if a legacy literal
reappears in any file that is not an allowlisted compatibility constant, and
`every_constant_carrying_a_legacy_literal_is_declared_as_legacy` fails if one is
reintroduced as a live constant inside an allowlisted file.

---

## Logging

Log files are written to the app data directory using daily rolling files (`nixus.log`). Log level defaults to `info`. Configured via `tracing-subscriber` with `env-filter`.

---

## Code standards

Before opening a PR or committing:

1. Read [`docs/project-context.md`](docs/project-context.md) — critical rules for AI agents and human contributors (IPC conventions, money-as-cents, query keys, etc.).
2. Resolve all TypeScript and Rust **compilation warnings** — see [`docs/guidelines/warnings.md`](docs/guidelines/warnings.md).
3. Run relevant tests for the area you changed.

### Version bumps

When releasing, update these three files together:

- `apps/desktop/package.json`
- `apps/desktop/src-tauri/tauri.conf.json`
- `apps/desktop/src-tauri/Cargo.toml`

CI reads the version from `tauri.conf.json`.

---

## Feedback and beta testing

Product feedback is welcome even if you're not contributing code. See the [README](README.md#help-shape-nixus) for beta testing details, or email [nixuspp@gmail.com](mailto:nixusapp@gmail.com).

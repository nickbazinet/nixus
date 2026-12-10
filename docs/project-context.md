---
project_name: 'Nixus'
user_name: 'Contributor'
date: '2026-05-18'
sections_completed: ['technology_stack', 'language_rules', 'framework_rules', 'testing_rules', 'quality_rules', 'workflow_rules', 'anti_patterns']
status: 'complete'
rule_count: 47
optimized_for_llm: true
---

# Project Context for AI Agents

_Critical rules and patterns that AI agents must follow when implementing code in this project. Focus on unobvious details that agents might otherwise miss._

---

## Technology Stack & Versions

### Monorepo
- **Package manager:** pnpm with workspaces (`pnpm-workspace.yaml`)
- **Package scope:** `@nixus/` for all npm packages
- **Workspace packages:** `apps/desktop`, `apps/web`, `apps/api-bedrock`, `packages/shared`

### Desktop App (`@nixus/desktop` — `apps/desktop/`)
- React 19.1.0
- TypeScript ~5.8.3 (strict mode)
- Vite 7.x
- Tailwind CSS 4.2.1 (`@tailwindcss/vite` plugin)
- TanStack Router 1.167.0 (file-based, auto-generated routeTree)
- TanStack Query 5.90.21
- Tauri 2.x (`@tauri-apps/api ^2`)
- i18next 26.0.3 + react-i18next 17.0.2
- date-fns 4.1.0
- react-hook-form 7.71.2
- recharts 3.8.0
- Playwright 1.58.2 (E2E tests)
- `@nixus/shared` (via `workspace:*`)

### Rust Backend (`apps/desktop/src-tauri/`)
- Rust edition 2021
- tauri 2, tauri-build 2
- rusqlite 0.38 (bundled SQLite)
- serde 1 + serde_json 1
- chrono 0.4 (serde feature enabled)
- tracing 0.1 + tracing-subscriber 0.3
- aws-sdk-bedrockruntime 1.127.0
- async-openai 0.27
- tokio 1.50.0 (full features)
- keyring 4 + keyring-core 1 (OS credential store for AI keys and auth sessions) — actual entry API used in code is `keyring_core::Entry`, not `keyring::Entry`; `keyring` v4 is only used once, in `lib.rs`, to call `use_native_store(false)`

### Web App (`@nixus/web` — `apps/web/`)
- React 19.1.0
- TypeScript ~5.8.3 (strict mode)
- Vite 7.x
- **TanStack Start 1.167.0** (NOT plain Vite SPA — SSR/prerendering enabled)
- nitro vite plugin (nightly) — required alongside TanStack Start
- Tailwind CSS 4.2.1
- TanStack Router 1.167.0 (file-based)
- i18n: **no runtime library.** EN/FR copy is a typed per-locale dictionary in `src/content/`; `SiteCopy` in `content/types.ts` forces French to have every English key, and the URL is the only locale authority
- Vitest 3.2.4 + @testing-library/react 16.1.0 (unit tests)
- Playwright 1.58.2 (E2E tests)
- `@nixus/shared` (via `workspace:*`)

### Shared Package (`@nixus/shared` — `packages/shared/`)
- TypeScript ~5.8.3
- `@base-ui/react ^1.3.0` — underlying primitive for all shared UI components
- Exports: `@nixus/shared` (types + index), `@nixus/shared/ui` (components), `@nixus/shared/lib/cn`, `@nixus/shared/styles/tokens.css`
- The root `@nixus/shared` export is both the wire-type barrel **and** the whole UI surface (`export * from "./ui"`) — desktop/web import components from the package root, never `@nixus/shared/ui`

### Hosted AI Service (`@nixus/api-bedrock` — `apps/api-bedrock/`)
- AWS SAM application, fully implemented. Stack `nixus-bedrock-api`, region `us-east-1`, both pinned in `samconfig.toml` under `[default.global.parameters]`. Bedrock runs in the same region — there is **no** `BedrockRegion` parameter and no `BEDROCK_REGION` variable; the runtime client inherits the Lambda's region
- **Enabled for the first beta cohort.** `GLOBAL#CONFIG` is enabled with a 1000-request monthly cap. Per-user entitlement is read from the billing stack's `ENTITLEMENT` record (billing AD-2/AD-4) — `HostedAiTable`'s own per-user `CONFIG` item and its `premium` attribute are retired (Epic H, 2026-11-19): `quota.ts`'s reservation now condition-checks the billing table's `ENTITLEMENT.version` instead. `enabled=false` remains the immediate kill switch. See `docs/runbooks/hosted-ai-rollout.md` and `docs/runbooks/billing-operations.md` §8
- **Local deployment is prohibited.** `.github/workflows/api-bedrock-ci.yml` federating via GitHub OIDC is the only path that may mutate the stack; there is no long-lived AWS key for this service. Locally, only `sam:validate` / `sam:build` (offline) may be run
- **The model is `us.anthropic.claude-sonnet-4-6`, a cross-region inference profile, in `us-east-1`** — the same identity on both paths: the hosted stack's `BedrockModelId` and the desktop BYO adapter's own `BEDROCK_MODEL_ID` in `ai/backend.rs`. IAM grants `bedrock:InvokeModelWithResponseStream` on the profile ARN plus its destination pattern `arn:aws:bedrock:*::foundation-model/anthropic.claude-sonnet-4-6*` (the one place a region wildcard on a resource is required, because profiles fan out per region). `bedrock:CountTokens` is **not** granted. Never invoke the unprefixed `anthropic.claude-sonnet-4-6` — it is the foundation-model identity and has no direct in-region on-demand endpoint; it is legal only as the destination in that ARN pattern
- **Amendment 2026-11-02 — rolled back to `us.anthropic.claude-sonnet-4-6` (Sonnet 5.5 has zero account quota).** Sonnet 5.5 was adopted on 2026-10-28 and reverted: this AWS account holds 0 TPM / 0 RPM for it and Bedrock refuses every call with `AccessDeniedException`, while a 4.6 `converse` returned OK live. **Re-adopting Sonnet 5.5 requires an approved Bedrock throughput quota increase first — it is not a code change.** Every deploy-hardening invariant the 5.5 attempt introduced is kept and now names 4.6: the explicit `BedrockFoundationModelArnPattern` with single-entry `AllowedValues`, the pre-deploy `scripts/validate-inference-profile.sh`, the post-deploy `scripts/assert-deployed-model-grant.sh`, the bootstrap's single-ARN read-only `bedrock:GetInferenceProfile` grant (deployed **before** the application stack), and `cfn-lint` over the bootstrap template
- **All three model-bearing stack parameters move together.** `BedrockModelId` and `BedrockFoundationModelArnPattern` are each pinned to a single `AllowedValues` entry and the account-specific `BedrockInferenceProfileArn` is region-pinned to `us-east-1`. CloudFormation preserves omitted parameters on UPDATE, so the workflow passes all three explicitly, resolves the exact supplied profile ARN through `bedrock:GetInferenceProfile` before deploying, and reads the deployed parameters back — changing only the model id would leave the IAM grant on the superseded model
- Input is bounded in **bytes** before any reservation: per-operation serialized-JSON ceilings plus the 4 MiB decoded-media cap in `src/lib/validation.ts`. There is no input-token ceiling, because nothing counts input tokens
- **Quota is per REQUEST, and there is no `CountTokens` call anywhere.** One `charged_count` unit per actual `ConverseStream` invocation, so a chat answer that uses tools consumes one unit per model call, up to four (the desktop caps model calls per answer at 4; the server only ever sees independent requests). Input/output and cache read/write token figures come from the stream's own metadata and are observability counters only — never a gate, never a bill, never locally estimated. Do not add a token preflight, a `countInputTokens` port method, an input-token ceiling, or a `bedrock:CountTokens` grant
- **Amendment 2026-12-09 — prompt caching widens AD-8's closed request schema, and only `system`.** The request still has exactly four required top-level fields (plus optional `tools` from Phase 3, below). `system` is a string (what every operation but chat sends, and what old desktops send) or 1–3 closed text blocks `{type, text, cache?}`; `cache` is `true` or absent. At most two blocks carry `cache`, and only `chat` may carry any: anything else is `validation`, raised before a quota unit is reserved. **The server owns every lifetime**: the first cached block gets 1 hour, the second 5 minutes, and the server adds its own 5-minute checkpoint after the last message, chat only and only when a block asked for caching (a string `system`, which is what an older desktop sends, gets no checkpoint anywhere and reports zero cache counters). That is at most 3 of Bedrock's 4 checkpoints, leaving one for tools. A client can ask for a checkpoint, never choose how long it lives. The `end` frame gains `cache_read_input_tokens` and `cache_write_input_tokens`, also written to the `invoke_completed` log and added to the finalize counters; they are observability only (AD-5), never a gate or a bill, and `input_tokens` then counts only uncached input. `PromptCacheEnabled` / `PROMPT_CACHE_ENABLED` is a kill switch: off, the flags are still accepted and no checkpoint is placed. Statement import, project advice and trends insight are never cached (a single call would pay the write and never read it). **Release order: Lambda first.** An older Lambda answers a block `system` with `validation`, which never falls back, so the desktop sends the block form only for chat, only when a block has `cache`, and only after this Lambda is deployed. The Lambda keeps accepting the string form forever. The REST response stream gives the handler no client-disconnect signal, so a stopped chat is not cancelled upstream and stays charged (AD-7); revisit if AWS adds one
- **Amendment 2026-12-09 (Phase 3) — native tool use widens AD-8's closed request schema by one optional field and AD-7's frame set by two.** The request is the four required fields plus optional `tools`: chat only, 1–16 entries, closed fields `{name, description, input_schema}` (name `^[a-zA-Z0-9_-]{1,64}$` and unique, description non-empty and at most 4 KiB, `input_schema` an object with `type: "object"`). Content gains two closed blocks: `tool_use` (assistant messages only) and `tool_result` (user messages only, `status` `success|error`, non-blank `text`), both accepted only when `tools` is present. The server only relays: **tool ownership stays on the desktop** and there is exactly one Bedrock call per request; the loop runs on the desktop. The stream gains `tool_use_start` and `tool_use` (`input_json` is the raw JSON the model produced, `{}` if none) frames and the end frame's stop reason gains `tool_use`. **These frames are sent only when the request carries `tools`**: an older desktop treats an unknown frame type as a parse error, which after `meta` is a charged failure, and an older desktop never sends `tools`. A request without `tools` is byte-for-byte the call it always was. **Pairing and the attachment carrier are validated before reserve**, so a mistake is `validation` and not a refunded `hosted_unavailable` that would fall back to BYO and hide the bug: every `tool_result` answers a `tool_use` in the assistant message right before it, every `tool_use` followed by a user message is answered there exactly once, `tool_result` blocks come first in their message, a trailing assistant message holds no `tool_use`, and the one attachment sits on the newest user message that has a text block (a message holding only tool results is skipped). With `tools` and a `cache` block, the server adds the fourth checkpoint, a 1-hour one after the last tool: tools 1h → system 1h → system 5m → last message 5m, four of Bedrock's four. The tools JSON counts toward the chat 1 MiB ceiling. **AD-11 still holds: tool names, descriptions, inputs and results are content and are never logged or put in an error message**; `invoke_completed` gains `tool_count` and `tool_use_count` (numbers) only for a request that sent `tools`. **Release order: Lambda first.** An older Lambda answers `tools` with `validation`, which never falls back, so the desktop sends `tools` only for chat and only after this Lambda is deployed
- **Cache policy for prompts (hosted and BYO).** A chat agent's system prompt is two parts. The **stable** part (role, guidelines, tool and action documentation, data model) is the same for every user of an agent, because the cache is matched on exact prefix across the whole AWS account: it must contain no date, locale, name, figure, household text or data header. The **volatile** part (household `SCOPE` line first, then "Today's date is …", then the data) follows it. The stable part says only that a leading SCOPE line scopes every figure after it. Bedrock ignores a checkpoint under 1,024 tokens (the call still succeeds, uncached), so a small stable block is a missed saving and not an error. The BYO Bedrock path places the same checkpoints with its own SDK; OpenAI joins the blocks and relies on its own automatic prefix caching. Chat history sent to the model is capped (24 turns, dropped 8 at a time so the cached prefix survives several turns, and about 256 KiB of text, always starting on a user turn) and a dropped history is announced in the volatile part. Never log or put into an error any system block, message or model output (AD-11); token counts are fine
- **No function-level concurrency reservation.** By explicit user decision for the pre-revenue build, the Lambda uses the account's shared 50-concurrency pool. API Gateway throttling (10 RPS / burst 20), the atomic per-user/global request caps, input byte ceilings, and output `maxTokens` remain the cost controls. The deploy job asserts `get-function-concurrency` has no reservation key, distinguishing this from reserved concurrency `0` (which makes a function inert)
- The deploy job asserts the deployed model on the stack output **and** the Lambda environment, and the deployed profile ARN / destination pattern against the exact values it validated — a green deploy cannot leave a superseded model-bearing parameter behind
- One Lambda, one entry point: `src/functions/api.ts` is the sole `streamifyResponse` handler and routes both `/v1/ai/status` and `/v1/ai/invoke`. Never add a second Lambda per route or per operation
- `src/lib/{table,quota,validation,bedrock-client}.ts` + `src/handlers/{status,invoke}.ts`. `charged_count` is the sole net quota authority; reserve/refund/finalize are each one `TransactWriteItems` over BOTH the user and `GLOBAL` items, with three server-generated idempotency tokens computed once per request
- `messageStart` is the exact commit event. Before it, failures are pre-output and refundable; after it, they are in-band, charged, and never retried or fallen back from
- Never log or persist `system`, `messages`, any content block, Bedrock response text, or a file name — only `sub`, period, operation, timestamps, latency, status, and token counts (AD-11)
- Build uses `BuildMethod: makefile` (see `Makefile`), not SAM's esbuild builder: the latter runs `npm install`, which cannot resolve pnpm's `workspace:*`. The Makefile also asserts the bundled artifact exports a handler
- Node.js 26 (`nodejs26.x`) + ARM64 Lambda conventions live in `template.yaml` `Globals.Function`
- TypeScript ~5.8.3, self-contained strict tsconfig (`noUnusedLocals`/`noUnusedParameters`/`noUncheckedIndexedAccess`)
- ESLint flat config (`typescript-eslint`), Node globals; `no-restricted-globals` blocks the DOM globals most likely to be reached for by accident
- Vitest 3.2.4 (`environment: "node"`), tests co-located under `src/`. Infrastructure, pipeline, bootstrap, runbook, and model-identity contracts are themselves tested (`template-scaffold`, `deploy-pipeline`, `oidc-bootstrap`, `rollout-runbook`, `model-identity`). `api-bedrock-ci.yml` therefore triggers on `infra/bootstrap/**` as well, and lints that template with `cfn-lint` — it is plain CloudFormation, so `sam validate` never sees it
- Consumes the canonical cloud-AI wire contract from the root `@nixus/shared` export — never redefines it locally
- Requires the AWS SAM CLI on PATH for `sam:validate` / `sam:build`; `.aws-sam/` is generated output and gitignored
- Scripts: `pnpm --filter @nixus/api-bedrock {lint,typecheck,test,sam:validate,sam:build}`

### Desktop Hosted-AI Boundaries (`apps/desktop/src-tauri/src/ai/`)
- All four AI surfaces (chat, statement import, project advice, trends insight) route through the one `ai/backend.rs` port. Never call a concrete Bedrock/OpenAI client from a surface — a source guard fails the build if you do
- Hosted Bedrock takes precedence whenever a signed-in premium user has quota, even over an explicitly configured OpenAI provider. There is no provider toggle, and none may be added
- Fallback is one lookup in `backend::fallback_for`. `validation`, `payload_too_large`, and `unsupported_encoding` never fall back; `unauthorized` refreshes exactly once. Statement import is Bedrock-only — OpenAI is never a valid fallback there
- Each chat tool-loop invocation is routed independently, so one visible turn may use hosted then BYO. The loop runs up to 4 model calls per visible answer (one quota unit each on the hosted path)
- `ai/hosted_state.rs` is Rust-internal and `subject_sub`-scoped: no Tauri command, no frontend hook, no query key. Cleared on sign-out, session expiry, and any subject mismatch
- `ai/hosted_bedrock.rs` must never touch `credentials.rs` or `keyring_core`; it obtains a call-time token from `commands/auth.rs` only. It also never constructs an AWS SDK client — no AWS credential exists on a device
- `commands/auth.rs` requests scope `nixus-api/ai.invoke` and uses a 120-second expiry skew. A session lacking the scope is `reauthentication_required`; a refresh cannot add a scope
- `commands/settings.rs::test_ai_connection` stays BYO-only — never route it through the port
- Errors surface as `AppError::HostedAi { code, message, recoverable }`. The frontend narrows them via `src/lib/appError.ts`; never let a `hosted_ai` error fall through to a generic message

---

## Critical Implementation Rules

### 1. Monetary Values — Always Integers (Cents)
- All money stored as `i64` (Rust) / `number` (TypeScript) representing **cents**
- Field names MUST end in `_cents` (e.g., `amount_cents`, `target_cents`, `spent_cents`)
- NEVER use floating point for currency at any layer
- Display formatting happens in the UI layer only (`useFormatCurrency` hook in desktop)

### 2. Tauri IPC Commands
- Every command MUST have `#[tauri::command(rename_all = "snake_case")]`
- All commands return `Result<T, AppError>` — never return raw errors or panic
- DB state access: `state: State<DbState>` → lock with `.lock().map_err(|e| AppError::Database { message: e.to_string() })?`
- Frontend invokes with: `invoke<T>("command_name", { snake_case_param: value })`
- Parameter names in `invoke({})` must be `snake_case` to match Rust signature

### 3. Database Operations Belong in `db/` Only
- Commands in `commands/` orchestrate: **lock state → call db function → write audit log → return**
- DynamoDB/SQLite queries NEVER appear directly in command files
- One `db/` file per domain (e.g., `db/expense.rs`, `db/budget.rs`)
- Audit logging on every create/update/delete: capture old JSON → do operation → `audit_db::insert_audit_log()`

### 4. Rust Model Structs
- All models derive exactly: `#[derive(Debug, Clone, Serialize, Deserialize)]`
- All fields `snake_case`
- Dates always `String` (ISO 8601 format like `"2026-01-15"`)
- Input types named `Create<Domain>Input` and `Update<Domain>Input`
- Models live in `src-tauri/src/models/mod.rs`

### 5. Error Handling (`AppError`)
- Use `AppError` enum from `error.rs` — never create ad-hoc error types
- Serializes to JSON: `{ "type": "...", "message": "...", "field"?: "..." }`
- Error types: `validation`, `database`, `ai_service`, `file`, `not_configured`, `invalid_credentials`, `unavailable`
- AI service errors include `recoverable: bool` — frontend uses this to decide retry vs redirect
- Never block app launch on AI/service errors — all AI features degrade gracefully

### 6. TanStack Query Keys
- ALL query keys defined in `apps/desktop/src/lib/constants.ts` → `queryKeys` object
- Format: kebab-case string arrays, e.g., `["expenses", year, month]`
- Never hardcode query keys in hooks — always import from `queryKeys`
- Every mutation's `onSuccess` MUST invalidate all affected query keys

### 7. TypeScript Strictness
- Strict mode + `noUnusedLocals: true` + `noUnusedParameters: true` enforced
- Fix ALL TypeScript warnings — unused imports/variables will cause CI failure
- `@/*` path alias maps to `./src/*` in both desktop and web apps
- `moduleResolution: "bundler"`, `isolatedModules: true`

### 8. Shared UI Components
- Check `@nixus/shared/ui` FIRST before creating any new UI component
- Shared components use `@base-ui/react` as the primitive layer (NOT Radix UI directly)
- Import with: `import { Button } from "@nixus/shared/ui"`
- Desktop can add shadcn components locally, but prefer shared package for cross-app reuse
- Never duplicate a component that exists in `packages/shared/src/ui/`

### 9. Compilation Warnings Policy
- All Rust and TypeScript compilation warnings MUST be resolved before committing
- Dead code in Rust: remove it if truly unused; add `#[allow(dead_code)]` only if it will be used
- The CI pipeline will fail on TypeScript warnings due to strict compiler flags

### 10. Version Bumps
- THREE files must be updated together: `apps/desktop/package.json`, `apps/desktop/src-tauri/tauri.conf.json`, `apps/desktop/src-tauri/Cargo.toml`
- CI reads the version from `tauri.conf.json` — missing update there breaks the release

### 11. Application Identity Is `nixus` — Never Reintroduce the Legacy Names

The desktop app ships as bundle identifier `org.nixusapp.nixus`, crate `nixus` / lib `nixus_lib`, database `nixus.db`, log `nixus.log`, keyring service `nixus`, and backup `nixus-backup-<date>.db`. Pre-rename builds used `com.nbazinet.nkbaz-finance` / `nkbaz-finance*`.

- **Never hardcode a database filename.** `datasets::DB_FILE_NAME` is the only declaration; `db::init_db`, `commands::backup`, `commands::get_db_status` and every test read it from there. A second literal is how the file the app creates and the file a backup targets drift apart
- **The three `LEGACY_*` constants are the only permitted legacy literals** — `datasets::LEGACY_APP_IDENTIFIER`, `datasets::LEGACY_DB_FILE_NAME`, `credentials::LEGACY_KEYRING_SERVICE`. Two tests in `app_migration/tests_legacy_literals.rs` enforce this: one fails if a legacy literal appears in any non-allowlisted source file, the other if one is declared as a live (non-`LEGACY_`-prefixed) constant. Do not add allowlist entries to make a new literal pass
- **`app_migration::migrate_from_legacy_identity` must stay first in `.setup()`** — ahead of `create_dir_all`, the tracing subscriber, `bootstrap_registry`, and any connection. It relocates the app-data root by atomic rename, which is only possible while the new root does not exist. It therefore cannot log, and returns a `MigrationOutcome` the caller logs once tracing is up
- **Never add a recursive-copy fallback to the root move.** A copy is not atomic; a partial failure would leave two roots with no way to tell which holds the user's data. A rename that cannot happen is a hard error that leaves the legacy root intact and the migration retryable
- **Only migrate dataset directories whose name passes `datasets::is_valid_dataset_id`.** The id is a path component, so a name that predicate rejects belongs to a dataset the product cannot open by any route; renaming a file inside it would mean trusting a name that never passed path-component validation
- **Always checkpoint before renaming a database file.** Committed transactions can live only in the `-wal` sidecar, which is named after the file it belongs to, so renaming the main file alone strands them. `app_migration` checkpoints, closes explicitly (a drop's failure is unobservable), then refuses to rename if a `-wal` survives
- **A collision is never resolved automatically, and is never a no-op.** Both a legacy and a Nixus name holding data — root or database — leaves the Nixus one live, the legacy one untouched, and logs a warning. `MigrationOutcome` carries `root_collision` and `database_collisions` as distinct fields precisely so a stranded legacy root can never be reported as "nothing to migrate". Never merge, copy, delete or overwrite either side
- **Credential migration is convergent and destination-wins.** A populated destination is never overwritten, and the legacy copy it supersedes is discarded so the pair converges — without that delete, every launch would repeat the same migration and the repeated-launch no-op would be unreachable. An absent destination is filled and its legacy entry deleted only after the copy reads back identically. A keyring fault never blocks launch and never appears in a log line with its value
- **These external identifiers are NOT part of the rename and must be preserved:** the `github.com/nickbazinet/nixus` repo and updater URLs, the `repo:nickbazinet/nixus:*` AWS OIDC subject, `support@nixus.nicolasbazinet.net`, and the `RETIRED_ORIGINS` regression guards in `apps/web`

### 12. User-Supplied Images — Bounded BLOBs in SQLite
The pattern established by `project_images` (`db/projects.rs`, `projects/image.rs`, `commands/projects.rs`, `useProjectImage`). Reuse it for any future per-entity image; do not invent a second mechanism.

- **Store the bytes in SQLite, never as a sibling file.** The image lives in a BLOB column on a table keyed one-to-one on its owner with `ON DELETE CASCADE`. Every existing whole-dataset operation is a copy or a delete of the one `.db` file, so a BLOB is carried correctly for free: backup export (`commands/backup.rs` → `checkpoint_for_export` then `copy_db_to_path`), restore, dataset migration (`datasets.rs`, which copies *only* the main file — a `-wal`/`-shm` sidecar belongs to the source's open connection), and the delete-all-data wipe (the table must be added to `WIPE_TABLES` in `db/danger_zone.rs`, child-first, ahead of its parent). A sidecar file would silently miss all four
- **Bound acceptance in BOTH file bytes and pixel dimensions.** `projects/image.rs` enforces 4 MiB *and* 12 MP: the byte ceiling alone does not protect the renderer, because a highly compressible 20000x20000 PNG sits far under it while costing ~4 bytes of decoded RGBA per pixel in the webview, where an `<img> onError` handler cannot catch the result. Enforce the ceilings in Rust *and* as separately-named SQLite `CHECK` constraints
- **Prove the format from the header, never from the extension.** The extension must match the magic bytes, and the container header is parsed by hand — bounds-checked through `get`, widened before multiplying, failing closed when a dimension cannot be determined — because it runs on the main thread inside a synchronous command where a panic takes the window with it. `ai::attachment` trusts extensions; an image boundary must not
- **Move the bytes across IPC only through a dedicated, lazy, per-entity command.** `get_project_image` returns one owner's image and is called only when that row is expanded. Never put bytes in a list response: `get_projects` returning them would make an N-row list cost N images of IPC and N decoded bitmaps
- **Never let the bytes or their base64 reach an audit log or a log line.** Audit rows for set/remove carry metadata only (filename, mime, byte size). No absolute filesystem path may appear in a persisted row, a returned value, an error message, or a log line — on the success path, not only in refusals
- **The frontend gets no filesystem or asset-protocol access.** No `fs:` capability, no asset protocol, no new plugin: the picker returns a path to Rust and Rust reads the file. The benefit is that the webview never holds a filesystem read primitive — it is **not** a CSP improvement, since `tauri.conf.json` already ships `"csp": null` and this pattern did not change it
- **No image path may call `VACUUM`.** Deleting a BLOB returns its pages to SQLite's freelist, which the next image reuses, so repeated upload/remove cycles stay within one `PRAGMA page_size` of the first cycle's footprint without compaction. `VACUUM` rewrites the whole database and would freeze the window for an operation the user thinks is instant. Accepted consequence: the pre-existing delete-all-data wipe already calls `reclaim_space` (`wal_checkpoint(TRUNCATE); VACUUM;`), so it now compacts image data too and is correspondingly slower — that is the one place the cost is acceptable
- **Measure footprint as `.db` + `-wal` + `-shm`.** The connection runs in WAL mode, so a `.db`-only reading of a live app proves nothing; take sizes only after a genuine connection close or a `wal_checkpoint(TRUNCATE)`

### 13. Household — A Second Dataset Kind, Not A Second App

Household sharing (Epics 36–40) is two people sharing one ledger. It reuses the sync engine, the dataset registry and every money page rather than adding parallel ones. The rules below are what keep it that way.

- **A household is a `DatasetKind`, not a flag on a profile (HD-1).** `DatasetKind::Household { household_id }` sits next to `Local` and `CloudLinked`; its database is an ordinary dataset directory with the ordinary schema. There is exactly one active dataset, so "personal or household" is answered by which dataset is open — never by a mode bit read from somewhere else. `household-state.json` lives at the **global** root (not in a dataset) and is the offline answer to "is there a household, may this dataset open, is it read-only" (NFR-8)
- **Only `sync/scope.rs` may name a `SyncScope` variant (HD-2).** `sync/tests_scope_guard.rs` fails the build on any other file under `sync/**` that writes `SyncScope::` (qualified, braced or glob-imported). Resolve a scope difference **inside `scope.rs` into a value** — a prefix root, a credential source, a registry overlay, a roster entry, an owner claim — and let the engine consume the value. A new `if household` branch in the engine is the regression this guard exists to prevent
- **Publish, never replicate (HD-8).** A member's personal items are *not* copied into the household. What crosses is a **projection**: one flat `HouseholdProjectionV1` object at `members/<sub>/shared`, carrying per item only `name`, `item_type`, `institution` and the one money member. The transactions behind a shared account never leave the personal ledger, and the partner's personal ledger is never on this computer. A household's own records travel through the normal engine under `hh/<household-id>/`
- **No household-specific columns in data tables.** Household is dataset-scoped, so a household fact belongs to the dataset, not to a row: `db/` stays dataset-unaware and takes anything household-shaped as a parameter from the command layer. The one permitted exception is a member's own **preference** about their own row — `share_with_household` on `accounts` and `passive_assets`, `DEFAULT 0` (the privacy claim), classified once in the base `registry::COLUMNS` with no per-scope override
- **Per-member namespaces have a single writer.** `members/<sub>/*` (that member's projection) and `inbox/<sub>/*` (items moved toward them, awaiting their ack) are writable only by that member, enforced by the brokered session's `member_sub` tag — not by convention. The shared `log/`, `snap/`, `blob/`, `head/`, `roster`, `acks/` and `owner` are never deleted by any removal path
- **The read-only guard is checked before anything else (HD-9).** `ActiveDataset.read_only: ReadOnly::{No, Household}` is tested at the TOP of `write` — ahead of the connection, the transaction and the capture guard — so a lapsed member's refused write runs no closure, writes no row and buffers no sync message. It is a dataset **mode**, set as the dataset opens and flippable on the open dataset, which is what lets a member who lapses mid-session stop writing and one who pays again start
- **AI reads the active dataset and nothing else.** In household view the assistants answer from the household ledger and the members' shared items; in personal view, from personal data, as today. No AI path may reach the other member's personal ledger or the brokered household credential (there are guards: nothing under `ai/` may name the household credential type). Hosted-AI eligibility stays per-member via the caller's own `hosted_ai` capability, and statement import is unreachable in household view
- **Playwright: `household_status` is always mounted, so every spec must mock it.** The switcher calls it on load in every spec that stubs `window.__TAURI_INTERNALS__`; a spec whose mock falls through renders the shell in its error state. Add the "not a member" case next to `check_picker_gate` — see rule under Testing Rules below

---

### 14. Insights Is A Capability-Gated Destination

Insights (Spending trends, Year summary, Projection, Retirement) requires the billing capability `insights` (Classic and Advance).

- **The Insights gate reads `insights` only through `useInsightsAccess`** (backed by the pure `insightsAccessOf`). Never compare `tier`, never reuse `holdsPaidPlan`, and only the `upgrade` state may render a Checkout control.
- **Playwright specs that open `/insights/*` must call `grantInsights()`** (`apps/desktop/tests/support/insights.ts`); otherwise they land on the locked page.
- **Insights-only Rust commands start with the capability check**, before taking `DbState`. `get_yearly_summary` stays ungated because Today, Home and Net worth share it.
- **Putting another feature behind a plan** follows the same pattern: use the `subscription-feature-gate` skill (`.agents/skills/subscription-feature-gate/`).

### 15. The Car Module Is A Capability-Gated Feature

The Car module (the `/car` destination: garage, vehicles, maintenance tasks, service history, and every surface built on them) requires the billing capability `car_module` (Classic and Advance). It was free before; at release it is a hard cut: nothing is deleted, saved vehicles and service logs return on upgrade, and no "this moved" notice is shown.

- **The Car gate reads `car_module` only through `useCarModuleAccess`** (a thin wrapper over `useCapabilityAccess`). Never compare `tier`, and only the `upgrade` state may render a Checkout control. "Couldn't verify" (`unverified`) never sells.
- **Every surface that reads car data is gated, not only `/car`.** The `/car` layout route renders the locked page instead of its children, and the Home attention list, the Home car recommendation, the Home "at a glance" car tile and the car AI agent stay quiet until the capability is `granted`. Their `useMaintenance` calls are disabled (`enabled: false`) while locked, so no gated `invoke` fires.
- **Playwright specs that open `/car/*` or read car data on Home must call `grantCarModule()`** (`apps/desktop/tests/support/carModule.ts`); otherwise they land on the locked page.
- **Car-only Rust commands start with the capability check**, before taking `DbState` (`commands/car_module_gate.rs`). The shared reads that free surfaces use stay ungated and are pinned by a test.
- **Putting another feature behind a plan** follows the same pattern: use the `subscription-feature-gate` skill (`.agents/skills/subscription-feature-gate/`).

### 16. Chat Turns Stream Over One Channel Each

A chat turn is one `tauri::ipc::Channel<ChatStreamEvent>` passed to `send_chat_message`, `retry_chat_turn` or `regenerate_chat_turn`. There are no app-wide chat events.

- **Rust emits its own snake_case `ChatStreamEvent`** (`ai/chat_stream.rs`); only the pure `toUiChunks` (`src/lib/chatStream.ts`) turns it into AI SDK chunks. A turn ends in exactly one `finished` or `failed`; `failed` carries the same `AppError` the command returns, never model text.
- **The AI loop stays in Rust.** `useChat` runs on `TauriChatTransport`, which sends only the new message text; history is rebuilt from SQLite. The Home composer keeps its own message model and calls `streamChatTurn()` directly.
- **Stop is `cancel_chat_turn(turn_id)`** (`ChatRuns`); a cancel that arrives before its turn registers is remembered. A stopped turn saves the text the user saw.
- **Regenerate deletes the rows after the last user `chat` row** through `chat_db::delete_messages_after` (captured, so sync tombstones them) and is refused once a card has been acted on. Retry never deletes.
- **Native tools.** The model calls tools through Bedrock's own tool use, not text fences. `ai/tools.rs` holds one registry of query tools and action (proposal) tools; a request carries only the specs in the agent's `tools` and `actions` allowlists, which stay the enforcement and are checked again where a call is dispatched. Every parser reads its input through `Params`, and a parity test per tool proves each schema property is read and nothing undeclared is. `commands/chat.rs` keeps `ACTION_TYPES` in sync with `src/lib/chatActions.ts`.
- **The step loop** (`run_steps`, `MAX_MODEL_CALLS_PER_TURN = 4`): each pass rebuilds the history, builds the request and routes one `backend::invoke_reply` call on its own (AD-9). The last call is told no more lookups are available; a model that still asks for one has its text kept and the turn ends with `Finished { reason: lookup_limit }`. Quota stays one unit per call (AD-5). `backend::invoke -> String` is for the other four surfaces and refuses a reply that contains a tool use.
- **A change tool only proposes.** A valid proposal (checked read-only, with the same readers and checks the write uses) emits `ActionProposed` with an `ActionPreview` built in Rust from validated values and database names, and ends the turn. An invalid one goes back to the model as an error result and the loop continues. Any other tool use in a reply that proposes is answered "Not run". Confirming is `execute_chat_action({ conversation_id, tool_use_id })`: Rust runs the params it stored, the audit row, the `tool_result` row and the chat line are one write, and a second confirm of the same id is refused. The legacy `action_type` + `params` path remains for one release, for conversations that predate this, and is refused for a type the conversation holds a stored proposal of.
- **Rows.** No schema change: `tool_call` and `tool_result` rows hold versioned JSON (`{"v":1,…}`) in `content`; anything else is a legacy text fence and is read as plain text. The model's history rule is unchanged (all `chat` rows, plus tool rows after the last `chat` row). A tool use with no answer in the next turn is turned into a line of text when the history is built, every time, and no row is ever written to fix it. Tool rows write no `sync_log` rows in household view, like the rest of the chat.
- **Stream and UI.** `ChatStreamEvent` has `ActionProposed` and `ToolFinished { is_error }`; `FenceGate` and `ActionPending` are gone. A proposal is a `dynamic-tool` part in `approval-requested`, answered with a local state change and one command; `sendAutomaticallyWhen` is never set, so answering a card never calls the model. `get_chat_transcript` rebuilds a conversation's messages and parts from the rows; `get_chat_messages` remains for legacy readers.
- `commands/chat.rs` routes the model only from inside the step loop (a source guard in `ai/backend.rs` pins one `.call_model(` and one `backend::invoke_reply(`, each rebuilt per step).
- **Playwright:** the mock's `args.on_event` is a `Channel` object whose `toJSON()` is `"__CHANNEL__:<id>"`; deliver `{ index, message }` per event, then `{ index, end: true }`, and resolve the command only after the last event.

### 17. Assistant Memory Is Local Data Sent As Part Of The Prompt

The chat assistants keep short notes between conversations (`ai_memories`, migration 047). It is available to everyone, on hosted and BYO alike, because nothing is stored on AWS: the notes ride the prompt.

- **Two scopes, one table.** `shared` notes go to every chat agent and `agent` notes only to the agent that owns them. Rust builds the pair through `db::ai_memory::MemoryScope` (`Shared` / `Agent(chat agent id)`), and the table's own `CHECK` says the same. **The agent is always read from the conversation row**, never from the model or the webview, so another agent's note id is "unknown id" and `scope: "assistant"` means the conversation's agent. `home-composer` is a surface and owns no notes.
- **Shared notes refuse amounts in code** (`ai_memory::is_fit_to_share`): a currency sign or code, "dollar(s)" / "cent(s)", or a run of four digits (a thousands separator does not hide one). The refusal is an error result telling the model to save it for the assistant. A year trips it too, which is accepted.
- **Limits:** 20 shared notes, 50 per agent, 500 characters, one line (whitespace is collapsed so a note cannot write its own heading into the prompt).
- **Prompt.** The notes go in the **volatile** block only, between the date and the data (`PromptParts::with_memories`); the memory rules are in the stable block and are the same text for every user. There is no read-memory tool. The `memory` and `search_conversations` tools are in every chat agent's allowlist and are filtered out of the request (and refused at dispatch) while `ai_memory_enabled` is false. Off deletes nothing.
- **Saving costs no extra call.** A reply that has a full text answer and whose only tool uses are `memory` calls that all succeeded ends the turn: the answer is stored as its own `chat` row and no second model call is made. A refused note, or one beside a lookup, continues the loop as usual.
- **Undo is by id** (`undo_ai_memory_change(conversation_id, tool_use_id)`): Rust reverts from the `MemoryChange` stored in the `tool_result` row (note id, action, previous content) and appends a second result row with `undone: true`, which is how a second undo is refused. A car conversation's undo starts with `require_car_module()`. "Forget everything" is never gated.
- **Household.** `ai_memories` is `LocalOnly` in a household (`scope::HOUSEHOLD_TABLE_OVERRIDES`), and the setting is the open dataset's own `config`. `audit_log` is shared there, so `ai_memory::record_audit` writes no audit row for a household note: a household memory write leaves nothing in `sync_log`.
- **AD-11.** A note, a tool input, a tool result and a search snippet are content: never logged, never in an `AppError`, and `ChatStreamEvent::MemoryChanged` carries only `call_id`, action and scope. `search_conversations` reads `chat` rows of the current agent's own other conversations with `LIKE` and nothing else.

## Code Organization Patterns

### Desktop App Structure
```
apps/desktop/src/
├── components/
│   └── {feature}/      # Components grouped by feature (e.g., expenses/, budget/)
│       └── shared/     # Cross-feature shared components
├── hooks/
│   └── use{Feature}.ts # One file per feature, exports multiple related hooks
├── lib/
│   ├── constants.ts    # queryKeys + other constants
│   ├── types.ts        # TypeScript types for IPC data shapes
│   └── utils.ts        # General utilities
├── routes/
│   └── {feature}.tsx   # File-based routing — never edit routeTree.gen.ts manually
└── locales/            # i18n translation files
```

### Rust Backend Structure
```
apps/desktop/src-tauri/src/
├── app_migration/      # Pre-Nixus app-data/database relocation (runs first in .setup())
├── commands/
│   └── {feature}.rs    # Tauri command handlers (thin orchestration only)
├── db/
│   └── {feature}.rs    # All SQL queries live here
├── models/
│   └── mod.rs          # All domain structs (single file)
├── ai/                 # AI service integration
├── error.rs            # AppError enum
└── lib.rs              # Command registration
```

### Web App Structure
```
apps/web/src/
├── components/
│   ├── pages/{Feature}Page.tsx  # One per page, parameterised by `locale`
│   └── {Feature}.tsx      # Co-located with {Feature}.test.tsx
├── content/
│   ├── types.ts           # SiteCopy — every translatable string, as a type
│   ├── en.ts / fr.ts      # One plain object per language
│   └── legal.en.ts / legal.fr.ts
├── features/
│   └── {feature}/         # Feature-scoped state/logic (e.g., download/)
├── routes/
│   ├── __root.tsx          # Root layout with shellComponent pattern
│   ├── index.tsx           # English landing page
│   └── fr/                 # One French twin per English route, same slug
│       └── index.tsx       # French landing page
└── lib/
    ├── locale.ts           # Locale type, lang tags, localeFromPath
    └── routes.ts           # Page → (router target, canonical URL) per locale
```

### Naming Conventions
| Context | Convention | Example |
|---------|-----------|---------|
| React components | PascalCase | `ExpenseForm.tsx` |
| Hooks | camelCase with `use` prefix | `useExpenses.ts` |
| Route files | kebab-case | `spending-trends.tsx` |
| TypeScript types | PascalCase | `CreateExpenseInput` |
| Rust structs | PascalCase | `BudgetCategory` |
| Rust functions | snake_case | `get_expenses_by_month` |
| Rust modules | snake_case | `expense_db`, `audit_db` |
| JSON / IPC fields | snake_case | `amount_cents`, `budget_category_id` |
| Query keys | kebab-case strings | `"budget-status"`, `"net-worth-history"` |
| pnpm workspace packages | `@nixus/` scope | `@nixus/desktop` |

---

## Framework-Specific Patterns

### TanStack Router (Both Apps)
- File-based routing auto-generates `routeTree.gen.ts` — **never edit this file manually**
- Run `pnpm --filter @nixus/desktop dev` (or build) to regenerate routeTree
- Web app: `createRootRoute({ shellComponent: RootDocument })` pattern — `shellComponent` renders the full HTML shell

### TanStack Start (Web Only)
- Uses SSR with `prerender: { enabled: true, crawlLinks: true }` — pages are prerendered at build time
- `nitro` vite plugin MUST be included alongside `tanstackStart` plugin
- `head()` in route definitions sets `<meta>`, `<link>`, and `<script>` tags — not a standalone `index.html`
- Inline sync scripts (no `defer`/`async`) are used to prevent theme flash on first paint

### Hooks Pattern (Desktop)
```typescript
// One file exports all hooks for a feature
export function useCreateExpense() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: CreateExpenseInput) =>
      invoke<Expense>("create_expense", { ...flattenedSnakeCaseArgs }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.expenses });
      // Invalidate ALL related keys
    },
  });
}
```

### i18n (Two Different Mechanisms)
- **Desktop and account apps:** every user-visible string goes through i18next — no hardcoded English in JSX. Hook: `const { t } = useTranslation()`
- **Web app:** no i18n library. Every string lives in `src/content/{en,fr}.ts`, checked against the `SiteCopy` type, and a page reads it with `copyFor(locale)`. A string added to `en.ts` and forgotten in `fr.ts` is a `tsc` error
- Web supports EN at the root and FR under `/fr/*`, with the **same slug** on both sides (`/pricing` ⇄ `/fr/pricing`) — `apps/account/src/lib/marketing.ts` already links to those URLs
- The web app's locale comes from the pathname and nothing else (`lib/locale.ts`): prerender renders every route concurrently through one module, so any mutable shared locale state leaks one page's language into another. There is no `Accept-Language` redirect — every URL must answer with the language its `hreflang` cluster advertises
- Both languages of a page carry the full reciprocal `hreflang` cluster (`en-CA`, `fr-CA`, `x-default`), per-locale `og:locale`, `<html lang>`, JSON-LD `inLanguage`, and a sitemap entry. `verify:prerender` fails the build if any of them disagree

### Web Test Co-location
- Unit test files sit next to the component: `Component.tsx` + `Component.test.tsx`
- No separate `__tests__/` directories
- Run with: `pnpm --filter @nixus/web test`

---

## Language-Specific Rules

### TypeScript
- Strict mode + `noUnusedLocals` + `noUnusedParameters` — unused vars/imports are CI failures
- Path alias `@/*` → `./src/*` in both apps; always use this alias, never relative `../../`
- `moduleResolution: "bundler"`, `isolatedModules: true` — no CommonJS, ESM only
- All types for IPC data shapes live in `apps/desktop/src/lib/types.ts`

### Rust
- All structs derive exactly `#[derive(Debug, Clone, Serialize, Deserialize)]`
- All field names `snake_case`; date fields always `String` (ISO 8601)
- Monetary fields always `i64` with `_cents` suffix — never `f64` for money
- Errors use `?` propagation with `From` impls — avoid `.unwrap()` except in tests

---

## Framework-Specific Rules

### Tauri IPC
- Every command requires `#[tauri::command(rename_all = "snake_case")]`
- All commands return `Result<T, AppError>` — never panic, never return raw strings
- DB access: lock `State<DbState>` with `.map_err(|e| AppError::Database { message: e.to_string() })?`
- `invoke<T>("cmd", { snake_case_arg: val })` — arg names must match Rust parameter names exactly
- Register every new command in `lib.rs`

### TanStack Router (Both Apps)
- File-based routing — `routeTree.gen.ts` is auto-generated; **never edit it manually**
- New routes: create the file in `src/routes/`, re-run dev/build to regenerate routeTree

### TanStack Start (Web Only)
- Use `createRootRoute({ shellComponent })` — shell renders full `<html>` with `<HeadContent>` and `<Scripts>`
- Meta, links, scripts go in `head()` on route definitions — NOT in a standalone `index.html`
- Theme/preference inline scripts must be sync (no `defer`/`async`) to prevent hydration flash
- Prerendering enabled (`crawlLinks: true`) — avoid runtime-only APIs in prerendered routes

### TanStack Query (Desktop)
- All query keys in `queryKeys` object in `lib/constants.ts` — never hardcode strings in hooks
- Every mutation's `onSuccess` must invalidate ALL affected query keys
- Use `keepPreviousData` on paginated/filtered queries (e.g., expenses by month)

### i18n
- Desktop and account apps: all user-visible strings through i18next — no hardcoded English text in JSX
- Web app: all user-visible strings through the typed `src/content/{en,fr}.ts` dictionary — no hardcoded text in JSX, and no i18n library
- Web supports EN at the root and FR under `src/routes/fr/`, one French twin per English route

---

## Testing Rules

### Desktop (Vitest Unit + Playwright E2E)
- Vitest + jsdom for unit tests: i18n locale-parity specs (`src/locales/__tests__/*.test.ts`) and hook tests (`src/hooks/__tests__/*.test.ts`) — no `@testing-library/react` dependency, tests use `createRoot`/`act` directly
- Run: `pnpm --filter @nixus/desktop test`
- Playwright E2E for everything user-flow-shaped — tests live in `apps/desktop/tests/`
- **The desktop Playwright suite is not run by commit/PR CI** — it is the manual `desktop-e2e.yml` workflow (`workflow_dispatch` only). Run it before releasing and before merging household or accessibility changes; a green `desktop-ci.yml` does not prove it
- **E2E runs against the plain Vite dev server (port 1420), not a built Tauri binary** — `window.__TAURI_INTERNALS__.invoke` is stubbed per-spec via `page.addInitScript`; there is no real IPC layer in this suite
- **When adding any always-mounted root-level component that calls `invoke()` on load** (e.g. an app-shell dialog, header widget) — every existing spec's Tauri mock must add a case for the new command(s), or that spec's mock falls through to `Promise.reject("Unknown command")` and the new component renders in its error state. Audit all existing specs' mock switch statements before merging, not after.
- **The always-mounted commands today are `check_picker_gate`, `get_billing_entitlement` and `household_status`.** The household switcher calls `household_status` on load in every spec, so a spec that stubs `window.__TAURI_INTERNALS__` must answer it — with the "not a member" shape (`{ household_id: null, household_name: null, member_status: null, dataset_id: null, read_only: false, eligible: false, sync_ready: false }`) next to its `check_picker_gate` case. `navigation.spec.ts` and `app-launch.spec.ts` mock no Tauri at all and are correct as they are: the switcher renders nothing when the invoke rejects.

### Web (Vitest Unit + Playwright E2E)
- Unit test files co-located with components: `Component.tsx` + `Component.test.tsx`
- No `__tests__/` directories — keep tests next to the source file
- Use `@testing-library/react` for component tests
- Run: `pnpm --filter @nixus/web test`

---

## Code Quality & Style Rules

- **Compilation warnings:** ALL Rust and TypeScript warnings must be resolved before committing
- **Dead code:** Remove if truly unused; add `#[allow(dead_code)]` in Rust only if it will be used soon
- **Comments:** No comments explaining what code does — only comment WHY (hidden constraint, workaround, non-obvious invariant)
- **No console.log:** Remove debug logging before committing

---

## Development Workflow Rules

- **Version bumps require 3 files:** `apps/desktop/package.json` + `apps/desktop/src-tauri/tauri.conf.json` + `apps/desktop/src-tauri/Cargo.toml` (CI reads version from tauri.conf.json)
- **Build commands:**
  - Desktop dev: `pnpm --filter @nixus/desktop tauri dev`
  - Web dev: `pnpm --filter @nixus/web dev`
  - Desktop build: `pnpm --filter @nixus/desktop tauri build`

---

## Anti-Patterns to Avoid

- Floating point for any monetary value — always use integer cents
- SQL queries inside `commands/` — belongs in `db/` layer
- Hardcoded query keys as strings in hooks — use `queryKeys` from `constants.ts`
- Editing `routeTree.gen.ts` manually — it will be overwritten on next dev/build
- Creating UI components that already exist in `@nixus/shared/ui`
- Leaving TypeScript or Rust compilation warnings — CI will fail
- Ignoring `noUnusedLocals`/`noUnusedParameters` — remove unused code or use `_` prefix
- Partial version bumps (updating only 1-2 of the 3 required version files)
- Blocking app functionality when Bedrock/OpenAI is unavailable — AI features must degrade gracefully
- Duplicating types across apps — shared types go in `packages/shared/src/types/`
- Skipping audit log on mutations — every create/update/delete must call `audit_db::insert_audit_log`

---

## Usage Guidelines

**For AI Agents:**
- Read this file before implementing any code in this project
- Follow ALL rules exactly as documented — when in doubt, prefer the more restrictive option
- Update this file if new patterns emerge during implementation

**For Humans:**
- Keep this file lean and focused on agent needs
- Update when technology stack or conventions change
- Remove rules that become obvious over time

_Last Updated: 2026-09-14_

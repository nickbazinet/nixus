# Story 40.3 — AI that understands the household (BUILDER spec)

FR-16, FR-43, FR-44, HD-11. Fast mode: one focused test per acceptance criterion, local commit.

## The seam, and why it is this one

The story names "chat tools `get_net_worth` / `get_accounts`". Those literals do not exist: the
assistant's account/asset/net-worth knowledge is `ai::context`'s **providers** (`Accounts`,
`Assets`), rendered into the system prompt, and the only `tool` the budget agent holds is
`query_expenses`. The household data therefore lands where those questions are actually answered,
and NOT as a new provider:

- `ai::context::accounts()` appends `Shared accounts`, `assets()` appends `Shared assets` plus
  `Household net worth contributed by each member's shared items`, from
  `household_contribution_cache` — each row `[<Display Name>] <item>`.
- The cache is EMPTY in every personal dataset (38.3 writes it only in household view), so a
  personal prompt is byte-identical to its pre-40.3 shape (`a_personal_dataset_renders_no_shared_section_at_all`
  pins both sections exactly).
- Both read the `&Connection` the caller already holds — the OPEN dataset's (AD-6). "No tool opens
  another dataset" is a property of the signature, asserted with a POISONED personal file that is
  compared byte for byte after the render.

## Display names (new `db/household_ai.rs`)

`labelled_contributions` = `db::household::cached_contributions` + a `member_sub -> display name`
map stored in the dataset's own `config` under `household_member_names`, recorded by the 38.3
refresh from the same `GET /me` answer its purge already takes its member list from
(`live_member_subs` -> `live_members`, carrying `display_name`). FR-44: a subject is an identifier,
never a label — an unnamed member's items render under `a household member` and the subject never
reaches the model. Not added to `db::config::LOCAL_ONLY_KEYS` (that would need a count change in a
file another builder holds): HD-7's household allow-list is default-deny, so the key cannot travel
and `snapshot_strip` empties it. `CAPTURE-SANCTIONED (AD-3)` marker on the writer, so the write-site
budget total is unchanged.

## Prompt (FR-43/FR-44)

`chat::build_system_prompt` gained `household: Option<&HouseholdPrompt>`, prepending a `SCOPE:`
paragraph: the user is viewing their HOUSEHOLD, members by display name only, items shared by a
member belong to them, and the assistant cannot see a member's personal ledger. A parameter rather
than something a prompt builder re-derives, so a new agent cannot forget it. `commands::chat`
answers it from `ActiveDataset::scoped_registry().is_shared_ledger()` (HD-7's one value) and the
same connection the context used — prompt and data can never describe two ledgers.

## Chat stays private (FR-16)

No code change: `ScopedRegistry::HOUSEHOLD` already overrides `chat_conversations`/`chat_messages`
to LocalOnly (36.7). `ai/tests_household.rs` proves it END TO END against the REAL registry and the
REAL capture hook: a chat turn written through `ActiveDataset::write` on a household-classified
dataset leaves ZERO `sync_log` rows, and the same write in personal scope leaves some (fails both
ways).

## Routing + statement import

Routing is untouched: `the_hosted_versus_byo_routing_never_asks_which_ledger_is_open` asserts
`ai/backend.rs` names no `household`/`ActiveDataset`/`DatasetKind`/`ScopedRegistry` and still reads
`hosted_ai` — a household turn is routed by the caller's own capability exactly as a personal one.
`import_cc_statement` and `confirm_import` now take `commands::household::refuse_on_active_household`
(`household_unsupported_operation`, label `Importing a statement`) — the route is already hidden and
guarded (36.9/36.11), and this is what makes it a guarantee rather than a hidden control. `AppHandle`
is injected by Tauri, so no frontend or mock change.

## Auto-decisions

Shared sections are capped at 50 rows like every other provider; the per-member net figure reuses
`db::household::member_contributions` so the assistant and the net-worth page cannot disagree. No UI
string added, so no EN/FR change.

# Phase 3: Native tool use

**Goal:** replace the text "fence" protocol with Bedrock's native tool calling. The assistant can
then make several lookups per answer, tool steps survive a reload, and action cards become
approval-gated tools whose parameters the webview cannot change.

**Ships in:** one Lambda deploy, then one desktop release. Needs [Phase 1](01-chat-ux.md) (stream
events, tool step UI). [Phase 2](02-cost-caching.md) must be deployed first, because this phase
adds the fourth cache checkpoint (tools).

## What users get

- Answers that need more than one lookup work, for example "compare Groceries this month vs last
  month, and tell me the biggest merchant". Up to **4 model calls** per visible answer.
- Every lookup shows as a tool step, also after reopening the conversation.
- Action cards are checked **when they are proposed**, not only when confirmed. An unknown category
  or account goes back to the assistant as an error, and it asks the user instead of drawing a
  card that will fail.
- Cards are worded by the app from validated values in the user's language, instead of using
  labels the model wrote.
- A shorter prompt, because protocol instructions and JSON examples are no longer needed.

## Decisions

| Question | Decision |
|----------|----------|
| Quota | One unit per model call, as today (AD-5). Cap model calls per visible answer at `MAX_MODEL_CALLS_PER_TURN = 4`, so one answer costs at most 4 units. |
| Confirmation | Confirming or cancelling a card does **not** call the model, as today. It writes a fixed result line, which costs no quota. |
| Model | `us.anthropic.claude-sonnet-4-6`, unchanged. |
| BYO OpenAI | Chat stays unavailable on OpenAI (`byo_supports`, `ai/backend.rs:195-205`). Native tools make OpenAI chat possible later, as a separate follow-up. |
| Home composer | `send_home_composer_message` keeps its own fence-based proposal (`propose_home_surface_change`). Moving it is a follow-up. |

## Current state

- Tool docs are prose and a fenced JSON protocol inside the system prompt
  (`ai/chat.rs:102-220`), parsed with a regex (`:498-514`).
- Actions work the same way (`:224-420`).
- One tool round per turn (`commands/chat.rs:253-316`).
- `execute_chat_action` receives `action_type` and `params` **from the webview**
  (`commands/chat.rs:988-1074`). The agent allowlist is checked server-side, but the params are
  whatever the card JSON contained.
- The Lambda drops tool-use deltas and ignores block start/stop (`bedrock-client.ts:189-198`), and
  maps the stop reason `tool_use` to `other` (`:57-64`).
- The port is text-only: `AiTurn { role, text }` (`ai/backend.rs:86-90`) and
  `invoke -> String` (`:275`).

## Design

### 1. Wire contract (`packages/shared/src/types/cloud-ai.ts`)

```ts
export interface CloudAiToolSpec {
  readonly name: string;            // ^[a-zA-Z0-9_-]{1,64}$
  readonly description: string;
  readonly input_schema: Readonly<Record<string, unknown>>;   // JSON Schema object
}

export interface CloudAiToolUseContent {      // assistant messages only
  readonly type: "tool_use";
  readonly tool_use_id: string;
  readonly name: string;
  readonly input: Readonly<Record<string, unknown>>;
}

export interface CloudAiToolResultContent {   // user messages only
  readonly type: "tool_result";
  readonly tool_use_id: string;
  readonly status: "success" | "error";
  readonly text: string;
}

export type CloudAiContent =
  | CloudAiTextContent | CloudAiImageContent | CloudAiDocumentContent
  | CloudAiToolUseContent | CloudAiToolResultContent;

export interface CloudAiInvokeRequest {
  readonly operation: CloudAiOperation;
  readonly system: string | readonly CloudAiSystemBlock[];
  readonly messages: readonly CloudAiMessage[];
  readonly client_request_id: string;
  /** chat only. Required whenever a message carries tool_use or tool_result. */
  readonly tools?: readonly CloudAiToolSpec[];
}

export interface CloudAiToolUseStartFrame { readonly type: "tool_use_start"; readonly tool_use_id: string; readonly name: string; }
export interface CloudAiToolUseFrame      { readonly type: "tool_use"; readonly tool_use_id: string; readonly name: string; readonly input_json: string; }

export type CloudAiFrame =
  | CloudAiMetaFrame | CloudAiDeltaFrame | CloudAiToolUseStartFrame | CloudAiToolUseFrame
  | CloudAiEndFrame | CloudAiErrorFrame;

export type CloudAiStopReason = /* existing */ | "tool_use";
```

- **Compatibility:** old desktops treat an unknown frame type as a parse error, and after `meta`
  that is a **charged** failure (`hosted_bedrock.rs:736-742`, pinned at `:1074-1077`). So the
  server sends `tool_use_start` / `tool_use` frames **only when the request has `tools`**. Old
  desktops never send `tools`.
- The top-level field set becomes four required fields plus optional `tools`. Update
  `REQUEST_FIELDS`, the four-key test in `cloud-ai.test.ts:119-126` and the Rust test
  `the_body_carries_exactly_the_four_contract_fields` (`hosted_bedrock.rs:846-857`) to "four plus
  optional `tools`".
- `input_json` is the raw JSON the model produced. The desktop parses and validates it like every
  other model output. On the next request it sends the parsed object, or `{}` with an error
  `tool_result` if it did not parse.
- This extends the closed request schema (AD-8) and the frame set (AD-7). Record it as an
  amendment in `docs/project-context.md`. Tool ownership stays with the desktop: the server
  only relays.

### 2. Lambda (`apps/api-bedrock`)

**Validation (`src/lib/validation.ts`):**
- `tools`: allowed for `chat` only; 1–16 entries; closed fields `["name","description","input_schema"]`.
  Names must match the pattern above and be unique. Descriptions must be non-empty and at most
  4 KiB. `input_schema` must be an object with `type: "object"`.
- `tool_use` (assistant only) and `tool_result` (user only): closed fields; non-empty ids; allowed
  only when `tools` is present.
- Pairing: every `tool_result` must answer a `tool_use` in the assistant message right before it.
  Every `tool_use` in a message that is followed by a user message must be answered there. This is
  checked here so a mistake returns `validation` instead of a Bedrock `ValidationException` after
  reserve. That would be refunded as `hosted_unavailable`, fall back to BYO and hide the bug.
- `validateChatShape` (`:340-379`): the attachment must sit on **the newest user message that has a
  text block**, not simply the newest user message. A user message holding only tool results is
  skipped.
- `validateTurnOrder` (`:431-453`) is unchanged: tool calls still alternate between assistant and
  user.
- Tools JSON counts against the existing `chat` 1 MiB serialized ceiling.

**Bedrock adapter (`src/lib/bedrock-client.ts`):**
- `toConverseContent` maps `tool_use` to `{ toolUse: { toolUseId, name, input } }` and
  `tool_result` to `{ toolResult: { toolUseId, status, content: [{ text }] } }`.
- `streamConverse` sends `toolConfig: { tools: [{ toolSpec: { name, description, inputSchema: { json } } }, cachePoint?] }`.
  When the prompt cache is enabled, a 1-hour `cachePoint` goes after the last tool, so the order is
  tools 1h → system 1h → system 5m → last message 5m: four checkpoints, a valid order.
  No `toolChoice` (defaults to auto).
- `normalizeConverseStream`:
  - On `contentBlockStart.start.toolUse`, emit `tool_use_start`.
  - Accumulate `contentBlockDelta.delta.toolUse.input` per block index.
  - On `contentBlockStop` for a tool block, emit `tool_use` with the joined string.
  - Text handling is unchanged. Reasoning is still dropped.
- `STOP_REASONS` gains `tool_use`. The pinned test at `bedrock-client.test.ts:58-63` changes.

**Handler (`src/handlers/invoke.ts`):**
- Writes the two new frames (`:374-394`).
- Tool inputs and results are content and are **never logged** (AD-11). Log only the tool count
  per call, optionally.
- Still exactly one Bedrock call per request (`bedrock-client.test.ts:432-454`). The loop lives on
  the desktop.

### 3. Desktop port (`ai/backend.rs`, `ai/hosted_bedrock.rs`)

```rust
pub enum AiBlock {
    Text(String),
    ToolUse { id: String, name: String, input: serde_json::Value },
    ToolResult { id: String, text: String, is_error: bool },
}
pub struct AiTurn { pub role: AiRole, pub blocks: Vec<AiBlock> }   // AiTurn::user(text) keeps working

pub struct ToolSpec { pub name: &'static str, pub description: &'static str, pub input_schema: serde_json::Value }

pub struct AiRequest { /* … */ pub tools: Vec<ToolSpec> }          // empty for non-chat operations

pub enum AiEvent<'a> { TextDelta(&'a str), ToolUseStarted { id: &'a str, name: &'a str } }
pub type EventSink<'a> = &'a (dyn Fn(AiEvent<'_>) + Send + Sync);

pub struct ToolUse { pub id: String, pub name: String, pub input_json: String }
pub struct AiReply { pub text: String, pub tool_uses: Vec<ToolUse>, pub stop: AiStopReason }

pub async fn invoke_reply(byo, request, sink: EventSink) -> Result<AiReply, AppError>;   // chat
pub async fn invoke(byo, request, on_delta: DeltaSink) -> Result<String, AppError>;      // unchanged signature for the other surfaces
```

- `invoke` wraps `invoke_reply` and refuses a reply that contains tool uses, so the other four
  surfaces cannot receive one by accident.
- **Hosted:**
  - `WireContent` gains `ToolUse` and `ToolResult`.
  - `WireInvokeRequest` gains `#[serde(skip_serializing_if = "Vec::is_empty")] tools`.
  - `WireFrame` gains `ToolUseStart` and `ToolUse`.
  - `read_ndjson_stream` collects tool uses and forwards `ToolUseStarted`.
- **BYO Bedrock:**
  - `byo_bedrock_messages` builds `ContentBlock::ToolUse` / `ToolResult`.
  - `converse_stream` gets `.tool_config(...)` with the same tool cache point.
  - The stream loop handles `ContentBlockStart` (tool use), `ContentBlockDelta` (`ToolUse` input
    deltas) and `ContentBlockStop` (`backend.rs:514-535`).
  - The non-streaming path is unused for chat.
- `attachment_turn_index` (`backend.rs:407-411`) returns the newest user turn **with a text block**.
  This matches the server rule and reverses
  `the_post_tool_invocation_carries_the_attachment_on_the_tool_result_turn` (`backend.rs:966-996`).
- Tests that need care:
  - `a_chat_attachment_never_puts_a_file_name_on_the_wire` asserts the body contains no `"name"`
    (`hosted_bedrock.rs:994-1002`). Tool specs have `name`, so scope the assertion to the
    attachment block.
  - `the_body_never_carries_a_model_or_token_limit` searches for `"model"`
    (`hosted_bedrock.rs:860-868`). Keep tool-description fixtures free of that word, or scope the
    check to top-level keys.

### 4. Tool and action registry (`ai/chat.rs`, `ai/tools.rs` new)

- `tool_fragment` prose becomes `fn tool_spec(name) -> ToolSpec` with a JSON schema written with
  `serde_json::json!`. The usage guidance stays in the description: categories by name, relative
  dates turned into absolute dates, trust the applied filters, the limit-reached rule.
- The vehicle matching guidance and the maintenance data model stay in the stable system block,
  because they are general instructions, not tool parameters.
- **Action tools** use the existing action type names (`create_expense`, `create_budget_category`,
  `batch_actions`, `update_balance`, `create_account`, `update_asset_value`). Each description
  starts with "Proposes … to the user. Nothing is written until the user confirms." There is no
  `display` field: the app words the card.
- `AgentSpec.tools` and `AgentSpec.actions` (`ai/agents.rs:59-61`) stay the enforcement. The request
  carries only the specs in the agent's two allowlists.
- One test per tool checks that every schema property is read by the matching parser
  (`expense_filters_from_params` `commands/chat.rs:487`, the maintenance filters `:594-650`, the
  action param readers), and that no parser reads a property the schema lacks.
- Remove `render_tool_section`, `parse_model_block`, `parse_tool_call`, the fence examples and the
  "respond with ONLY a JSON block" rules. Keep the batching and "do not repeat a refused card"
  guidance, reworded for tools.

### 5. The turn loop (`commands/chat.rs`)

```
for step in 0..MAX_MODEL_CALLS_PER_TURN {
    reply = invoke_reply(byo, request(step), sink)      // routed independently every step (AD-9)
    persist reply as one assistant row
        (tool_call if it has tool uses, otherwise chat)
    if reply.tool_uses is empty { break }

    if any tool use is an action tool {
        validate it now (same checks as execute, read-only)
        valid   → emit ActionProposed, stop the loop (the answer waits for the user)
        invalid → give it back as an error tool_result and continue
        any other tool use in the same reply → error result "Not run: an action was proposed in the same step"
    }
    run each query tool (allowlist check as today) → one user tool_result row → ToolFinished events
    if step == MAX_MODEL_CALLS_PER_TURN - 2 {
        add a text block to that user turn: "No more lookups are available for this answer. Answer with what you have."
    }
}
if the last call still asked for tools: keep its text, emit Finished { reason: Other }
    (the UI shows a localized "stopped after several lookups" note)
```

- Several tool uses in one reply (parallel calls) run one after another and are answered together.
- Unknown or not-allowed tools get an error result, as `tool_not_allowed_result` does today
  (`ai/chat.rs:494-496`).
- Tool failures (`AppError::Validation` from a parser) become error results. The model sees the
  safe message, never a stack trace.
- `tool_result` text is the existing formatted output (`format_tool_result`,
  `format_maintenance_*`). It is never logged.
- **Stop (Phase 1)** between steps ends the loop. Unanswered tool uses are handled by the history
  rule below.
- **Source guard:** `the_chat_tool_loop_routes_each_invocation_independently`
  (`backend.rs:1696-1713`) pins exactly two `stream_chat_response(` calls. Replace it with a guard
  that the model is called from inside the step loop and that the request (and so the routing) is
  rebuilt on every step.

### 6. Storage, with no schema change

`chat_messages.message_type` already allows `chat`, `tool_call` and `tool_result`
(`migrations/013_chat_message_type.sql`). Changing that CHECK would mean rebuilding a synced
table, so it stays. New tool rows store versioned JSON in `content`:

```json
// tool_call (assistant)
{ "v": 1, "text": "Let me check both months.", "tool_uses": [{ "id": "tooluse_…", "name": "query_expenses", "input": { … } }] }

// tool_result (user)
{ "v": 1, "results": [{ "id": "tooluse_…", "is_error": false, "text": "Tool result for query_expenses …",
                         "summary": { "applied": { … }, "row_count": 12, "truncated": false } }] }

// action proposal: a tool_call row whose tool_use is an action tool;
// the outcome is the existing fixed chat line plus a tool_result row with the result text
```

- Legacy rows (text fences, from before this phase) do not start with `{"v":`. They are read as
  plain text, as today.
- `chat_messages.content` is `Immutable` and synced (`sync/registry.rs:297-303`), so tool steps
  appear on the user's other computers too. It is local-only in household view.
- **AI history** keeps today's rule (`db/chat.rs:123-139`): all `chat` rows, plus tool rows after
  the last `chat` row. Older turns' tool exchanges are left out, which keeps tokens down.
  `build_history_turns` turns JSON rows back into `AiBlock`s.
- **Dangling tool uses** must never reach Bedrock. This covers a stopped turn, an unanswered
  proposal followed by a new question, or a crash. When building history, any `tool_use` with no
  matching result in the next row is turned into a text line
  (`[Proposed create_expense; the user did not act on it]`). This costs no write.
  `alternating_turns` still merges same-role runs.
- The user row literal `insert_message(tx, conv_id, "user", &message, "chat")` is unchanged
  (`backend.rs:1441-1460`).

### 7. Confirming an action by id

```rust
#[tauri::command(rename_all = "snake_case")]
pub fn execute_chat_action(state, conversation_id: i64, tool_use_id: Option<String>,
    action_type: Option<String>, params: Option<serde_json::Value>) -> Result<ActionResult, AppError>
```

- **New path:** with `tool_use_id`, Rust loads the proposal from the conversation's stored
  `tool_call` row and runs **those** params. The webview sends only the id, so it cannot change what
  gets written. The allowlist check (`conversation_allows_action`, `:791-806`) and the
  `run_chat_action` path are unchanged. It also writes a `tool_result` row (success or failure
  text) next to the existing fixed chat line, keeping the audit-plus-message single write
  (`:1057-1063`).
- **Legacy path:** `action_type` + `params` stays for cards in conversations from before this
  phase. It is accepted only when the conversation has no `v1` proposal with that type; remove it
  in a later release.
- `record_chat_action_cancelled` gains an optional `tool_use_id` in the same way.
- Re-confirming the same `tool_use_id` is refused: look for an existing result row. Today a
  double-click is stopped only in the UI.
- `ACTION_TYPES` (`:731-741`) and `src/lib/chatActions.ts` stay in sync. The Vitest at
  `src/lib/__tests__/chatActions.test.ts:12-25` reads the Rust array.

### 8. Stream events and UI (extends Phase 1)

New `ChatStreamEvent`s: `ActionProposed { call_id, action_type, preview: ActionPreview }`, and
`ToolFinished` gains `is_error`. Phase 1's `FenceGate` and `ActionPending` are removed.

```rust
pub struct ActionPreview { pub rows: Vec<PreviewRow> }        // built in Rust from validated params + DB lookups
pub struct PreviewRow { pub field: PreviewField, pub value: PreviewValue }
pub enum PreviewValue { Text(String), Cents(i64), Date(String), Category(String), Account(String) }
```

- The preview resolves ids to names from the database: account and asset names, category and
  group names. So the card never shows a raw id and never relies on text the model wrote. The UI
  formats `Cents` with `useFormatCurrency` and labels fields with i18n keys.
- `get_chat_transcript(conversation_id)` (new) replaces `get_chat_messages` for the chat routes.
  It returns display messages with parts (text, tool steps, proposals with their outcome), so a
  reloaded conversation looks the same as it did live. Keep `get_chat_messages` until the Home
  path stops using it.
- **Frontend:**
  - A proposal becomes a `dynamic-tool` part rendered with AI Elements **Confirmation**. Confirm
    calls `execute_chat_action({ conversation_id, tool_use_id })` and sets the part's output
    locally, with no model call.
  - Retire `parseActionFromContent` for new messages; keep it for legacy rows.
  - The tool step UI from Phase 1 shows error steps in their own style.
- **i18n:** `chat.tool.error`, `chat.lookupLimitReached`, `chat.action.field.*` and preview labels,
  in EN and FR.

### 9. Prompt and caching

- System blocks lose about the whole `## Tools` and `## Actions` protocol text. Measure the new
  stable block; it must stay at or above 1,024 tokens to stay cacheable. Tools are cached on their
  own checkpoint anyway.
- The volatile block is unchanged.

## Work breakdown

1. **Shared contract and fixtures.** Types, union locks in `cloud-ai.test.ts`, compile fixtures in
   `cloud-ai-contract.test.ts`. If Phase 2 did not add `cloud-ai.fixtures.json`, add it now:
   this phase is where TS/Rust drift is most likely.
2. **Lambda.** Validation (tools, blocks, pairing, attachment rule), adapter, stream normalizer,
   frames, stop reason. Deploy through CI.
3. **Desktop port.** `AiBlock`, `AiReply`, `invoke_reply`, hosted wire types and frames, BYO
   Bedrock tool support, attachment carrier rule.
4. **Tool registry.** Schemas, descriptions, parser parity tests, prompt cleanup.
5. **Turn loop.** Step cap, action proposal validation, error results, history rebuild from JSON,
   dangling tool use rule, guard replacement.
6. **Confirmation by id.** `execute_chat_action` / `record_chat_action_cancelled`,
   double-confirm refusal, `ActionPreview`.
7. **Transcript and UI.** `get_chat_transcript`, `toUiChunks` additions, Confirmation card, error
   steps, i18n.
8. **Docs.** `docs/project-context.md`:
   - the AD-7/AD-8 amendment;
   - "a chat turn with a tool round-trip consumes two" (`:78`) becomes "up to four";
   - the chat tool loop description (`:98`).

   Also update `docs/runbooks/hosted-ai-rollout.md` and any user-facing copy that mentions how many
   requests a question uses.

## Tests

**`apps/api-bedrock`**
- `lib/validation.test.ts`:
  - tools on chat only;
  - name pattern, duplicates, limits;
  - `tool_use` on a user message, `tool_result` on an assistant message;
  - pairing failures;
  - tools missing while blocks are present;
  - attachment on the newest user text message with tool results after it;
  - unknown fields.
- `lib/bedrock-client.test.ts`:
  - content mapping;
  - `toolConfig` with a cache point;
  - stream with interleaved text and two tool blocks;
  - a tool block with input split across deltas;
  - `tool_use` stop reason.
- `handlers/invoke.test.ts`: frame order with tool frames; no tool frames without `tools`.

**Desktop Rust**
- Hosted: tool frames parsed; old frame set still parsed; request body with and without `tools`.
- `hosted_e2e.rs`: an NDJSON tool turn end to end through `invoke_reply`.
- BYO Bedrock: request builder with tool blocks; stream handling of tool blocks (mock the event
  stream as the existing tests do).
- Loop:
  - zero, one and three tool steps;
  - the cap reached;
  - parallel tool uses;
  - action plus query in one reply;
  - an invalid action going back to the model;
  - not-allowed tool;
  - each step routed independently.
- History: JSON round trip; legacy rows; dangling tool use becomes text; alternation.
- `execute_chat_action` by id:
  - runs the stored params, ignoring anything else;
  - refuses a second confirm;
  - allowlist still enforced;
  - audit row written.
- `ai/tests_household.rs`: tool steps in household view write no `sync_log` rows (chat is
  local-only there, `tests_household.rs:269`).

**Vitest:** `toUiChunks` for `action_proposed` and error steps; the transcript mapping.

**Playwright** (using the Phase 1 channel helper):
- `chat-expense-query.spec.ts`: two lookups in one answer show two steps; reload shows the same
  steps (mock `get_chat_transcript`).
- `chat.spec.ts`:
  - a proposal renders from the preview;
  - Confirm calls `execute_chat_action` with `tool_use_id` only;
  - Cancel;
  - a second Confirm is not possible;
  - a legacy fence card in an old conversation still works.
- `chat-maintenance-query.spec.ts`: an error step renders and the answer continues.

## Rollout

1. Deploy the Lambda. Old desktops are unaffected: they send no `tools` and get no new frames.
2. Release the desktop.
3. Watch `invoke_completed` logs: calls per turn (through `client_request_id` patterns or a new
   `step` field, metadata only), `tool_use` stop reasons, and `validation` refusals.

## Risks and open questions

| Risk | Mitigation |
|------|------------|
| Up to 4 units per answer uses the monthly hosted cap (1,000) faster | The cap of 4; the prompt asks for one combined lookup where possible; watch calls per turn after release. |
| The model emits invalid tool JSON | It goes back as an error result; the step counts toward the cap. |
| A pairing mistake reaches Bedrock and is refunded as an outage, falling back to BYO | Server-side pairing validation returns `validation`; desktop history rules plus tests. |
| Mixed legacy and v1 rows in one conversation | Legacy detection by the `{"v":` prefix; legacy confirm path kept for one release. |
| Losing the "first thing the model reads" household scope (Phase 2) combined with tool output | Household tests run with tool turns. |

## Done when

- All [quality gates](README.md#quality-gates-for-every-phase) pass.
- No ```` ```tool_call ```` or ```` ```action ```` text protocol remains in the chat agents' prompts
  or parsers. The Home composer keeps its own for now.
- A two-lookup question works on hosted and on BYO Bedrock, and the conversation looks the same
  after a reload.
- A card can only execute the parameters that were proposed and validated.

## Implementation notes

Where the code disagreed with the plan above, or the plan left a choice open, this is what was built.

- **Stop reason name.** The capped answer ends with `FinishReason::LookupLimit` (`lookup_limit` on the wire), not `Other`, so the UI can say why without guessing.
- **A new direct dependency.** `aws-smithy-types` is now a direct dependency of the desktop crate, only for `Document`, which the Bedrock SDK does not re-export. It was already in `Cargo.lock`.
- **The attachment moves on the last call.** The "No more lookups…" text block makes the final tool-result turn the newest user turn with text, so the file follows it there. Tool results stay first in the message, then the file, then the text.
- **Proposal checks are the write's own, plus two.** The proposal and the write call the same `plan_*` readers. A `create_expense` date is now validated as `YYYY-MM-DD` and `amount_cents` accepts a quoted integer, on both sides. A proposal for a category that already exists is refused (the write still treats a repeat as a no-op), and a batch is refused whole if any item is invalid.
- **Confirmation is one write.** The action, its audit row, its `tool_result` and the chat line are a single transaction, not two, so a failed settle cannot leave an executed action unanswered. A failure writes its own `failed` result and the fixed failure line, so the id cannot be replayed.
- **No `ToolStarted` for a change tool.** A change tool is not a step; it surfaces as a card once checked. A Stop while a call is still streaming now keeps the text written before it, because the text is persisted with the call's row only once the reply is whole.
- **Reload.** `get_chat_transcript` returns messages made of parts. A lookup asked for and never answered (the cap, a crash) is shown as the "stopped after several lookups" note. The note line after a cancelled or failed card is worded by the webview, not shown from the stored English line.
- **Regenerate** is refused once a proposal has a settled result, because a card from native tools is a tool row, not a second answer.
- **The Home bar's chat** (budget helper, car upkeep) uses the same events, so it renders proposals too, confirmed by id against the chat conversation. The Home composer itself is unchanged.
- **History rule kept, with a consequence.** A proposal the user never acts on, followed by a new question, is a tool row before the newest `chat` row, so the model no longer sees it. The dangling-tool-use rule covers rows still inside the window (a stopped turn, a retry). If this matters, the fix is to keep unsettled proposals in the window, which changes the rule in `db/chat.rs`.
- **Stable block size.** The budget helper's stable block is about 2,400 characters (roughly 600 tokens) and the car agent's about 3,900. The checkpoint minimum is measured cumulatively, tools first, so the 1-hour system checkpoint sits behind about 2,100 tokens of tools plus prompt for the budget helper and about 1,350 for the car agent. The tools checkpoint alone is about 1,500 tokens for the budget helper and under the minimum for the car agent, where it is simply not used. These are character estimates; confirm with `cache_write_input_tokens` after deploy.
- **Lambda.** `tool_use` names are not checked against `tools`; `tool_result` text must be non-blank; a trailing assistant message may not hold a `tool_use`.
- **Playwright.** The Phase 1 helper `tests/support/chatChannel.ts` does not exist in the repo; the specs carry their own channel mocks.

# Phase 1: Chat UX foundation

**Goal:** make chatting feel smooth and predictable, without changing the model, the hosted
wire contract or the database schema.

**Ships in:** one desktop release. No Lambda change.

## What users get

- Answers render as formatted markdown **while** they stream. No jump when the answer finishes.
- The conversation scrolls with the answer only while the user is at the bottom. Scrolling up to
  read stops the auto-scroll, and a "jump to latest" button appears.
- A **Stop** button that really stops the request.
- **Retry** on a failed answer, **Regenerate** on the last answer, **Copy** on every answer.
- Tool use is visible: "Searched expenses · Groceries · Nov 1 – Nov 30 · 12 results" instead of a
  generic "Searching…" that replaces the reply.
- Action cards appear as a "Preparing…" placeholder while they stream, instead of raw JSON.
- No hardcoded English in chat errors or notices.

## Out of scope

- Native tool calling, several lookups per answer, approval-gated tools → [Phase 3](03-native-tools.md).
- Editing a sent message and branching. Can be added later by layering assistant-ui on the same
  `useChat` (`@assistant-ui/ai-sdk`), with no backend change.
- Showing tool steps after reloading a conversation (needs structured storage → Phase 3).
- The Home "surface" composer (`send_home_composer_message`), which does not stream. Only its
  chat-routed path moves to the new stream.

## Current state

| Problem | Where |
|---------|-------|
| Plain text while streaming, markdown after | `apps/desktop/src/components/chat/ChatMessageBubble.tsx:263-271` |
| Log forced to the bottom on every change | `apps/desktop/src/routes/ai.$agentId.tsx:77-81`; `components/home/HomeComposerPanel.tsx:124-127` |
| App-wide events, ownership gated by an `enabled` flag | `chat:response-chunk` / `chat:tool-executing`, emitted in `src-tauri/src/ai/chat.rs:657-684` and `src-tauri/src/commands/chat.rs:269`; listened in `src/hooks/useAiStream.ts:58,69` |
| Two `done: true` events in one tool turn | `stream_chat_response` is called twice (`commands/chat.rs:236,295`), each emits `done` |
| Raw tool fence streamed to the UI, then a string sentinel `"tool-searching"` | `useAiStream.ts:72`; `ChatMessageBubble.tsx:129-131` |
| Messages keyed by array index | `ai.$agentId.tsx:197-199` |
| Hardcoded English | `src/hooks/useChat.ts:157,197,237,257,269` |
| No stop, retry, regenerate, copy | — |

Consumers of the stream today: `useChat` (used by `routes/ai.$agentId.tsx` and
`components/chat/FloatingChatBar.tsx`) and `useHomeComposer` (`src/hooks/useHome.ts:154-159, 211`).

## Design

### 1. One stream per request: a Tauri `Channel`

Replace both app-wide events with a `tauri::ipc::Channel<ChatStreamEvent>` passed as a command
argument. Each request gets its own stream, so the `enabled` ownership flag and the "R3"
workaround go away. `core:default` already allows channels (`capabilities/default.json`); no
capability change.

Rust emits its **own closed, snake_case event union**, following the IPC naming rule. The
frontend converts it to AI SDK chunks in one pure function. That keeps the Rust side independent
of AI SDK version changes.

```rust
// src-tauri/src/ai/chat_stream.rs (new)
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatStreamEvent {
    TurnStarted { conversation_id: i64 },
    TextDelta { text: String },
    /// A fenced ```action block is streaming; the UI shows a placeholder until it completes.
    ActionPending,
    ToolStarted { call_id: String, tool: String },
    ToolFinished { call_id: String, tool: String, summary: ToolSummary },
    /// The model call is starting again after a tool result.
    StepStarted,
    Finished { reason: FinishReason },
    Failed { error: AppError },
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolSummary {
    /// Filters that were actually applied, as structured values the UI formats and translates.
    pub applied: serde_json::Value,
    pub row_count: i64,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishReason { Completed, Stopped, MaxTokens, Other }
```

- `TurnStarted` replaces the `conversation_id` the frontend reads from the `invoke` result
  today, so a new conversation is known before the first token arrives.
- There is exactly one `Finished` or `Failed` per visible turn, which fixes the double `done`.
- `Failed` carries the same `AppError` the command returns today, so `parseAppError`, hosted error
  codes and attachment refusals keep working unchanged. It must never carry model output (the
  `no_ai_module_puts_raw_model_output_in_an_error` guard in `backend.rs` still applies).
- `ToolSummary.applied` comes from `describe_applied_filters`' inputs (`ai/chat.rs:516-536`),
  not from model text. It never reaches a log line.

### 2. Commands

```rust
#[tauri::command(rename_all = "snake_case")]
pub async fn send_chat_message(
    app: AppHandle, db_state: State<'_, DbState>, ai_state: State<'_, Mutex<AiState>>,
    runs: State<'_, ChatRuns>,
    turn_id: String,                       // client-generated UUID
    message: String,
    conversation_id: Option<i64>,
    agent_id: String,
    attachment_path: Option<String>,
    on_event: Channel<ChatStreamEvent>,
) -> Result<SendMessageResult, AppError>

#[tauri::command(rename_all = "snake_case")]
pub fn cancel_chat_turn(runs: State<'_, ChatRuns>, turn_id: String) -> Result<(), AppError>

#[tauri::command(rename_all = "snake_case")]
pub async fn retry_chat_turn(/* same state + runs */ turn_id: String, conversation_id: i64,
    agent_id: String, attachment_path: Option<String>, on_event: Channel<ChatStreamEvent>)
    -> Result<SendMessageResult, AppError>

#[tauri::command(rename_all = "snake_case")]
pub async fn regenerate_chat_turn(/* same as retry */) -> Result<SendMessageResult, AppError>
```

- **Keep the name `send_chat_message`.** The Playwright mocks and the source guards in
  `backend.rs:1441-1477` key on it. Keep the literal
  `insert_message(tx, conv_id, "user", &message, "chat")`.
- **`ChatRuns`** is managed state: `Mutex<HashMap<String, CancellationToken>>`. Add `tokio-util`
  for `CancellationToken`; it is not in `Cargo.toml` today. Alternatively use a
  `tokio::sync::watch` flag and avoid the dependency. The turn runs inside
  `tokio::select! { _ = token.cancelled() => …, r = run_turn(…) => r }` and the entry is removed in
  every exit path.
- **On stop:** dropping the future drops the hosted `reqwest` stream or the BYO Bedrock stream.
  Persist the partial assistant text as a normal `chat` row, so a reload shows what the user saw.
  Emit `Finished { reason: Stopped }`. After `messageStart` the hosted call is already charged
  (AD-7); stopping saves the user's time, not a quota unit. Stopping the Lambda's Bedrock call
  when the client disconnects is a [Phase 2](02-cost-caching.md) task.
- **Retry** runs the turn again without inserting a new user row. It is for turns that failed
  before an answer was saved. Today a failed turn leaves its user row, and `alternating_turns`
  merges it with the next one (`commands/chat.rs:52-86`), so retry is safe.
- **Regenerate** deletes the rows after the last user `chat` row (the answer and any
  `tool_call`/`tool_result` rows), then runs the turn again. Needs a new
  `chat_db::delete_messages_after(tx, conversation_id, message_id)`:
  - mark it `// CAPTURE-SANCTIONED (AD-3)` and call it only through `ActiveDataset::write`, so sync
    captures the deletes and `sync-write-site-budget.json` (total 7) does not grow;
  - add an audit entry (`chat_message`, `regenerate`, metadata only, never content).
  If the sync engine cannot tombstone `chat_messages` rows (no chat delete exists anywhere today),
  fall back to appending the new answer and hiding the superseded one in
  `get_conversation_messages_for_display`. **Check this first; it decides the implementation.**
- Register the new commands in `src-tauri/src/lib.rs:356-365`.

### 3. Hide fences while they stream (`FenceGate`)

The model still uses the text protocol in this phase. A small streaming filter sits between the
backend's delta sink and the channel:

- While the reply's first non-whitespace characters could still be the start of
  `` ```tool_call `` or `` ```action ``, hold the deltas back.
- If the reply turns out to be a tool call: emit nothing, then `ToolStarted` when the command
  starts executing the tool (where `chat:tool-executing` is emitted today), then `ToolFinished`
  with the summary, then `StepStarted` before the second model call.
- If the reply is an action fence: emit `ActionPending` once, then the full text when the fence
  closes, so the card renders complete in one step.
- Otherwise flush the held text and stream normally.

Pure function, unit-tested in Rust: split points inside the fence marker, whitespace before it,
fences in the middle of prose, and an unterminated fence at the end of the stream.

### 4. Frontend: AI SDK `useChat` with a Tauri transport

New dependencies in `apps/desktop/package.json`: `ai` and `@ai-sdk/react` (v7), `streamdown`.
No provider package: the browser never calls a model.

```
src/lib/chatStream.ts        toUiChunks(event): UIMessageChunk[]   // pure, Vitest-tested
src/lib/tauriChatTransport.ts class TauriChatTransport implements ChatTransport<UIMessage>
src/hooks/useAgentChat.ts    wraps useChat; replaces useChat.ts + useAiStream.ts
```

**`TauriChatTransport.sendMessages({ chatId, messages, trigger, abortSignal, body })`:**
- Sends only the new user text and `body.attachment_path`. Rust rebuilds history from SQLite as it
  does today; the transport never sends the client's message list.
- `trigger === "regenerate-message"` → `regenerate_chat_turn`; a retry → `retry_chat_turn`;
  otherwise `send_chat_message`.
- Creates `new Channel<ChatStreamEvent>()`, pipes it into a `ReadableStream<UIMessageChunk>`
  through `toUiChunks`, and on `abortSignal` calls `cancel_chat_turn`. Handle Stop arriving
  before the command has started (the assistant-ui Tauri guide shows the pattern).
- `reconnectToStream` returns `null`.

**Mapping (`toUiChunks`):**

| `ChatStreamEvent` | AI SDK chunks |
|-------------------|---------------|
| `turn_started` | `start` + transient `data-conversation { conversation_id }` |
| `text_delta` | `text-start` (first time in a step), `text-delta` |
| `action_pending` | transient `data-action-pending` |
| `tool_started` | `text-end` if open, `tool-input-available { dynamic: true, toolName, input: {} }` |
| `tool_finished` | `tool-output-available { output: summary }` |
| `step_started` | `finish-step`, `start-step` |
| `finished` | `text-end` if open, `finish` |
| `failed` | `error` (with the serialized `AppError` so the hook can narrow it) |

Check the exact chunk names and fields against the installed `ai@7` types; the table follows the
v5–v7 UI message stream protocol. Tools are not declared on the client, so they arrive as
`dynamic-tool` parts.

**`useAgentChat({ agentId, initialConversationId })`:**
- Loads history with `get_chat_messages` and maps rows to `UIMessage`s with ids `db-<id>`.
  Keep `inferChatActionOutcomes` (`src/lib/chatActions.ts:179`) for settled action cards.
- Tracks `conversationId` from `data-conversation` and invalidates
  `queryKeys.chatConversations(agentId)` on a new conversation, as `useChat.ts:134` does today.
- Keeps `confirmAction` / `cancelAction` (`execute_chat_action`, `record_chat_action_cancelled`)
  and appends their result through `setMessages`.
- Narrows `error` with `parseAppError` into the same `ChatError` union the routes render today.
- Every fallback string becomes an i18n key (see §6).

### 5. Components

Install with the shadcn CLI (`components.json` is already `base-nova` on Base UI). shadcn
**AI Elements** replaced Vercel's version in Oct 2026.

| Need | Source | Destination |
|------|--------|-------------|
| Message Scroller (scroll anchoring, follow-at-bottom, jump button) | shadcn `message-scroller` | `src/components/ai-elements/` |
| Message, Bubble | shadcn `message`, `bubble` | `src/components/ai-elements/` |
| Prompt Input | AI Elements `prompt-input` | `src/components/ai-elements/` |
| Tool step | AI Elements `tool` (built on Trace) | `src/components/ai-elements/` |
| Suggestion (starters) | AI Elements `suggestion` | `src/components/ai-elements/` |
| Shimmer ("Preparing…", "Thinking…") | shadcn `shimmer` util | `src/components/ai-elements/` |
| Textarea, Input Group, Collapsible | shadcn primitives | `packages/shared/src/ui/` (generic, so they belong in shared per project rule 8) |
| Streaming markdown | `streamdown` | used inside the message component |

Notes:
- Before adding any primitive, check `packages/shared/src/ui/` first; Button, Card, Alert, Tooltip,
  IconChip already exist there and must be reused.
- The shadcn color names AI Elements uses are already mapped to Nixus tokens
  (`packages/shared/src/styles/tokens.css:387-445`). Restyle to match the current look
  (`docs/images/screenshot-ai-chat.png`) rather than shadcn defaults.
- Add `@source "../node_modules/streamdown/dist/*.js";` next to the existing `@source` in
  `src/index.css:21`.
- **Streamdown keeps what `ChatMessageBubble.tsx` does today:** pass the existing
  `markdownComponents` (`:288-355`) and `remark-gfm` with `singleTilde: false` (`:17-19`), or
  disable strikethrough if Streamdown's plugin pipeline differs. A dollar figure written as
  `~$430` must not be struck through. Do not enable the mermaid, math or code-highlighting plugins.
- Keep the accessibility contract: `role="log"` without `aria-live` on the list, the per-sentence
  `useSentenceAnnouncement` live region (`ChatMessageBubble.tsx:76-116`), `SURFACE_HEADING_ID`,
  focus restore in the floating bar, Escape to close.
- Keep the existing `data-testid`s where the element still exists, to limit Playwright churn.

**Component split (replacing `ChatMessageBubble.tsx`, 355 lines):**
- `ChatMessage` renders a `UIMessage`'s parts: text (Streamdown), `dynamic-tool` (Tool step),
  action card, thinking/preparing shimmer.
- `ActionCard` is extracted unchanged from `ChatMessageBubble.tsx:157-262`, still driven by
  `parseActionFromContent`.
- `ToolStep` formats `ToolSummary` with i18n keys per tool (`chat.tool.queryExpenses.*`,
  `chat.tool.maintenanceStatus.*`, `chat.tool.maintenanceHistory.*`), dates with `date-fns` and
  the active locale, and is collapsible.
- `MessageActions` shows Copy on every assistant message, and Regenerate on the last one.
- `ChatComposer` becomes Prompt Input plus the existing attachment chip and error, and its send
  button turns into Stop while `status` is `submitted` or `streaming`.

**Surfaces to migrate:**
- `routes/ai.$agentId.tsx`: Message Scroller, `useAgentChat`, starters as Suggestion, freshness
  line unchanged, error alerts unchanged.
- `components/chat/FloatingChatBar.tsx`: `useAgentChat({ agentId })`; still shows only the latest
  exchange; gets Stop.
- `hooks/useHome.ts` chat-routed path (`:211`): call the transport's lower-level
  `streamChatTurn()` directly and keep Home's own message model. Home bubbles must keep their
  current behavior: no thinking dots, `display ?? content`, and confirm/cancel against
  `surfaceConversationId` (`:292,327`).
- Then delete `hooks/useAiStream.ts`, `hooks/useChat.ts`, the `"tool-searching"` sentinel and the
  two app-wide events. `react-markdown` can be removed once nothing imports it.

### 6. i18n

New keys in `en.json` and `fr.json`: `chat.stop`, `chat.retry`, `chat.regenerate`, `chat.copy`,
`chat.copied`, `chat.jumpToLatest`, `chat.preparingAction`, `chat.stopped`, `chat.genericError`,
`chat.actionFailed`, `chat.actionCancelled`, and the `chat.tool.*` summaries. They replace the
hardcoded strings at `useChat.ts:157,197,237,257,269`. Remove the unused `chat.title`,
`chat.description`, `chat.streamingLabel` and `chat.closeLabel` only if nothing still reads them.

Note: `"Action cancelled."` is also inferred from stored history by `inferChatActionOutcomes`,
which matches the server's fixed prefixes. Translating the in-session notice must not change the
server text the inference reads.

## Work breakdown

1. **Rust stream plumbing.** `ai/chat_stream.rs` (event types, `FenceGate`, unit tests).
   `stream_chat_response` takes a sink instead of `&AppHandle`. Keep exactly two
   `stream_chat_response(` calls and two `build_history_turns(&db_state, conv_id)` calls in
   `commands/chat.rs`; the guard at `backend.rs:1696-1713` still holds until Phase 3.
2. **Cancel.** `ChatRuns` state, `cancel_chat_turn`, `select!`, partial answer persistence.
3. **Retry and regenerate.** Investigate chat row deletes under sync first (see §2), then
   `delete_messages_after` with audit, then the two commands.
4. **Frontend transport.** `chatStream.ts`, `tauriChatTransport.ts`, `useAgentChat.ts`, Vitest
   for `toUiChunks` (every event, a tool turn, stop mid-text, a failure after text started).
5. **Components.** Add shared primitives, install AI Elements, restyle, Streamdown.
6. **Migrate surfaces.** `/ai/$agentId`, floating bar, Home chat path. Delete the old hook and
   events.
7. **i18n.** EN/FR keys, locale parity tests.
8. **Playwright.** New channel mock helper and spec updates (below).

## Tests

**Rust**
- `FenceGate`: every split position of both fence markers; plain text; fence after prose.
- One `Finished` per turn, including tool turns; `Failed` carries the `AppError` and no output.
- Cancel: token removed from `ChatRuns` in every exit path; partial text persisted.
- Regenerate: only rows after the last user `chat` row are removed; audit row written;
  sync captures the delete (or the fallback hides the superseded answer).

**Vitest**
- `toUiChunks` mapping table.
- `useAgentChat`: history mapping, conversation id tracking, error narrowing, confirm/cancel.
  Update `src/hooks/__tests__/useChat.test.tsx` (it mocks `listen`).

**Playwright**

`new Channel(cb)` registers `cb` through `__TAURI_INTERNALS__.transformCallback` and is sent to
Rust as the string `"__CHANNEL__:<id>"` (`node_modules/@tauri-apps/api/core.js:125,188-193`).
Add `apps/desktop/tests/support/chatChannel.ts` with an init-script fragment that, in the
`send_chat_message` / `retry_chat_turn` / `regenerate_chat_turn` mocks, parses the id from
`args.on_event` and calls `callbacks[id]({ index: i++, message: event })`, then
`{ index: i, end: true }`.

| Spec | Change |
|------|--------|
| `chat.spec.ts` | Replace `emitEvent("chat:response-chunk", …)` and `__MOCK_EMIT_CHUNK__` (`:95-114, 255-261`) with channel events. Keep the per-sentence announcement test (`:384-415`) and the log-scroll test (`:1304-1368`). |
| `chat-expense-query.spec.ts` | Replace the fence/`chat:tool-executing` timeline (`:63-86`) with `tool_started` / `tool_finished` / `step_started`. Assert the tool step text. |
| `chat-maintenance-query.spec.ts` | Same as above. |
| `home-routing.spec.ts` | Replace `__MOCK_EMIT_CHUNK__` and `__MOCK_LISTENER_COUNT__` (`:25-60, 285-321`). The leak test becomes "a finished turn leaves no live channel callback". |
| `home.spec.ts`, `accessibility.spec.ts`, `ai-navigation.spec.ts`, `auth.spec.ts`, `picker.spec.ts` | Use `transformCallback: () => 1` and do not stream: should stay green. Verify. |

New Playwright cases:
- Markdown renders mid-stream (a `**bold**` split across two deltas renders bold before `finished`).
- Scrolling up during a stream stops auto-scroll; the jump button returns to the bottom.
- Stop: `cancel_chat_turn` is called with the turn id; the partial answer stays; input re-enabled.
- Retry after a failed turn; Regenerate replaces the last answer.
- Copy writes the answer text to the clipboard.
- An action fence shows "Preparing…" and then the complete card, never raw JSON.

## Risks and open questions

| Risk | Mitigation |
|------|------------|
| Deleting synced `chat_messages` rows may not be supported by the sync engine | Investigate first; fall back to "append and hide superseded". |
| AI SDK v7 chunk names differ from the table | `toUiChunks` is the only place that knows them; its tests pin the mapping. |
| Streamdown's plugin pipeline does not accept `remark-gfm` options | Disable its strikethrough instead; a Playwright case asserts `~$430` is not struck. |
| Message Scroller is a package (`@shadcn/react`) rather than copy-in code | Either is fine; check its Base UI flavor and bundle size. |
| Home composer behavior regresses | Home keeps its own message model; only the transport changes. Existing `home*.spec.ts` must stay green. |

## Done when

- All gates in the [README](README.md#quality-gates-for-every-phase) pass, with no warnings.
- `useAiStream.ts`, `useChat.ts`, `chat:response-chunk` and `chat:tool-executing` no longer exist.
- No hardcoded English remains in chat code.
- Manual check in `pnpm desktop:tauri dev` against both hosted and BYO Bedrock: stream, stop,
  retry, regenerate, copy, tool step, action card, attachment, household view, French locale.

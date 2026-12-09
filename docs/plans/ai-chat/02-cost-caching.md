# Phase 2: Cost — prompt caching and history limits

**Goal:** stop paying full price for the same prompt on every turn, without changing the model
(`us.anthropic.claude-sonnet-4-6`) or the quota model.

**Ships in:** one Lambda deploy, then one desktop release. Independent of Phase 1; both edit
`ai/chat.rs` and `commands/chat.rs`, so merge one before starting the other's Rust work.

## Why it matters

Every chat call today sends the full instructions, tool and action documentation and the user's
financial summary as one system string (`ai/chat.rs:427-477`), plus the whole conversation
(`commands/chat.rs:88-99`). A tool turn sends all of it twice. Nothing is cached:
`toConverseSystem` builds a single text block (`apps/api-bedrock/src/lib/bedrock-client.ts:73-79`).

Sonnet 4.6 on the `us.` profile, per 1M input tokens:

| | Price | vs normal input |
|---|---|---|
| Normal input | $3.30 | 1× |
| Cache write, 5 min | $4.125 | 1.25× |
| Cache write, 1 hour | $6.60 | 2× |
| Cache read | $0.33 | 0.1× |

Caching needs at least **1,024 tokens** before a checkpoint, allows **4 checkpoints** per request,
and requires **1-hour checkpoints to come before 5-minute ones**. Checkpoints apply in the order
tools → system → messages.

## What changes

1. The prompt is split into a **stable part** (instructions, tool and action docs — identical for
   every user of an agent) and a **volatile part** (today's date, household scope, the user's
   data).
2. The Lambda places cache checkpoints: 1 hour after the stable part, 5 minutes after the
   volatile part, 5 minutes after the last message.
3. The BYO Bedrock path does the same in the user's own AWS account.
4. Chat history is capped so very long conversations cannot grow without limit.
5. Cache read/write token counts are recorded, so the savings can be measured.
6. The Lambda stops the Bedrock call when the desktop disconnects (pairs with Phase 1's Stop).

## Out of scope

- A second, cheaper model; switching to Sonnet 5.5; summarizing old turns.
  See [Deferred](README.md#deferred-until-new-model-access) and the
  [appendix](#appendix-adding-a-second-model-later).
- The `global.` inference profile. It is 10% cheaper but may route outside the US, and the
  privacy copy says requests go "to Amazon Bedrock in the United States"
  (`apps/desktop/src/locales/en.json:1033`).
- Any token-based quota, token preflight or `CountTokens` (AD-5, AD-8).
- Caching for `statement_import`, `project_advice` and `trends_insight`. They are single calls,
  so a cache write would cost 25–100% more and never be read.

## Design

### 1. Prompt structure (desktop)

```
system[0]  STABLE    role, guidelines, ## Tools, ## Actions, data model      ← cache 1h
system[1]  VOLATILE  household SCOPE (if any), "Today's date is …", data     ← cache 5m
messages   history … newest user turn                                        ← cache 5m on last message
```

- The stable block must contain **nothing user-specific**: no date, no locale, no names, no
  figures. Caches are matched on exact prefix within the AWS account, so the stable block of one
  agent is shared by **every** hosted user of that agent. No user data is shared, because nothing
  user-specific is in it.
- `build_system_prompt` (`ai/chat.rs:77-98`) returns `PromptParts { stable, volatile }`.
  The agent `prompt` function pointer in `AgentSpec` (`ai/agents.rs:55`) changes signature to
  match.
- **Today's date moves out of "Guidelines"** (`ai/chat.rs:432, 458`) into the volatile block. The
  stable block says "Today's date is given in the data section."
- **Household scope moves after the stable block.** Today it is prepended on purpose
  (`ai/chat.rs:34-40`: "the first thing the model reads has to be which ledger this is"). It becomes
  the first line of the volatile block, and the stable block gets one sentence: "If the data
  section starts with a SCOPE line, every figure in it belongs to that scope." Update
  `ai/tests_household.rs`, and re-check household answers manually. This is the main
  prompt-behavior risk of the phase.
- Measure the stable block of each agent. The budget helper's block (tools + actions + examples)
  is well above 1,024 tokens. The car agent's block may be close; if it is under the minimum, the
  checkpoint is simply not used (verify Bedrock ignores it rather than failing). There is no
  `CountTokens`, so measure through the returned `cache_write_input_tokens`.

### 2. Port type (desktop)

```rust
// ai/backend.rs
pub struct AiSystemBlock { pub text: String, pub cache: bool }
pub struct AiRequest {
    pub operation: AiOperation,
    pub system: Vec<AiSystemBlock>,   // was String
    pub turns: Vec<AiTurn>,
    pub attachment: Option<AiAttachment>,
}
impl AiSystemBlock { pub fn plain(text: impl Into<String>) -> Vec<Self> { … } }
```

- The other three surfaces (`cc_parser.rs:373`, `project_advice.rs:299`,
  `trends_insight.rs:157`) and `home_surface.rs:406` use `AiSystemBlock::plain`; nothing else
  changes for them.
- The OpenAI BYO path joins blocks with a blank line. OpenAI caches long prefixes automatically,
  so the stable-first order helps there too.

### 3. Wire contract (`packages/shared/src/types/cloud-ai.ts`)

```ts
export interface CloudAiSystemBlock {
  readonly type: "text";
  readonly text: string;
  /** Cache the prompt up to and including this block. The server picks the lifetime. */
  readonly cache?: true;
}

export interface CloudAiInvokeRequest {
  readonly operation: CloudAiOperation;
  /** A plain string, or blocks. Blocks with `cache` are accepted for `chat` only. */
  readonly system: string | readonly CloudAiSystemBlock[];
  readonly messages: readonly CloudAiMessage[];
  readonly client_request_id: string;
}

export interface CloudAiEndFrame {
  readonly type: "end";
  readonly stop_reason: CloudAiStopReason;
  readonly input_tokens: number;
  readonly output_tokens: number;
  readonly cache_read_input_tokens: number;
  readonly cache_write_input_tokens: number;
}
```

- The request still has exactly four top-level fields, so `REQUEST_FIELDS` and the four-key tests
  stay. Only the type of `system` widens.
- **The server owns lifetimes:** the first `cache` block gets 1 hour, the second gets 5 minutes, and
  a third is a `validation` error. The server adds a 5-minute checkpoint after the last message for
  `chat` on its own. Total: at most 3 checkpoints now, which leaves one for tools in
  [Phase 3](03-native-tools.md).
- `cache` on a non-chat operation is a `validation` error. That is caught before quota is
  reserved (AD-8 order), so it is never charged.
- **Compatibility:**
  - Old desktops send a string, and the server handles it exactly as today.
  - New `end` fields are safe for old desktops: `WireFrame::End`
    (`ai/hosted_bedrock.rs:160-178`) has no `deny_unknown_fields`.
  - **The desktop must not send blocks until this Lambda is deployed.** An older Lambda answers
    `validation`, which never falls back.
- The desktop sends the block form only when at least one block has `cache`. Other operations stay
  byte-identical on the wire.
- Record this as an amendment to AD-8 (the closed request schema) in `docs/project-context.md`,
  in the hosted AI service section. The architecture spine itself was removed in `ff89d18`.

### 4. Lambda (`apps/api-bedrock`)

**`src/lib/validation.ts`**
- `system`: a string as today, or an array of 1–3 blocks, each with closed fields
  `["type","text","cache"]`, `type === "text"`, a non-empty `text`, and `cache` absent or `true`.
  At most two `cache` blocks, and only for `chat`.
- `PreparedInvokeRequest.system` becomes `readonly PreparedSystemBlock[]` with
  `{ text; cacheTtl?: "1h" | "5m" }`. A string becomes one uncached block.
- The serialized-bytes ceiling (`:550-560`) is unchanged.

**`src/lib/bedrock-client.ts`**
- `toConverseSystem` emits `{ text }`, then `{ cachePoint: { type: "default", ttl } }` after each
  cached block. Bedrock rejects an empty system block, so keep the empty-string rule (`:76-78`).
- `toConverseMessages` appends `{ cachePoint: { type: "default" } }` to the last message's
  content when `operation === "chat"` and the prompt cache is enabled. `ConverseStreamArgs` gains
  `operation` (or `cacheMessages: boolean`).
- `normalizeConverseStream` usage event adds `cacheReadInputTokens` and `cacheWriteInputTokens`
  from `metadata.usage` (`:212-220`), through `finiteOrZero`.
- The installed `@aws-sdk/client-bedrock-runtime@3.1184.0` already has `CachePointBlock` with `ttl`
  and the cache usage fields.

**`src/handlers/invoke.ts`**
- Records the two new counts from the usage event, writes them in the `end` frame (`:402-407`) and
  in the `invoke_completed` log (`:409-420`). AD-11 allows token usage in logs.

**`src/lib/quota.ts`**
- `finalizeQuotaUnit` (`:264-311`) adds `ADD #cache_read_input_tokens :r, #cache_write_input_tokens :w`.
  These are observability counters only, never a gate (AD-5). No IAM change: the role already has
  `UpdateItem`/`TransactWriteItems`.

**Kill switch**
- New template parameter `PromptCacheEnabled` (`AllowedValues: ["true","false"]`, default `"true"`)
  → env `PROMPT_CACHE_ENABLED`. When `"false"` the server accepts `cache` flags but places no
  checkpoints.
- Turning it off needs a deploy, but no desktop release. Update `template-scaffold.test.ts:393-405`
  (it pins the exact env keys).

**Stop on disconnect**
- When the desktop drops the stream (Phase 1 Stop), the Lambda keeps generating today.
- Investigate whether the API Gateway REST response stream (`ResponseTransferMode: RESPONSE_STREAM`,
  `template.yaml:419,427`) reports a closed client to the handler (a `close`/`error` event on
  `responseStream` in `src/functions/api.ts:215`, or a failed write).
- If it does, call the existing `AbortController` (`invoke.ts:317-323`). The call is already
  committed and charged (AD-7), so the unit is **not** refunded; this only stops paying for output
  nobody reads. `finally` must still finalize.
- If it does not, record that and drop this item.

### 5. BYO Bedrock path (desktop)

- `invoke_byo_bedrock` and `byo_bedrock_stream` (`ai/backend.rs:443-538`) build
  `SystemContentBlock::Text` + `SystemContentBlock::CachePoint(CachePointBlock { type: Default,
  ttl })` and a `ContentBlock::CachePoint` on the last message, for chat only, using the same
  rules as the server.
- The Rust SDK 1.158 has `SystemContentBlock::CachePoint`, `ContentBlock::CachePoint`,
  `Tool::CachePoint` and `CachePointBlock.ttl` (`CacheTtl`).
- The model constant `BEDROCK_MODEL_ID` and its test (`backend.rs:25, 643-648`) are unchanged.

### 6. History cap (desktop)

- `build_history_turns` (`commands/chat.rs:88-99`) keeps at most `MAX_CHAT_HISTORY_TURNS = 24`
  turns after `alternating_turns`.
- When it overflows, it drops the oldest turns **in steps of 8**, so the kept prefix (and its message
  cache) stays the same for several turns instead of shifting every turn.
- It also enforces a history byte budget, for example 256 KiB of text, well under the 1 MiB
  `chat` ceiling (`validation.ts:39`). A `payload_too_large` is a no-fallback failure, so the cap
  must hold first.
- The kept history must still start with a user turn.
- When turns were dropped, the volatile block adds one line: "Only the most recent part of this
  conversation is included."
- The Home path keeps its own `MAX_HISTORY_TURNS = 6` (`ai/home_surface.rs:28`).

## Work breakdown

1. **Shared contract.** `CloudAiSystemBlock`, widened `system`, new `end` fields. Update
   `cloud-ai.test.ts` and `apps/api-bedrock/src/cloud-ai-contract.test.ts`.
2. **Lambda.** Validation, system/message checkpoints, usage fields, `end` frame, log, finalize
   counters, kill switch, disconnect investigation. CI deploy. Check `invoke_completed` logs show
   `cache_write_input_tokens > 0` on a first chat call and `cache_read_input_tokens > 0` on the
   second call of a tool turn.
3. **Desktop port.** `AiSystemBlock`, every `AiRequest` construction site, hosted `wire_body`
   (`hosted_bedrock.rs:198-243`) sends blocks for chat, `WireFrame::End` reads the optional new
   fields (`#[serde(default)]`), BYO checkpoints.
4. **Prompt split.** `PromptParts`, the date move, the household move, the `AgentSpec.prompt`
   signature, tests.
5. **History cap.**
6. **Docs.** `docs/project-context.md` (AD-8 amendment, cache policy) and
   `docs/runbooks/hosted-ai-rollout.md`: a Logs Insights query for hit rate, plus the kill switch.
   `rollout-runbook.test.ts` pins runbook text; update it with the runbook.

## Tests

**`apps/api-bedrock`**
- `lib/validation.test.ts`: string and block `system`; unknown block fields; three `cache` blocks;
  `cache` on a non-chat operation; empty text.
- `lib/bedrock-client.test.ts`: 1h then 5m checkpoint order; message checkpoint only for chat; no
  checkpoints when disabled; usage mapping (`:185-199, 233-245`); exact `inferenceConfig`
  unchanged (`:372-401`); still exactly one Bedrock call per request (`:432-454`).
- `handlers/invoke.test.ts`: `end` frame `toEqual` (`:909-914`), `invoke_completed` keys
  (`:1055-1081`), finalize values (`:862-935`).
- `lib/quota.test.ts`: finalize adds the two counters (`:265-291`) and still never touches
  `charged_count` (`:293-322`).
- `template-scaffold.test.ts`: the new env key and parameter.

**Desktop Rust**
- `hosted_bedrock.rs`: `a_chat_body_matches_the_closed_wire_contract` (`:834-843`) gains the
  block form; the four-field test (`:846-857`) still passes; non-chat bodies keep a string
  `system`; `frames_parse_into_the_closed_union` (`:1048-1072`) accepts an `end` frame with and
  without the cache fields.
- `hosted_e2e.rs`: frame strings (`:266-272, 443-446, 641-644`) gain the new fields in one case
  and keep the old shape in another.
- `backend.rs`: BYO request builder places checkpoints for chat only.
- `ai/chat.rs`: the stable block contains no date, no household text and no context marker, for
  every chat agent (a test that renders each agent with two different dates and datasets and
  asserts the stable block is byte-identical).
- `commands/chat.rs`: history cap in steps of 8, starts with a user turn, byte budget.
- `ai/tests_household.rs`: the scope line is the first line of the volatile block.

**Optional: shared fixtures.** Add `packages/shared/src/types/cloud-ai.fixtures.json`, read by
both `cloud-ai.test.ts` and a Rust test, following the existing `account`, `household` and
`billing` fixtures. This would have caught contract drift between the two sides.

## Rollout

1. Merge and deploy the Lambda through CI.
2. Confirm in logs that old desktops still work (string `system`) and that the new counters are
   zero for them.
3. Release the desktop.
4. After a week, compare `input_tokens` against `cache_read_input_tokens` per call in Logs
   Insights. With caching, `input_tokens` counts only uncached input.
5. If cache writes outweigh reads (for example, very few repeat turns), set `PromptCacheEnabled` to
   `false`, or drop the 1-hour lifetime to 5 minutes.

## Risks and open questions

| Risk | Mitigation |
|------|------------|
| Moving the household scope after the instructions changes answers in household view | Explicit stable-block sentence; household tests; manual check. |
| Cross-region inference spreads requests over regions, so fewer cache hits | Measure; still a win on tool turns (same call chain, seconds apart). |
| 1-hour writes cost 2× and may go unread with few users | Kill switch; measured via counters; can drop to 5 minutes. |
| An older Lambda receives block `system` | Strict release order: Lambda first. |

## Done when

- All [quality gates](README.md#quality-gates-for-every-phase) pass.
- Hosted and BYO chat calls show cache reads on the second call of a tool turn and on a quick
  follow-up question.
- The runbook explains how to read the hit rate and how to turn caching off.

## Appendix: adding a second model later

Not part of this phase. This is the checklist for when AWS grants quota for another model, for
example Haiku for titles and summaries:

1. **Template.** Add new parameters `Bedrock<Name>ModelId`, `Bedrock<Name>InferenceProfileArn` and
   `Bedrock<Name>FoundationModelArnPattern`, each pinned to a single value. Add the new resources
   to the **existing** `hosted-ai-bedrock` IAM statement: `template-scaffold.test.ts:657-681`
   pins one statement. Add a new env var and an output echo.
2. **Code.** `modelId()` becomes a per-operation lookup, with `operation` passed into
   `ConverseStreamArgs`. This needs a new operation name; note that `validation.test.ts:126-132`
   uses `"summarize"` as its example of a rejected operation.
3. **CI.** `.github/workflows/api-bedrock-ci.yml` needs:
   - a second approved id and pattern;
   - a second profile ARN secret;
   - `validate-inference-profile.sh` run once per model;
   - three more parameter overrides;
   - `assert-deployed-model-grant.sh` extended to check the second model.

   `deploy-pipeline.test.ts:683-693` forbids `service-quotas` in the workflow.
4. **Bootstrap.** Add a second `ApprovedBedrock<Name>ModelId` and a `GetInferenceProfile` grant in
   `infra/bootstrap/github-oidc-deploy.yaml`. Deploy it by hand **before** the application stack.
5. **Tests.** Generalize `model-identity.test.ts` to a list of approved identities. Also update
   `oidc-bootstrap.test.ts`, `deploy-pipeline.test.ts`, `deploy-scripts.test.ts` and
   `rollout-runbook.test.ts`.
6. **Docs.** Update `docs/project-context.md:74-78` and runbook §0.1–0.4, including the per-model
   quota check that blocked Sonnet 5.5. A different model counts as an architecture amendment
   (Amendment 2026-08-27).
7. **Desktop.** Add the new `AiOperation` to every exhaustive `match` in `backend.rs`, and decide
   which model BYO uses for it.

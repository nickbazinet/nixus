# AI chat improvement plan

Four phases that make the AI chat feel smooth, use tools properly, remember things across
conversations, and cost less to run. Each phase has its own file and can be built, reviewed and
released on its own.

| # | Plan | Goal | Depends on | Touches | Size |
|---|------|------|------------|---------|------|
| 1 | [Chat UX foundation](01-chat-ux.md) | Streaming that does not jump, a scroll that does not fight the user, stop / retry / regenerate / copy, visible tool steps | — | Desktop (React + Rust) | L |
| 2 | [Cost: prompt caching](02-cost-caching.md) | Cache the stable part of every prompt, cap history, measure cache hits | — (can run in parallel with 1) | Lambda, shared contract, desktop Rust | M |
| 3 | [Native tool use](03-native-tools.md) | Replace the text "fence" protocol with Bedrock's real tool calling, allow several lookups per answer, turn action cards into approval-gated tools | 1, 2 | Lambda, shared contract, desktop (React + Rust) | L |
| 4 | [Memory across conversations](04-memory.md) | Memory managed by the assistants: notes shared by all assistants plus notes kept per agent, and search of that agent's past conversations | 3 | Desktop (React + Rust, SQLite, sync registry) | M |

## Decisions already made

| Decision | Choice | Where it matters |
|----------|--------|------------------|
| Model | Stay on `us.anthropic.claude-sonnet-4-6` for every phase. No second model, no 5.5 models until AWS grants quota. | All phases. Model-dependent ideas are parked in [Deferred](#deferred-until-new-model-access). |
| Libraries | Vercel AI SDK `useChat` (state machine + message parts), shadcn AI Elements on Base UI (components we own), Streamdown (streaming markdown). The AI loop stays in Rust. | Phase 1 onward |
| Hosted quota with several lookups | Keep counting **one unit per model call**. Cap model calls per visible answer at **4**. | Phase 3 |
| Memory | Available to **everyone** (not plan-gated). Two scopes: shared by all assistants, and per agent. The assistant decides where each note goes; users don't manage memory. | Phase 4 |
| Plan location | `docs/plans/ai-chat/` (tracked). | — |

## Release order across the system

Phases 2 and 3 change the closed hosted-AI wire contract (`packages/shared/src/types/cloud-ai.ts`).
For both, **the Lambda must be deployed before the desktop release that uses the new fields**:
an older Lambda rejects unknown fields with `validation`, which never falls back
(`apps/desktop/src-tauri/src/ai/backend.rs:174-188`). The Lambda keeps accepting the old request
shape forever, so older desktops keep working.

```
Phase 1 desktop ─┐
Phase 2 Lambda ──┼─> Phase 2 desktop ─> Phase 3 Lambda ─> Phase 3 desktop ─> Phase 4 desktop
```

## Rules every phase must respect

These come from `docs/project-context.md` and the source guards in the code. Each plan lists the
specific ones it touches.

- All four AI surfaces go through the single `ai/backend.rs` port; hosted is preferred over BYO;
  each model call is routed independently (AD-9).
- Quota is per request; no `CountTokens`, no input-token ceiling, no token preflight (AD-5, AD-8).
- `messageStart` is the commit point: before it, failures are refunded; after it, they are charged
  and never retried (AD-7).
- Never log prompts, messages, content blocks, model output or file names (AD-11). Tool inputs,
  tool results and memories count as content.
- The desktop owns prompts, tools and parsing; the server owns model, limits and quota.
- AI reads the active dataset only; household view never reaches another member's personal ledger.
- Every user-visible string goes through i18next, in English and French.
- Every create/update/delete writes an audit log entry; SQL lives in `db/` only.
- Zero TypeScript and Rust warnings; `rename_all = "snake_case"` on every Tauri command.

## Quality gates for every phase

From the `dev-standards` skill and `AGENTS.md`:

```bash
pnpm --filter @nixus/desktop exec tsc --noEmit
pnpm --filter @nixus/desktop test
pnpm --filter @nixus/desktop exec playwright test        # run the manual desktop-e2e workflow before release
(cd apps/desktop/src-tauri && cargo check && cargo test)
# phases 2-3 (hosted contract and Lambda)
pnpm --filter @nixus/shared typecheck
pnpm --filter @nixus/shared test
pnpm --filter @nixus/api-bedrock lint
pnpm --filter @nixus/api-bedrock typecheck
pnpm --filter @nixus/api-bedrock test
pnpm --filter @nixus/api-bedrock sam:validate
```

- Commits are signed off (`git commit -s`).
- A desktop release bumps the version in the three files (use the `version-bump` skill).
- The Lambda deploys only through `.github/workflows/api-bedrock-ci.yml`; never deploy it locally.

## Deferred until new model access

None of these are in the four phases. Each needs a second model id, which means new template
parameters, IAM grants, CI checks, an architecture amendment and an approved Bedrock quota
(see the "second model" checklist in [02-cost-caching.md](02-cost-caching.md#appendix-adding-a-second-model-later)).

- Move chat to Sonnet 5.5 (cheaper and stronger than 4.6 once quota exists).
- Use a small model (Haiku 5.5) for conversation titles and summaries.
- Rolling summary of long conversations instead of dropping old turns (Phase 2 caps history).
- Background memory extraction after a conversation ends (Phase 4 relies on the model saving
  memories during the conversation).
- Routing simple questions to a small model.

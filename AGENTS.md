# Nixus — agent instructions

Local-first personal finance and car-upkeep desktop app (Tauri + React + Rust), with optional AWS-backed cloud services. pnpm monorepo.

## Read first

- [`docs/project-context.md`](docs/project-context.md) — critical rules for AI agents and human contributors (IPC conventions, money handling, testing rules, version bumps).
- [`docs/guidelines/warnings.md`](docs/guidelines/warnings.md) — resolve all TypeScript and Rust compilation warnings before finishing.
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — setup, tests, architecture, project structure.

## Commits

Sign off every commit (`git commit -s`). The DCO check in CI fails pull requests with unsigned commits. See `CONTRIBUTING.md`.

## Layout

- `apps/desktop` — Tauri desktop app (`src/` React frontend, `src-tauri/` Rust backend)
- `apps/web` — marketing site
- `apps/account`, `apps/api-account`, `apps/api-billing`, `apps/api-bedrock`, `apps/api-household` — hosted services
- `packages/shared` — shared UI and tokens
- `infra/`, `scripts/` — deploy bootstrap, sync verification and release tooling

## Common commands

Run from the repo root.

```bash
pnpm install
pnpm desktop:tauri dev                              # full desktop app
pnpm desktop:dev                                    # frontend only
pnpm --filter @nixus/desktop exec tsc --noEmit      # typecheck desktop
pnpm --filter @nixus/desktop test                   # Vitest
pnpm --filter @nixus/desktop exec playwright test   # E2E
(cd apps/desktop/src-tauri && cargo check)          # Rust
```

Hosted services (`apps/api-*`, `apps/account`) use `pnpm --filter <package> exec vitest run`.

## Skills

Project skills live in `.agents/skills/`:

- `dev-standards` — quality gates; run before starting any feature, bugfix or refactor.
- `version-bump` — bump the app version across every required file.
- `subscription-feature-gate` — put a feature behind a paid plan (Classic or Advance) end to end: capability, Stripe, existing subscribers, desktop gate, Rust check, account and marketing sites.
- `bmad-*` — [BMAD-METHOD](https://github.com/bmad-code-org/BMAD-METHOD) planning and build workflows. They read configuration from `_bmad/` and write output to `_bmad-output/`, which is local only and not tracked. Run `bmad-help` to see what is available.

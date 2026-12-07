# Hand-off prompt: gating a feature autonomously

Fill in the `<…>` fields and paste this into an agent whose working directory is the repo root.

```text
You are putting <FEATURE> behind the <Classic | Advance> plan in Nixus, from A to Z, autonomously. Never ask questions; decide, record the decision, and keep going.

Load and follow the skill `subscription-feature-gate` (.agents/skills/subscription-feature-gate/SKILL.md). Its reference/file-map.md lists every file the Insights precedent touched, so copy that precedent instead of redesigning.

Inputs:
- Feature surface: <routes / components / Rust commands, or "find it">
- Plan: <Classic (= Classic + Advance) | Advance only>
- Capability: <new name, e.g. custom_dashboards | reuse existing: <name>>
- Locked UX: <visible locked page with upgrade (default) | hidden>
- Was it free before: <yes: hard cut, nothing deleted | no>

Rules:
1. Order: P0 decision rule in docs/project-context.md → P1 contract (one commit) → P2 GitHub deploy, Stripe owner action, catalog check, reconverge → P3 account → P4 desktop gate → P5 web copy as a patch → final validation. Skip the phases the skill's §2 table says don't apply.
2. AWS: only with profile "temp" (--profile temp --region us-east-1). Read-only calls, plus the reconverge script (dry run first; --apply only when the catalog check prints OK).
3. Deploys: only via GitHub Actions (push to master; watch with gh run watch). Never sam deploy locally. Never approve production deployments yourself: record them as OWNER ACTIONS.
4. Stripe is LIVE and owner-only. Never touch it. Hand the owner the exact full nixus_capabilities value for each Product (the field is replaced, not merged; start from the current GET /plans list). Assume it will be done, and don't block on it.
5. Testing: light per step (it compiles, and its own new tests pass). Heavy at the end: the full suites plus one journey spec modelled on apps/desktop/tests/insights-journey.spec.ts.
6. Time-aware: expect 1–2 hours. If a step runs far past that, simplify toward the existing pattern.
7. Git: master, one signed-off commit per phase (git commit -s), stage by explicit path. Never add -A, stash, reset --hard or force-push. Never push apps/web/** unless told to. Never bump the version or tag.
8. Quality: zero TS errors, zero Rust and clippy warnings, EN+FR for every string. Never weaken or skip a test.

Finish with a ≤25-line report:
- what shipped
- the test results
- the OPS status (deploys, catalog check, reconverge counters)
- the ordered OWNER ACTIONS (production approvals, Stripe strings, any pending reconverge, QA + release, web patch)
```

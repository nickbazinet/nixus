import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

/* The desktop Playwright suite is slow, so it left the commit/PR pipeline (desktop-ci.yml) for a
 * manual workflow of its own (desktop-e2e.yml). Two things must stay true, and neither is
 * reachable from any other test: CI must not quietly grow the suite back, and the manual workflow
 * must not quietly gain a push, pull_request or schedule trigger.
 *
 * Resolved from the Vitest root (`apps/desktop`), as in billing.test.ts, not from
 * `import.meta.url`, which is not a file URL under the jsdom transform. */
const WORKFLOWS_DIR = resolve(process.cwd(), "../../.github/workflows");

/** The workflow without its comment lines, which deliberately NAME what they replaced. */
function directives(name: string): string {
  return readFileSync(`${WORKFLOWS_DIR}/${name}`, "utf8")
    .split("\n")
    .filter((line) => !line.trimStart().startsWith("#"))
    .join("\n");
}

describe("desktop-ci.yml (the commit/PR pipeline)", () => {
  const ci = directives("desktop-ci.yml");

  it("no longer runs Playwright or installs a browser", () => {
    expect(ci).not.toMatch(/playwright/i);
    expect(ci).not.toContain("test:e2e");
  });

  it("declares no e2e job, and nothing depends on one", () => {
    expect(ci).not.toMatch(/^ {2}e2e:/m);
    expect(ci).not.toMatch(/needs:.*\be2e\b/);
    expect(ci).not.toContain("needs.e2e");
  });
});

describe("desktop-e2e.yml (the manual Playwright workflow)", () => {
  const e2e = directives("desktop-e2e.yml");

  it("is triggered by workflow_dispatch and nothing else", () => {
    const onBlock = e2e.slice(e2e.indexOf("\non:"), e2e.indexOf("\nconcurrency:"));
    expect(onBlock).toContain("workflow_dispatch:");
    for (const trigger of ["push", "pull_request", "schedule", "workflow_run", "workflow_call"]) {
      expect(onBlock, trigger).not.toMatch(new RegExp(`^\\s+${trigger}:`, "m"));
    }
  });

  it("is read-only and never cancels a run", () => {
    expect(e2e).toMatch(/^permissions:\n {2}contents: read$/m);
    expect(e2e).toMatch(/cancel-in-progress: false/);
    expect(e2e).toMatch(/group: desktop-e2e-/);
  });

  it("runs the whole suite on the pinned Linux runner, and keeps the failure report", () => {
    expect(e2e).toContain("runs-on: ubuntu-24.04");
    expect(e2e).toContain("node-version: 26");
    expect(e2e).toContain("playwright install --with-deps chromium");
    expect(e2e).toContain("pnpm --filter @nixus/desktop test:e2e");
    expect(e2e).toContain("path: apps/desktop/playwright-report/");
  });
});

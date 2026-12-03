import { defineConfig } from '@playwright/test';

export default defineConfig({
  testDir: './tests',
  // Two workers against the ONE dev server, on CI as well. The suite is ~1,000 tests and takes
  // ~15 minutes that way against the job's 40-minute budget; one worker doubles it, which leaves
  // the gate with no headroom at all. The specs do not share state — each gets its own page with
  // its own mocked IPC — so what two workers actually share is CPU, and that is what `retries`
  // below is for.
  workers: 2,
  // ONE retry on CI only, and deliberately not a way to live with a broken test: every failure
  // this job has reported has been fixed at its cause (a stale expectation, a focus pressed before
  // the shell existed, a toast over the control the next click wanted, a submit fired before the
  // form's own fields had landed). What is left is the GitHub runner's four shared vCPUs: a spec
  // that passes alone, at ten times CPU throttling and under a loaded machine can still lose a
  // five-second wait there, and a green suite re-run on one such wait is worth more than a red
  // gate nobody trusts. A test that fails BOTH attempts is a real failure and still fails the job;
  // locally there is no retry at all, so a flake introduced here is visible where it is written.
  retries: process.env.CI ? 1 : 0,
  webServer: {
    command: 'pnpm run dev',
    port: 1420,
    reuseExistingServer: !process.env.CI,
  },
  use: {
    baseURL: 'http://localhost:1420',
  },
});

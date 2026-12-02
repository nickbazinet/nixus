import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { dispatch } from "./functions/api.ts";
import { setDocumentClientForTesting } from "./lib/table.ts";
import { FakeDynamo } from "./lib/testing/fake-dynamo.ts";
import {
  HOUSEHOLD_ID,
  SUB_A,
  SUB_B,
  apiEvent,
  clearHouseholdEnvironment,
  installHouseholdEnvironment,
  memberRecord,
  membershipRecord,
  metaRecord,
} from "./lib/testing/fixtures.ts";

/*
 * NFR-5 and HD-12's gate: only `sub`, route, status, latency and error code reach
 * a log line, plus the opaque household id. An email address, a display name, a
 * household name or an object key must not be able to get there at all.
 *
 * Driven through the REAL dispatcher over a household whose every human-readable
 * value is a distinctive string, so a substring search over the captured console
 * output is conclusive. The RESPONSE body legitimately carries the household name
 * and the display names - that is the point of `GET /me` - so the bodies are
 * searched only where a value could not legitimately appear.
 */

const DISTINCTIVE = {
  householdName: "Zyxwvut Manor",
  displayNameA: "Qqwerpy",
  displayNameB: "Blorptash",
} as const;

let dynamo: FakeDynamo;
let captured: string[];

beforeEach(() => {
  installHouseholdEnvironment();
  dynamo = new FakeDynamo();
  setDocumentClientForTesting(dynamo.asDocumentClient());

  captured = [];
  const capture = (...args: unknown[]) => {
    captured.push(args.map((arg) => String(arg)).join(" "));
  };
  vi.spyOn(console, "log").mockImplementation(capture);
  vi.spyOn(console, "error").mockImplementation(capture);
});

afterEach(() => {
  setDocumentClientForTesting(undefined);
  clearHouseholdEnvironment();
  vi.restoreAllMocks();
});

function seedHousehold(): void {
  dynamo
    .seed(membershipRecord({ sub: SUB_A }))
    .seed(metaRecord({ name: DISTINCTIVE.householdName }))
    .seed(
      memberRecord({ memberSub: SUB_A, displayName: DISTINCTIVE.displayNameA }),
    )
    .seed(
      memberRecord({
        memberSub: SUB_B,
        displayName: DISTINCTIVE.displayNameB,
        joinedAt: "2026-12-02T09:00:00.000Z",
      }),
    );
}

async function run(args: {
  readonly route?: string;
  readonly method?: string;
  readonly sub?: string;
  readonly rawBody?: string;
}): Promise<string> {
  const response = await dispatch(
    apiEvent({
      route: args.route ?? "/me",
      method: args.method ?? "GET",
      ...(args.sub === undefined ? {} : { sub: args.sub }),
      ...(args.rawBody === undefined ? {} : { rawBody: args.rawBody }),
    }),
  );
  return response.body as string;
}

function assertNothingReadableLeaked(): void {
  const haystack = captured.join("\n");

  for (const [name, value] of Object.entries(DISTINCTIVE)) {
    expect(haystack, `${name} leaked into a log line`).not.toContain(value);
  }
  // Nor a composed key, which HD-12 forbids beyond the `hid` itself.
  expect(haystack).not.toContain("HOUSEHOLD#");
  expect(haystack).not.toContain("MEMBER#");
  expect(haystack).not.toContain("USER#");
  expect(haystack).not.toContain("MEMBERSHIP");
}

describe("a successful membership read logs nothing readable", () => {
  it("logs only the allow-listed fields", async () => {
    seedHousehold();

    const body = await run({ sub: SUB_A });

    // The response is allowed to carry them; the log is not.
    expect(body).toContain(DISTINCTIVE.householdName);
    expect(body).toContain(DISTINCTIVE.displayNameB);
    assertNothingReadableLeaked();

    expect(captured).toHaveLength(1);
    const line = JSON.parse(captured[0] as string) as Record<string, unknown>;
    expect(Object.keys(line).sort()).toEqual([
      "error_code",
      "event",
      "latency_ms",
      "method",
      "request_id",
      "route",
      "status",
      "sub",
    ]);
    expect(line.sub).toBe(SUB_A);
    expect(line.route).toBe("/me");
    expect(line.status).toBe(200);
    expect(line.error_code).toBeNull();
    expect(typeof line.latency_ms).toBe("number");
  });

  /* HD-12 permits the `hid`, but a request line is emitted on every call - so it
   * is carried by the anomaly line only, never by the line that says who read
   * their own membership. */
  it("logs neither the household name nor the household id", async () => {
    seedHousehold();
    await run({ sub: SUB_A });

    const line = captured[0] as string;
    expect(line).not.toContain(DISTINCTIVE.householdName);
    expect(line).not.toContain(HOUSEHOLD_ID);
  });
});

describe("a refusal echoes nothing it was given", () => {
  it("logs no subject at all for a rejected identity", async () => {
    const body = await run({ sub: "zyxwvut-not-a-uuid" });

    expect(JSON.parse(body)).not.toHaveProperty("error");
    const line = JSON.parse(captured[0] as string) as Record<string, unknown>;
    expect(line.sub).toBeNull();
    expect(line.status).toBe(401);
    expect(JSON.stringify(line)).not.toContain("zyxwvut");
    expect(body).not.toContain("zyxwvut");
  });

  it("refuses an oversize body without echoing a byte of it", async () => {
    const body = await run({ sub: SUB_A, rawBody: "Q".repeat(8192) });

    expect(body).not.toContain("QQQQ");
    expect(captured.join("\n")).not.toContain("QQQQ");
  });

  it("logs the error code of a stated refusal and nothing else about it", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord({ name: DISTINCTIVE.householdName }))
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: DISTINCTIVE.displayNameA,
          status: "removed",
          removedAt: "2026-12-05T09:00:00.000Z",
          removalReason: "lapsed",
        }),
      );

    await run({ sub: SUB_A });

    const line = JSON.parse(
      captured[captured.length - 1] as string,
    ) as Record<string, unknown>;
    expect(line.error_code).toBe("not_member");
    expect(line.status).toBe(403);
    assertNothingReadableLeaked();
  });

  /* An exception message can carry an email address, a household name, or a
   * composed key, so only the error's class name is recorded. */
  it("logs an unhandled storage failure as a class name, never a message", async () => {
    dynamo.queueError(
      new Error(
        `cannot read HOUSEHOLD#${HOUSEHOLD_ID} for zyxwvut@example.com`,
      ),
    );

    const body = await run({ sub: SUB_A });

    const haystack = `${body}\n${captured.join("\n")}`;
    expect(haystack).not.toContain("zyxwvut@example.com");
    expect(haystack).not.toContain("cannot read");
    expect(haystack).toContain("household_unhandled_error");
  });

  /* A dangling pointer is this service's own defect, so it has to be findable in
   * the logs - as a closed anomaly NAME plus the two identifiers HD-12 allows,
   * and never as free text. */
  it("records a dangling membership as an anomaly carrying no free text", async () => {
    dynamo.seed(membershipRecord({ sub: SUB_A }));

    await run({ sub: SUB_A });

    const anomaly = captured
      .map((line) => JSON.parse(line) as Record<string, unknown>)
      .find((line) => line.event === "household_anomaly");

    expect(anomaly).toBeDefined();
    expect(Object.keys(anomaly!).sort()).toEqual([
      "anomaly",
      "event",
      "household_id",
      "request_id",
      "sub",
    ]);
    expect(anomaly!.anomaly).toBe("dangling_membership");
  });
});

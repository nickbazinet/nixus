import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { setCloudWatchClientForTesting } from "./metrics.ts";
import {
  ENTITLEMENT_CHANGED_DETAIL_TYPE,
  ENTITLEMENT_CHANGED_SOURCE,
  ENTITLEMENT_EVENT_BUS_NAME,
  announceEntitlementChanged,
  putEventsBody,
  setEventTransportForTesting,
  signedPutEventsRequest,
  type EventTransportRequest,
} from "./events.ts";

/*
 * HD-9's announcement, from the two sides a mistake hides in: the wire shape a
 * consumer parses, and the failure path the webhook depends on NOT taking.
 */

const NOW = new Date("2026-12-02T15:04:05.000Z");
const SUB = "11111111-2222-4333-8444-555555555555";

const CREDENTIAL_NAMES = [
  "AWS_ACCESS_KEY_ID",
  "AWS_SECRET_ACCESS_KEY",
  "AWS_SESSION_TOKEN",
  "AWS_REGION",
] as const;

let saved: Record<string, string | undefined>;
let sent: EventTransportRequest[];
let metricNames: string[];
let logged: string[];

function installCredentials(
  overrides: Readonly<Record<string, string | undefined>> = {},
): void {
  const values: Record<string, string | undefined> = {
    AWS_ACCESS_KEY_ID: "ASIAEXAMPLE",
    AWS_SECRET_ACCESS_KEY: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
    AWS_SESSION_TOKEN: "session-token",
    AWS_REGION: "us-east-1",
    ...overrides,
  };

  for (const name of CREDENTIAL_NAMES) {
    const value = values[name];
    if (value === undefined) delete process.env[name];
    else process.env[name] = value;
  }
}

const DETAIL = {
  sub: SUB,
  capabilities: ["multi_device_sync", "household_net_worth"],
  version: 7,
} as const;

beforeEach(() => {
  saved = {};
  for (const name of CREDENTIAL_NAMES) saved[name] = process.env[name];
  installCredentials();

  process.env.METRIC_NAMESPACE = "Nixus/Billing";

  sent = [];
  setEventTransportForTesting(async (request) => {
    sent.push(request);
    return { status: 200, body: JSON.stringify({ FailedEntryCount: 0 }) };
  });

  metricNames = [];
  setCloudWatchClientForTesting({
    async send(command: {
      input: { MetricData?: { MetricName?: string }[] };
    }): Promise<unknown> {
      for (const datum of command.input.MetricData ?? []) {
        if (datum.MetricName) metricNames.push(datum.MetricName);
      }
      return {};
    },
  } as never);

  logged = [];
  vi.spyOn(console, "log").mockImplementation((...args: unknown[]) => {
    logged.push(args.map((arg) => String(arg)).join(" "));
  });
});

afterEach(() => {
  for (const name of CREDENTIAL_NAMES) {
    const value = saved[name];
    if (value === undefined) delete process.env[name];
    else process.env[name] = value;
  }
  delete process.env.METRIC_NAMESPACE;
  setEventTransportForTesting(undefined);
  setCloudWatchClientForTesting(undefined);
  vi.restoreAllMocks();
});

describe("the wire shape a consumer parses (HD-9)", () => {
  it("puts source, detail-type and {sub, capabilities, version} on the default bus", () => {
    const entries = JSON.parse(putEventsBody(DETAIL)).Entries as {
      Source: string;
      DetailType: string;
      EventBusName: string;
      Detail: string;
    }[];

    expect(entries).toHaveLength(1);
    expect(entries[0]!.Source).toBe("nixus.billing");
    expect(entries[0]!.DetailType).toBe("entitlement.changed");
    expect(entries[0]!.EventBusName).toBe("default");

    // The detail carries EXACTLY the three members HD-9 names: a consumer that
    // learned to read a fourth would be coupled to billing's internals.
    const detail = JSON.parse(entries[0]!.Detail) as Record<string, unknown>;
    expect(Object.keys(detail).sort()).toEqual([
      "capabilities",
      "sub",
      "version",
    ]);
    expect(detail.sub).toBe(SUB);
    expect(detail.capabilities).toEqual([
      "multi_device_sync",
      "household_net_worth",
    ]);
    expect(detail.version).toBe(7);
  });

  it("names the three constants the IAM grant and the consumer both depend on", () => {
    expect(ENTITLEMENT_CHANGED_SOURCE).toBe("nixus.billing");
    expect(ENTITLEMENT_CHANGED_DETAIL_TYPE).toBe("entitlement.changed");
    expect(ENTITLEMENT_EVENT_BUS_NAME).toBe("default");
  });

  it("carries no statement, no customer id and no Stripe identifier", () => {
    const body = putEventsBody(DETAIL);
    for (const forbidden of ["statement", "stripe", "cus_", "sub_", "email"]) {
      expect(body, `the event carries ${forbidden}`).not.toContain(forbidden);
    }
  });
});

describe("the signed request", () => {
  it("targets the regional endpoint with the PutEvents target and a SigV4 header", async () => {
    expect(
      await announceEntitlementChanged({
        detail: DETAIL,
        now: NOW,
        requestId: "req-1",
      }),
    ).toBe(true);

    expect(sent).toHaveLength(1);
    expect(sent[0]!.url).toBe("https://events.us-east-1.amazonaws.com/");
    expect(sent[0]!.headers["x-amz-target"]).toBe("AWSEvents.PutEvents");
    expect(sent[0]!.headers["content-type"]).toBe("application/x-amz-json-1.1");
    expect(sent[0]!.headers["x-amz-date"]).toBe("20261202T150405Z");
    expect(sent[0]!.headers["x-amz-security-token"]).toBe("session-token");
    expect(sent[0]!.headers.authorization).toContain(
      "Credential=ASIAEXAMPLE/20261202/us-east-1/events/aws4_request",
    );
    expect(sent[0]!.headers.authorization).toContain(
      "SignedHeaders=content-type;host;x-amz-date;x-amz-security-token;x-amz-target",
    );
    expect(sent[0]!.headers.authorization).toMatch(/Signature=[0-9a-f]{64}$/);
  });

  /* A signature that did not cover the body would be accepted by this spec and
   * refused by AWS, which is the one signing mistake a structural assertion
   * cannot see. */
  it("signs the body, so a different detail produces a different signature", () => {
    const identity = {
      accessKeyId: "ASIAEXAMPLE",
      secretAccessKey: "secret",
      sessionToken: null,
      region: "us-east-1",
    };

    const first = signedPutEventsRequest({
      identity,
      body: putEventsBody(DETAIL),
      now: NOW,
    });
    const second = signedPutEventsRequest({
      identity,
      body: putEventsBody({ ...DETAIL, version: 8 }),
      now: NOW,
    });

    expect(first.headers.authorization).not.toBe(second.headers.authorization);
    // No session token on a long-lived key, so it is out of the signed set too.
    expect(first.headers).not.toHaveProperty("x-amz-security-token");
    expect(first.headers.authorization).toContain(
      "SignedHeaders=content-type;host;x-amz-date;x-amz-target",
    );
  });

  it("is deterministic for the same detail, credential and instant", () => {
    const identity = {
      accessKeyId: "ASIAEXAMPLE",
      secretAccessKey: "secret",
      sessionToken: "token",
      region: "ca-central-1",
    };
    const body = putEventsBody(DETAIL);

    expect(signedPutEventsRequest({ identity, body, now: NOW })).toEqual(
      signedPutEventsRequest({ identity, body, now: NOW }),
    );
    expect(signedPutEventsRequest({ identity, body, now: NOW }).url).toBe(
      "https://events.ca-central-1.amazonaws.com/",
    );
  });
});

describe("a failure to emit is logged and alarmed, and never raised", () => {
  async function expectSwallowedFailure(): Promise<void> {
    expect(
      await announceEntitlementChanged({
        detail: DETAIL,
        now: NOW,
        requestId: "req-1",
      }),
    ).toBe(false);

    expect(metricNames).toEqual(["EntitlementAnnounceFailure"]);

    const line = logged.map((entry) => JSON.parse(entry) as Record<string, unknown>);
    expect(line).toHaveLength(1);
    expect(line[0]!.event).toBe("billing_anomaly");
    expect(line[0]!.anomaly).toBe("entitlement_announce_failed");
    expect(line[0]!.sub).toBe(SUB);
  }

  it("swallows a transport error", async () => {
    setEventTransportForTesting(async () => {
      throw new Error("ECONNRESET");
    });
    await expectSwallowedFailure();
  });

  it("swallows a non-200 answer without logging its body", async () => {
    setEventTransportForTesting(async () => ({
      status: 403,
      body: '{"__type":"AccessDeniedException","message":"not authorized"}',
    }));
    await expectSwallowedFailure();
    expect(logged.join("\n")).not.toContain("AccessDenied");
  });

  /* PutEvents answers 200 with a per-entry failure, which is the case a status
   * check alone reports as success. */
  it("treats a 200 with a rejected entry as a failure", async () => {
    setEventTransportForTesting(async () => ({
      status: 200,
      body: JSON.stringify({
        FailedEntryCount: 1,
        Entries: [{ ErrorCode: "InternalFailure" }],
      }),
    }));
    await expectSwallowedFailure();
  });

  /* A real PutEvents answer always carries the count, so a 200 without one is a
   * body this does not understand - never a landed announcement. */
  it("treats a 200 with no FailedEntryCount as a failure", async () => {
    setEventTransportForTesting(async () => ({
      status: 200,
      body: JSON.stringify({ Entries: [{}] }),
    }));
    await expectSwallowedFailure();
  });

  it("swallows an absent signing identity", async () => {
    installCredentials({ AWS_SECRET_ACCESS_KEY: undefined });
    await expectSwallowedFailure();
    expect(sent).toHaveLength(0);
  });

  it("swallows an unparseable answer", async () => {
    setEventTransportForTesting(async () => ({ status: 200, body: "<html>" }));
    await expectSwallowedFailure();
  });
});

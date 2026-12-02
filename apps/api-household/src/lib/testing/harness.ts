import { vi } from "vitest";

import { setInstantForTesting } from "../clock.ts";
import { setCognitoClientForTesting } from "../cognito.ts";
import {
  resetInviteEmailKeyForTesting,
  setSsmClientForTesting,
} from "../invite-email.ts";
import { setS3ClientForTesting } from "../objects.ts";
import { setStsClientForTesting } from "../sts.ts";
import { setDocumentClientForTesting } from "../table.ts";
import { FakeCognito, FakeS3, FakeSsm, FakeSts } from "./fake-aws.ts";
import { FakeDynamo } from "./fake-dynamo.ts";
import {
  TEST_NOW_MS,
  clearHouseholdEnvironment,
  installHouseholdEnvironment,
} from "./fixtures.ts";

/*
 * One installer for the whole service's outside world, so no spec has to
 * remember which of the six seams it needs. Every seam is reset in `teardown`,
 * including the invite-key memo: a key cached by one spec would otherwise make
 * the next one's Parameter Store assertions pass vacuously.
 */

export interface HouseholdHarness {
  readonly dynamo: FakeDynamo;
  readonly ssm: FakeSsm;
  readonly cognito: FakeCognito;
  readonly s3: FakeS3;
  readonly sts: FakeSts;
  /** Every line the service wrote to the console, in order. */
  readonly logs: string[];
}

export function installHousehold(args: {
  readonly nowMs?: number;
  readonly env?: Readonly<Record<string, string>>;
} = {}): HouseholdHarness {
  installHouseholdEnvironment(args.env);
  setInstantForTesting(args.nowMs ?? TEST_NOW_MS);
  resetInviteEmailKeyForTesting();

  const dynamo = new FakeDynamo();
  const ssm = new FakeSsm();
  const cognito = new FakeCognito();
  const s3 = new FakeS3();
  const sts = new FakeSts();
  const logs: string[] = [];

  setDocumentClientForTesting(dynamo.asDocumentClient());
  setSsmClientForTesting(ssm.asSsmClient());
  setCognitoClientForTesting(cognito.asCognitoClient());
  setS3ClientForTesting(s3.asS3Client());
  setStsClientForTesting(sts.asStsClient());

  const capture = (...parts: unknown[]) => {
    logs.push(parts.map((part) => String(part)).join(" "));
  };
  vi.spyOn(console, "log").mockImplementation(capture);
  vi.spyOn(console, "error").mockImplementation(capture);

  return { dynamo, ssm, cognito, s3, sts, logs };
}

export function teardownHousehold(): void {
  setDocumentClientForTesting(undefined);
  setSsmClientForTesting(undefined);
  setCognitoClientForTesting(undefined);
  setS3ClientForTesting(undefined);
  setStsClientForTesting(undefined);
  setInstantForTesting(undefined);
  resetInviteEmailKeyForTesting();
  clearHouseholdEnvironment();
  vi.restoreAllMocks();
}

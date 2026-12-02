import { afterEach, beforeEach, describe, expect, it } from "vitest";

import {
  householdOwnerPinContent,
  householdOwnerPinKey,
  putHouseholdOwnerPin,
} from "./objects.ts";
import type { FakeS3 } from "./testing/fake-aws.ts";
import { preconditionFailed } from "./testing/fake-aws.ts";
import { installHousehold, teardownHousehold } from "./testing/harness.ts";
import { HOUSEHOLD_ID, TEST_OBJECT_BUCKET } from "./testing/fixtures.ts";

/*
 * HD-3's single declared exception to "this stack is never in the data path": the
 * owner pin of a household it has just created, which is what makes `hh/<hid>/`
 * unusable by a personal sync actor that wandered into it.
 */

let s3: FakeS3;
let logs: string[];

beforeEach(() => {
  ({ s3, logs } = installHousehold());
});

afterEach(() => {
  teardownHousehold();
});

describe("the pin is exactly what the sync engine checks", () => {
  /* HD-2's household-scope pin check compares the `owner` object against
   * `household:<hid>`. A different string here makes every household's sync
   * refuse to start. */
  it("holds `household:<hid>` and names `hh/<hid>/owner`", () => {
    expect(householdOwnerPinContent(HOUSEHOLD_ID)).toBe(
      `household:${HOUSEHOLD_ID}`,
    );
    expect(householdOwnerPinKey(HOUSEHOLD_ID)).toBe(
      `hh/${HOUSEHOLD_ID}/owner`,
    );
  });
});

describe("the write is create-only", () => {
  it("puts the pin with If-None-Match: * into the imported bucket", async () => {
    await putHouseholdOwnerPin(HOUSEHOLD_ID);

    expect(s3.calls).toHaveLength(1);
    expect(s3.calls[0]!.name).toBe("PutObjectCommand");
    expect(s3.calls[0]!.input).toEqual({
      Bucket: TEST_OBJECT_BUCKET,
      Key: `hh/${HOUSEHOLD_ID}/owner`,
      Body: `household:${HOUSEHOLD_ID}`,
      ContentType: "text/plain",
      IfNoneMatch: "*",
    });
  });

  /* The only content this function can write is derived from the id being
   * pinned, so an object already there says exactly what this call would have
   * said - and a create retried after a crash must not be permanently stuck. */
  it("treats a PreconditionFailed as success", async () => {
    s3.seedObject(`hh/${HOUSEHOLD_ID}/owner`);

    await expect(putHouseholdOwnerPin(HOUSEHOLD_ID)).resolves.toBeUndefined();
  });

  it("treats a 412 with another name as success too", async () => {
    const error = preconditionFailed();
    error.name = "ConditionalRequestConflict";
    s3.failWith(error);

    await expect(putHouseholdOwnerPin(HOUSEHOLD_ID)).resolves.toBeUndefined();
  });

  /* Anything else must PROPAGATE: the create path writes the pin before the
   * membership transaction precisely so a failure here leaves nothing behind. */
  it("propagates any other failure", async () => {
    s3.failWith(new Error("AccessDenied"));

    await expect(putHouseholdOwnerPin(HOUSEHOLD_ID)).rejects.toThrow(
      "AccessDenied",
    );
  });

  it("refuses to run with no bucket configured", async () => {
    delete process.env.HOUSEHOLD_OBJECT_BUCKET;

    await expect(putHouseholdOwnerPin(HOUSEHOLD_ID)).rejects.toThrow(
      "HOUSEHOLD_OBJECT_BUCKET",
    );
  });

  /* HD-12: no object key reaches a log line. This module logs nothing at all. */
  it("logs nothing", async () => {
    await putHouseholdOwnerPin(HOUSEHOLD_ID);
    expect(logs).toEqual([]);
  });
});

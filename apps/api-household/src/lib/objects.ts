import { PutObjectCommand, S3Client } from "@aws-sdk/client-s3";

/*
 * The ONE object this service may write (HD-3, HD-5): the owner pin of a
 * household it has just created.
 *
 * HD-3's rule is that the data path is device -> S3 and this stack is never in
 * it. The pin is the single exception the spine names, and it exists because the
 * sync engine refuses to run against a prefix whose `owner` object does not
 * match its scope: in household scope that value is `household:<hid>` (sync
 * AD-6's pin check, as HD-2 restates it). Written by the broker at create time,
 * it is the thing that makes `hh/<hid>/` unusable by a personal sync actor that
 * wandered into it, and unusable by a second household that somehow guessed the
 * id.
 *
 * `If-None-Match: *` makes the write CREATE-ONLY at the storage layer. The
 * household id is a server-generated UUIDv4, so a collision is not a real
 * scenario; the header is here because the alternative - an unconditional PUT -
 * is a primitive that could overwrite an existing household's pin, and this role
 * must not hold one. The IAM grant is narrowed to the `owner` key under any
 * `hh/` prefix for the same reason: no other key, under any prefix, is reachable
 * from this Lambda.
 */

/** Exactly what the sync engine's household-scope pin check compares against. */
export function householdOwnerPinContent(householdId: string): string {
  return `household:${householdId}`;
}

let client: S3Client | undefined;

function getClient(): S3Client {
  if (!client) {
    client = new S3Client({});
  }
  return client;
}

/** Test seam: lets a spec inject a stubbed S3 client without a network stack. */
export function setS3ClientForTesting(stub: S3Client | undefined): void {
  client = stub;
}

function objectBucket(): string {
  const bucket = process.env.HOUSEHOLD_OBJECT_BUCKET;
  if (!bucket) {
    throw new Error("HOUSEHOLD_OBJECT_BUCKET is not configured");
  }
  return bucket;
}

/**
 * The owner pin's key. Composed here and nowhere else, so the prefix the IAM
 * grant and the session policies of Story 36.5 are written against has one
 * spelling in this service.
 */
export function householdOwnerPinKey(householdId: string): string {
  return `hh/${householdId}/owner`;
}

/**
 * Writes `hh/<hid>/owner`, create-only.
 *
 * A `PreconditionFailed` is NOT an error: the only content this function can
 * write is derived from the household id itself, so an object already there says
 * exactly what this call would have said. Re-running a create that crashed after
 * the pin therefore succeeds instead of being permanently stuck.
 */
export async function putHouseholdOwnerPin(householdId: string): Promise<void> {
  try {
    await getClient().send(
      new PutObjectCommand({
        Bucket: objectBucket(),
        Key: householdOwnerPinKey(householdId),
        Body: householdOwnerPinContent(householdId),
        ContentType: "text/plain",
        IfNoneMatch: "*",
      }),
    );
  } catch (error: unknown) {
    if (isPreconditionFailed(error)) return;
    throw error;
  }
}

function isPreconditionFailed(error: unknown): boolean {
  if (!(error instanceof Error)) return false;
  const status = (
    error as unknown as { $metadata?: { httpStatusCode?: number } }
  ).$metadata?.httpStatusCode;
  return error.name === "PreconditionFailed" || status === 412;
}

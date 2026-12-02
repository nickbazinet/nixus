import {
  DeleteObjectsCommand,
  ListObjectsV2Command,
  PutObjectCommand,
  S3Client,
} from "@aws-sdk/client-s3";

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

/**
 * The household's prefix root, trailing slash included - the ONE spelling of
 * `hh/<hid>/` in this service (HD-3).
 *
 * It is here rather than in `lib/sts.ts` because `src/iam-isolation.test.ts`
 * holds this module to being the only runtime source that may name `hh/`: the
 * owner-pin IAM grant, the session policy of a brokered credential and the
 * `prefix` the desktop is told to build every key under all have to be the same
 * string, and three spellings is how one of them drifts.
 */
export function householdPrefix(householdId: string): string {
  return `hh/${householdId}/`;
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

/** The bucket a brokered session is told to use (HD-3: one bucket, shared with
 * personal sync). Same reader as the owner pin's, so the credentials a device
 * gets and the pin it checks can never name two buckets. */
export function householdObjectBucket(): string {
  return objectBucket();
}

/**
 * The bucket's ARN, taken from the environment rather than composed from the
 * name.
 *
 * The template sets both from the SAME `Fn::ImportValue` of `nixus-sync`'s
 * export - the name is field 5 of the ARN - so a session policy's resource and
 * the role's own permission policy cannot name a different bucket than the one
 * the device is handed. Composing `arn:<partition>:s3:::<name>` here would
 * reintroduce exactly that gap, in the one place where getting it wrong means a
 * policy that matches nothing and therefore denies nothing.
 */
export function householdObjectBucketArn(): string {
  const arn = process.env.HOUSEHOLD_OBJECT_BUCKET_ARN;
  if (!arn) {
    throw new Error("HOUSEHOLD_OBJECT_BUCKET_ARN is not configured");
  }
  return arn;
}

/**
 * The owner pin's key. Composed here and nowhere else, so the prefix the IAM
 * grant and the session policies of Story 36.5 are written against has one
 * spelling in this service.
 */
export function householdOwnerPinKey(householdId: string): string {
  return `${householdPrefix(householdId)}owner`;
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

/* ------------------------------------------------------------------------- *
 * Removal cleanup (Story 37.1) - the ONE delete this service may make
 * ------------------------------------------------------------------------- */

/** S3's own cap on a single `DeleteObjects` request. */
const DELETE_BATCH_SIZE = 1000;

/**
 * The two namespaces a departing member takes with them, and the ONLY keys this
 * service may ever delete (HD-9, FR-39, FR-40).
 *
 * `members/<sub>/` is that member's published projection of their own shared
 * items, and `inbox/<sub>/` their undelivered messages to the household. Both are
 * theirs alone to write (HD-8's single-writer rule, which the member role
 * enforces with the `member_sub` session tag), so deleting them removes one
 * person's published copy of their own data and nothing of anybody else's - the
 * single exception billing AD-11 declares.
 *
 * NOT here, and never deleted: `log/`, `snap/`, `blob/`, `head/`, `roster`,
 * `acks/` and `owner`. That is the shared history, which the remaining member
 * keeps and which the departing member's local copy is made from (HD-10). An
 * enumerated pair rather than a prefix with exclusions, for the same reason the
 * member role enumerates its shared prefixes: there is no way to express "this
 * subtree except…" against object keys, and the enumeration fails by leaving
 * something behind rather than by deleting something irreplaceable.
 */
export function householdMemberObjectPrefixes(
  householdId: string,
  memberSub: string,
): readonly string[] {
  const root = householdPrefix(householdId);
  return [`${root}members/${memberSub}/`, `${root}inbox/${memberSub}/`];
}

export interface MemberObjectCleanup {
  /** Every listed key was deleted. `false` means a re-run still has work. */
  readonly complete: boolean;
  readonly deleted: number;
}

/**
 * Deletes everything under one member's two namespaces, after the membership
 * transaction has committed (see lib/removal.ts for why that order).
 *
 * PAGINATED on both halves: a projection is one object but an inbox is one object
 * per delivered message, so a single `ListObjectsV2` page is not a bound on the
 * work and a single `DeleteObjects` call takes at most 1000 keys. A truncated
 * listing silently left behind is exactly the leftover this exists to prevent.
 *
 * It NEVER THROWS, and that is a deliberate asymmetry with the rest of the
 * service. By the time it runs, the member is already removed by an authority
 * that committed; raising would answer "you could not leave" to somebody who
 * has left, and their device would keep the household dataset it must now
 * convert to a local copy (HD-10). An incomplete run is reported instead, the
 * caller logs the `member_objects_not_deleted` anomaly (runbook §6), and the next
 * run - a retried request, or Story 37.5's daily sweep - finishes the job,
 * because listing again is how the remaining work is discovered.
 */
export async function deleteMemberObjects(args: {
  readonly householdId: string;
  readonly memberSub: string;
}): Promise<MemberObjectCleanup> {
  let complete = true;
  let deleted = 0;

  for (const prefix of householdMemberObjectPrefixes(
    args.householdId,
    args.memberSub,
  )) {
    const outcome = await deletePrefix(prefix);
    complete = complete && outcome.complete;
    deleted += outcome.deleted;
  }

  return { complete, deleted };
}

async function deletePrefix(prefix: string): Promise<MemberObjectCleanup> {
  let continuationToken: string | undefined;
  let complete = true;
  let deleted = 0;

  try {
    do {
      const listed = await getClient().send(
        new ListObjectsV2Command({
          Bucket: objectBucket(),
          Prefix: prefix,
          ContinuationToken: continuationToken,
        }),
      );

      const keys = (listed.Contents ?? [])
        .map((entry) => entry.Key)
        .filter((key): key is string => typeof key === "string");

      for (let at = 0; at < keys.length; at += DELETE_BATCH_SIZE) {
        const batch = keys.slice(at, at + DELETE_BATCH_SIZE);
        const result = await getClient().send(
          new DeleteObjectsCommand({
            Bucket: objectBucket(),
            Delete: { Objects: batch.map((Key) => ({ Key })), Quiet: true },
          }),
        );
        // `DeleteObjects` answers 200 with a per-key error list: a batch can
        // partly fail, and counting it as done would lose exactly the keys that
        // did not go.
        const failed = result.Errors?.length ?? 0;
        if (failed > 0) complete = false;
        deleted += batch.length - failed;
      }

      if (listed.IsTruncated !== true) {
        continuationToken = undefined;
      } else if (
        typeof listed.NextContinuationToken === "string" &&
        listed.NextContinuationToken.length > 0
      ) {
        continuationToken = listed.NextContinuationToken;
      } else {
        // A TRUNCATED listing with no continuation token is unresumable: there
        // are more keys under this prefix and nothing says where to carry on
        // from. Reporting `complete` here is the one failure this function must
        // not have - it would retire a cleanup with objects still in the
        // bucket, and (from Story 37.5) stamp the tombstone's
        // `objects_cleaned` marker so no sweep ever looks again.
        complete = false;
        break;
      }
    } while (continuationToken !== undefined);
  } catch {
    // The reason is deliberately not logged: an S3 error message carries the
    // bucket and the key, which HD-12 forbids in a log line. The anomaly the
    // caller emits carries the sub and the household id, which is what an
    // operator needs to re-run the cleanup.
    return { complete: false, deleted };
  }

  return { complete, deleted };
}

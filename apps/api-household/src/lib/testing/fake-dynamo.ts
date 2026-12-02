import type { DynamoDBDocumentClient } from "@aws-sdk/lib-dynamodb";

/*
 * In-memory stand-in for the DynamoDB document client, holding every item under
 * its real `pk`/`sk` so cross-household isolation is a property of the store
 * rather than of an assertion.
 *
 * It supports exactly the two reads this service makes today - a `GetItem` by key
 * and a `Query` of one partition - and THROWS on anything else, including a write.
 * That is deliberate: Stories 36.4 and 36.5 add the conditional writes and the
 * transaction, and each has to teach this fake the condition expression it builds
 * rather than inherit a permissive stub that quietly accepts a condition DynamoDB
 * would reject.
 */

export type CapturedCommandKind = "Get" | "Query" | "Unknown";

export interface CapturedCommand {
  readonly kind: CapturedCommandKind;
  readonly input: Record<string, unknown>;
}

export function throttlingError(): Error {
  const error = new Error("Throughput exceeded");
  error.name = "ProvisionedThroughputExceededException";
  return error;
}

function keyOf(key: { pk: unknown; sk: unknown }): string {
  return `${String(key.pk)}|${String(key.sk)}`;
}

export class FakeDynamo {
  readonly sent: CapturedCommand[] = [];
  private readonly items = new Map<string, Record<string, unknown>>();
  private readonly errors: Error[] = [];
  /** Forces pagination, so the read path's own loop is exercised. */
  private queryPageSize = Number.POSITIVE_INFINITY;

  seed(item: Record<string, unknown>): this {
    this.items.set(
      keyOf(item as { pk: unknown; sk: unknown }),
      structuredClone(item),
    );
    return this;
  }

  queueError(error: Error): this {
    this.errors.push(error);
    return this;
  }

  paginateQueriesEvery(size: number): this {
    this.queryPageSize = size;
    return this;
  }

  get gets(): CapturedCommand[] {
    return this.sent.filter((command) => command.kind === "Get");
  }

  get queries(): CapturedCommand[] {
    return this.sent.filter((command) => command.kind === "Query");
  }

  async send(command: {
    input: Record<string, unknown>;
  }): Promise<Record<string, unknown>> {
    const { input } = command;
    const kind: CapturedCommandKind =
      "KeyConditionExpression" in input
        ? "Query"
        : "Key" in input
          ? "Get"
          : "Unknown";
    this.sent.push({ kind, input });

    const queued = this.errors.shift();
    if (queued) throw queued;

    if (kind === "Get") return this.get(input);
    if (kind === "Query") return this.query(input);
    throw new Error("FakeDynamo received an unsupported command");
  }

  private get(input: Record<string, unknown>): Record<string, unknown> {
    const key = input.Key as { pk: string; sk: string };
    const item = this.items.get(keyOf(key));
    return item === undefined ? {} : { Item: structuredClone(item) };
  }

  private query(input: Record<string, unknown>): Record<string, unknown> {
    if (input.KeyConditionExpression !== "pk = :pk") {
      throw new Error(
        `FakeDynamo received an unexpected key condition: ${String(
          input.KeyConditionExpression,
        )}`,
      );
    }

    const partition = (
      input.ExpressionAttributeValues as Record<string, unknown>
    )[":pk"];
    const matching = [...this.items.values()]
      .filter((item) => item.pk === partition)
      .sort((left, right) => String(left.sk).localeCompare(String(right.sk)));

    const start = input.ExclusiveStartKey as { sk: string } | undefined;
    const from =
      start === undefined
        ? 0
        : matching.findIndex((item) => item.sk === start.sk) + 1;
    const page = matching.slice(from, from + this.queryPageSize);
    const last = page[page.length - 1];
    const exhausted = from + page.length >= matching.length;

    return {
      Items: structuredClone(page),
      LastEvaluatedKey:
        exhausted || last === undefined
          ? undefined
          : { pk: last.pk, sk: last.sk },
    };
  }

  asDocumentClient(): DynamoDBDocumentClient {
    return this as unknown as DynamoDBDocumentClient;
  }
}

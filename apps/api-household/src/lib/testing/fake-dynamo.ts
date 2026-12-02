import type { DynamoDBDocumentClient } from "@aws-sdk/lib-dynamodb";

/*
 * In-memory stand-in for the DynamoDB document client, holding every item under
 * its real `pk`/`sk` so cross-household isolation is a property of the store
 * rather than of an assertion.
 *
 * One store serves BOTH tables this service reads: the household table and
 * billing's entitlement record. Their key spaces do not overlap - billing's is
 * `USER#<sub>/ENTITLEMENT` and this service never writes a sort key by that name
 * - so a single map models them faithfully while letting a spec seed a caller's
 * entitlement the same way it seeds their membership.
 *
 * It supports exactly what this service does - a `GetItem` by key, a `Query` of
 * one partition, and `TransactWriteItems` - and THROWS on anything else. That is
 * deliberate: a permissive stub would quietly accept a condition expression
 * DynamoDB rejects, or commit a transaction DynamoDB would cancel, and the races
 * this service exists to prevent are only testable against a store that enforces
 * the conditions faithfully.
 *
 * The condition and update grammars below are SMALL ON PURPOSE. They cover
 * exactly the expressions src/lib and src/handlers build, and they throw on
 * anything else rather than guessing - so a handler that starts composing a
 * richer expression has to teach this fake about it, instead of being tested
 * against an evaluator that silently returned `true`.
 */

export type CapturedCommandKind = "Get" | "Query" | "Transact" | "Unknown";

export interface CapturedCommand {
  readonly kind: CapturedCommandKind;
  readonly input: Record<string, unknown>;
}

export function throttlingError(): Error {
  const error = new Error("Throughput exceeded");
  error.name = "ProvisionedThroughputExceededException";
  return error;
}

/** The shape the real client throws, including the POSITIONAL reasons array. */
export function transactionCanceledError(
  reasons: readonly ("None" | "ConditionalCheckFailed")[],
): Error {
  const error = new Error("Transaction cancelled");
  error.name = "TransactionCanceledException";
  Object.assign(error, {
    CancellationReasons: reasons.map((code) => ({ Code: code })),
  });
  return error;
}

function keyOf(key: { pk: unknown; sk: unknown }): string {
  return `${String(key.pk)}|${String(key.sk)}`;
}

type Item = Record<string, unknown>;

interface ExpressionContext {
  readonly names: Record<string, string>;
  readonly values: Record<string, unknown>;
}

/* eslint-disable @typescript-eslint/no-explicit-any */
export class FakeDynamo {
  readonly sent: CapturedCommand[] = [];
  private readonly items = new Map<string, Item>();
  private readonly errors: (Error | undefined)[] = [];
  /** Forces pagination, so the read path's own loop is exercised. */
  private queryPageSize = Number.POSITIVE_INFINITY;
  /** Runs before a transaction commits, so a spec can interleave a competitor. */
  private beforeTransact: (() => void) | undefined;

  seed(item: Item): this {
    this.items.set(keyOf(item as { pk: unknown; sk: unknown }), structuredClone(item));
    return this;
  }

  queueError(error: Error): this {
    this.errors.push(error);
    return this;
  }

  /**
   * Lets the next command through, so a spec can fail the SECOND read of a
   * handler rather than its first - which is the difference between testing a
   * degraded invite lookup and testing a failed membership read.
   */
  queuePass(): this {
    this.errors.push(undefined);
    return this;
  }

  paginateQueriesEvery(size: number): this {
    this.queryPageSize = size;
    return this;
  }

  /**
   * Interleaves another writer between a transaction's condition evaluation and
   * nothing - the hook runs BEFORE the conditions are evaluated, which is exactly
   * the window a real concurrent commit occupies.
   */
  interleaveBeforeTransact(hook: () => void): this {
    this.beforeTransact = hook;
    return this;
  }

  get gets(): CapturedCommand[] {
    return this.sent.filter((command) => command.kind === "Get");
  }

  get queries(): CapturedCommand[] {
    return this.sent.filter((command) => command.kind === "Query");
  }

  get transactions(): CapturedCommand[] {
    return this.sent.filter((command) => command.kind === "Transact");
  }

  /** Every item currently stored, for assertions about what a transaction wrote. */
  snapshot(): Item[] {
    return [...this.items.values()].map((item) => structuredClone(item));
  }

  itemAt(key: { pk: string; sk: string }): Item | undefined {
    const item = this.items.get(keyOf(key));
    return item === undefined ? undefined : structuredClone(item);
  }

  async send(command: {
    input: Record<string, unknown>;
  }): Promise<Record<string, unknown>> {
    const { input } = command;
    const kind: CapturedCommandKind =
      "TransactItems" in input
        ? "Transact"
        : "KeyConditionExpression" in input
          ? "Query"
          : "Key" in input
            ? "Get"
            : "Unknown";
    this.sent.push({ kind, input });

    const queued = this.errors.length > 0 ? this.errors.shift() : undefined;
    if (queued) throw queued;

    if (kind === "Get") return this.get(input);
    if (kind === "Query") return this.query(input);
    if (kind === "Transact") return this.transact(input);
    throw new Error("FakeDynamo received an unsupported command");
  }

  private get(input: Record<string, unknown>): Record<string, unknown> {
    const key = input.Key as { pk: string; sk: string };
    const item = this.items.get(keyOf(key));
    return item === undefined ? {} : { Item: structuredClone(item) };
  }

  private query(input: Record<string, unknown>): Record<string, unknown> {
    if (typeof input.IndexName === "string") return this.queryIndex(input);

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

  /**
   * The lifecycle's discovery index (Story 37.5), modelled as what a sparse GSI
   * actually is: the items that CARRY the index's partition attribute, and only
   * those. A row whose `lifecycle_status` was removed is invisible here, which is
   * the property the sweep's bound depends on.
   *
   * Only the PROJECTED members come back - `household_id` and `member_sub` - so
   * a spec cannot pass by reading an attribute the real index does not carry.
   */
  private queryIndex(input: Record<string, unknown>): Record<string, unknown> {
    const names = (input.ExpressionAttributeNames ?? {}) as Record<string, string>;
    const condition = String(input.KeyConditionExpression);
    const match = /^(#?\S+)\s*=\s*(:\S+)$/.exec(condition);
    if (match === null) {
      throw new Error(
        `FakeDynamo received an unexpected index key condition: ${condition}`,
      );
    }
    const attribute = match[1]!.startsWith("#")
      ? (names[match[1]!] ?? match[1]!)
      : match[1]!;
    const wanted = (input.ExpressionAttributeValues as Record<string, unknown>)[
      match[2]!
    ];

    const matching = [...this.items.values()]
      .filter(
        (item) => item[attribute] !== undefined && item[attribute] === wanted,
      )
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
      Items: page.map((item) => ({
        pk: item.pk,
        sk: item.sk,
        [attribute]: item[attribute],
        household_id: item.household_id,
        member_sub: item.member_sub,
      })),
      LastEvaluatedKey:
        exhausted || last === undefined
          ? undefined
          : { pk: last.pk, sk: last.sk, [attribute]: last[attribute] },
    };
  }

  /**
   * All-or-nothing, with POSITIONAL cancellation reasons - the property every
   * membership transaction in this service depends on.
   *
   * Conditions are evaluated against the store as it is NOW, for every item,
   * before anything is written. A cancelled transaction leaves the store
   * untouched, which is what makes "exactly one of two concurrent accepts wins"
   * a real assertion rather than a hopeful one.
   */
  private transact(input: Record<string, unknown>): Record<string, unknown> {
    const hook = this.beforeTransact;
    this.beforeTransact = undefined;
    hook?.();

    const operations = (input.TransactItems as any[]).map((entry) =>
      readOperation(entry),
    );

    const reasons = operations.map((operation) =>
      conditionHolds(this.items.get(keyOf(operation.key)), operation)
        ? "None"
        : "ConditionalCheckFailed",
    );
    if (reasons.includes("ConditionalCheckFailed")) {
      throw transactionCanceledError(
        reasons as ("None" | "ConditionalCheckFailed")[],
      );
    }

    for (const operation of operations) {
      const storageKey = keyOf(operation.key);
      if (operation.kind === "Put") {
        this.items.set(storageKey, structuredClone(operation.item));
      } else if (operation.kind === "Delete") {
        this.items.delete(storageKey);
      } else if (operation.kind === "Update") {
        this.items.set(
          storageKey,
          applyUpdate(
            this.items.get(storageKey) ?? { ...operation.key },
            operation,
          ),
        );
      }
    }
    return {};
  }

  asDocumentClient(): DynamoDBDocumentClient {
    return this as unknown as DynamoDBDocumentClient;
  }
}

interface Operation {
  readonly kind: "Put" | "Update" | "Delete" | "ConditionCheck";
  readonly key: { pk: string; sk: string };
  readonly item: Item;
  readonly condition: string | undefined;
  readonly update: string | undefined;
  readonly context: ExpressionContext;
}

function readOperation(entry: Record<string, any>): Operation {
  const kinds = ["Put", "Update", "Delete", "ConditionCheck"] as const;
  const kind = kinds.find((name) => entry[name] !== undefined);
  if (kind === undefined) {
    throw new Error(
      `FakeDynamo received an unsupported transact item: ${Object.keys(entry).join()}`,
    );
  }

  const body = entry[kind] as Record<string, any>;
  if (typeof body.TableName !== "string") {
    throw new Error("FakeDynamo received a transact item with no TableName");
  }

  const item = (body.Item ?? {}) as Item;
  const key = (body.Key ?? {
    pk: item.pk,
    sk: item.sk,
  }) as { pk: string; sk: string };

  return {
    kind,
    key,
    item,
    condition: body.ConditionExpression as string | undefined,
    update: body.UpdateExpression as string | undefined,
    context: {
      names: (body.ExpressionAttributeNames ?? {}) as Record<string, string>,
      values: (body.ExpressionAttributeValues ?? {}) as Record<string, unknown>,
    },
  };
}

function resolvePath(path: string, context: ExpressionContext): string {
  return path.startsWith("#") ? (context.names[path] ?? path) : path;
}

function resolveOperand(token: string, context: ExpressionContext): unknown {
  if (token.startsWith(":")) {
    if (!(token in context.values)) {
      throw new Error(`FakeDynamo found no value for ${token}`);
    }
    return context.values[token];
  }
  throw new Error(`FakeDynamo cannot resolve the operand ${token}`);
}

/**
 * The grammar: `attribute_not_exists(x)`, `attribute_exists(x)`, `x = :v`,
 * `x < :v`, joined by a single `AND` or a single `OR` level. Anything else
 * throws, rather than being treated as satisfied.
 */
function conditionHolds(
  stored: Item | undefined,
  operation: Operation,
): boolean {
  const { condition, context } = operation;
  if (condition === undefined) return true;

  if (condition.includes(" OR ")) {
    return condition
      .split(" OR ")
      .some((clause) => clauseHolds(stored, clause.trim(), context));
  }
  return condition
    .split(" AND ")
    .every((clause) => clauseHolds(stored, clause.trim(), context));
}

function clauseHolds(
  stored: Item | undefined,
  clause: string,
  context: ExpressionContext,
): boolean {
  const existence = /^attribute_(not_)?exists\(([^)]+)\)$/.exec(clause);
  if (existence) {
    const attribute = resolvePath(existence[2]!.trim(), context);
    const present = stored !== undefined && stored[attribute] !== undefined;
    return existence[1] === undefined ? present : !present;
  }

  const comparison = /^(\S+)\s*(=|<|<=|>|>=)\s*(\S+)$/.exec(clause);
  if (comparison) {
    const attribute = resolvePath(comparison[1]!, context);
    const expected = resolveOperand(comparison[3]!, context);
    const actual = stored?.[attribute];

    switch (comparison[2]) {
      case "=":
        return actual === expected;
      case "<":
        return numeric(actual) < numeric(expected);
      case "<=":
        return numeric(actual) <= numeric(expected);
      case ">":
        return numeric(actual) > numeric(expected);
      default:
        return numeric(actual) >= numeric(expected);
    }
  }

  throw new Error(`FakeDynamo cannot evaluate the condition clause: ${clause}`);
}

function numeric(value: unknown): number {
  // A comparison against a missing attribute is FALSE in DynamoDB, which NaN
  // reproduces for every operator.
  return typeof value === "number" ? value : Number.NaN;
}

/**
 * The grammar: `SET a = :v`, `SET a = a + :v`, `SET a = :v, b = :w`, `ADD a :v`
 * - which creates the attribute at `:v` when it is absent, exactly as DynamoDB's
 * `ADD` does - and `REMOVE a`, which Story 37.5 uses to take a row out of a
 * SPARSE index (an attribute set to `null` stays in the index; a removed one
 * does not, and the fake's index query models exactly that).
 */
function applyUpdate(stored: Item, operation: Operation): Item {
  const { update, context } = operation;
  if (update === undefined) {
    throw new Error("FakeDynamo received an Update with no UpdateExpression");
  }

  const next = structuredClone(stored);
  const removeIndex = update.indexOf(" REMOVE ");
  const withoutRemove =
    removeIndex === -1 ? update : update.slice(0, removeIndex).trim();
  const removePart =
    removeIndex === -1 ? "" : update.slice(removeIndex + 8).trim();

  const addIndex = withoutRemove.indexOf(" ADD ");
  const setPart = (
    addIndex === -1 ? withoutRemove : withoutRemove.slice(0, addIndex)
  ).trim();
  const addPart = addIndex === -1 ? "" : withoutRemove.slice(addIndex + 5).trim();

  if (setPart.length > 0) {
    if (!setPart.startsWith("SET ")) {
      throw new Error(`FakeDynamo cannot apply the update: ${update}`);
    }
    for (const assignment of setPart.slice(4).split(",")) {
      const [target, expression] = assignment.split("=").map((part) => part.trim());
      if (target === undefined || expression === undefined) {
        throw new Error(`FakeDynamo cannot apply the assignment: ${assignment}`);
      }
      next[resolvePath(target, context)] = evaluateSetOperand(
        expression,
        next,
        context,
      );
    }
  }

  if (addPart.length > 0) {
    const [target, token] = addPart.split(/\s+/);
    if (target === undefined || token === undefined) {
      throw new Error(`FakeDynamo cannot apply the addition: ${addPart}`);
    }
    const attribute = resolvePath(target, context);
    const current = next[attribute];
    next[attribute] =
      (typeof current === "number" ? current : 0) +
      Number(resolveOperand(token, context));
  }

  for (const target of removePart.split(",")) {
    const path = target.trim();
    if (path.length === 0) continue;
    delete next[resolvePath(path, context)];
  }

  return next;
}

function evaluateSetOperand(
  expression: string,
  stored: Item,
  context: ExpressionContext,
): unknown {
  const sum = /^(\S+)\s*\+\s*(\S+)$/.exec(expression);
  if (sum) {
    const left = sum[1]!.startsWith(":")
      ? Number(resolveOperand(sum[1]!, context))
      : numeric(stored[resolvePath(sum[1]!, context)]);
    const right = sum[2]!.startsWith(":")
      ? Number(resolveOperand(sum[2]!, context))
      : numeric(stored[resolvePath(sum[2]!, context)]);
    return left + right;
  }
  return resolveOperand(expression, context);
}
/* eslint-enable @typescript-eslint/no-explicit-any */

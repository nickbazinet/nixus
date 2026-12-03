import type Stripe from "stripe";

/*
 * In-memory stand-in for the Stripe SDK. No test in this package reaches the
 * network, and there is no Stripe credential available to one: every behaviour
 * under test - signature verification, convergence, the catalog read, the
 * Checkout parameter set, promotion-code resolution - is exercised against this.
 *
 * The builders below construct only the fields this service reads, and cast once
 * at the boundary. That is deliberate: a hand-written literal of the real
 * `Stripe.Subscription` would be hundreds of fields of noise, and the fields that
 * matter would be invisible among them.
 */

export interface FakeStripeCall {
  readonly method: string;
  readonly params: unknown;
  readonly options?: unknown;
}

export function stripeProduct(args: {
  readonly id?: string;
  readonly metadata?: Readonly<Record<string, string>>;
}): Stripe.Product {
  return {
    id: args.id ?? "prod_test",
    object: "product",
    active: true,
    deleted: undefined,
    metadata: { ...(args.metadata ?? {}) },
  } as unknown as Stripe.Product;
}

export function stripePrice(args: {
  readonly id?: string;
  readonly lookupKey: string | null;
  readonly unitAmount?: number | null;
  readonly currency?: string;
  readonly interval?: string | null;
  readonly active?: boolean;
  /** PRICE metadata, which is where the trial length lives (AD-6). */
  readonly metadata?: Readonly<Record<string, string>>;
  /** A bare id reproduces the UNEXPANDED case the narrowing helper must refuse. */
  readonly product: Stripe.Product | string;
}): Stripe.Price {
  return {
    id: args.id ?? "price_test",
    object: "price",
    active: args.active ?? true,
    currency: args.currency ?? "cad",
    lookup_key: args.lookupKey,
    metadata: { ...(args.metadata ?? {}) },
    unit_amount: args.unitAmount === undefined ? 999 : args.unitAmount,
    recurring:
      args.interval === null ? null : { interval: args.interval ?? "month" },
    product: args.product,
  } as unknown as Stripe.Price;
}

export function stripeSubscription(args: {
  readonly id?: string;
  readonly customer?: string;
  readonly status: string;
  /** Unix seconds, ONE PER ITEM - `current_period_end` is not on the
   * subscription object. An empty array is the malformed case. */
  readonly periodEnds: readonly number[];
  readonly product: Stripe.Product;
  readonly metadata?: Readonly<Record<string, string>>;
  /** The items' Price interval; `month` when omitted, `null` for no recurrence. */
  readonly interval?: string | null;
}): Stripe.Subscription {
  return {
    id: args.id ?? "sub_test",
    object: "subscription",
    customer: args.customer ?? "cus_test",
    status: args.status,
    metadata: { ...(args.metadata ?? {}) },
    items: {
      object: "list",
      data: args.periodEnds.map((end, index) => ({
        id: `si_test_${index}`,
        object: "subscription_item",
        current_period_end: end,
        price: stripePrice({
          id: `price_item_${index}`,
          lookupKey: "classic_monthly_cad",
          interval: args.interval,
          product: args.product,
        }),
      })),
    },
  } as unknown as Stripe.Subscription;
}

export function stripeEvent(args: {
  readonly id?: string;
  readonly type: string;
  readonly created: number;
  readonly livemode?: boolean;
  readonly object: unknown;
}): Stripe.Event {
  return {
    id: args.id ?? "evt_test",
    object: "event",
    type: args.type,
    created: args.created,
    livemode: args.livemode ?? false,
    data: { object: args.object },
  } as unknown as Stripe.Event;
}

export function subscriptionEventObject(
  subscription: Stripe.Subscription,
): unknown {
  return subscription;
}

export function invoiceEventObject(subscriptionId: string | null): unknown {
  return {
    object: "invoice",
    id: "in_test",
    parent:
      subscriptionId === null
        ? null
        : { subscription_details: { subscription: subscriptionId } },
  };
}

export function checkoutSessionEventObject(args: {
  readonly subscription: string | null;
  readonly clientReferenceId?: string | null;
}): unknown {
  return {
    object: "checkout.session",
    id: "cs_test",
    subscription: args.subscription,
    client_reference_id: args.clientReferenceId ?? null,
  };
}

/**
 * Stripe rejects an `expand` path deeper than FOUR levels, and a list endpoint
 * prefixes every path with `data.` - so a path that is legal on `retrieve`
 * becomes illegal on `list`. The real API answers with a hard error and the
 * whole call fails; a fake that ignores `expand` lets that ship green, which is
 * exactly how a 5-level list path reached production once.
 */
const STRIPE_MAX_EXPAND_DEPTH = 4;

/** Shaped like a Stripe SDK error as far as this service reads one: `statusCode`. */
export function stripeError(statusCode: number, message = "stripe error"): Error {
  return Object.assign(new Error(message), { statusCode });
}

function assertExpandDepth(
  params: unknown,
  call: string,
  prefix = "",
): void {
  if (typeof params !== "object" || params === null) return;
  const expand = (params as { expand?: unknown }).expand;
  if (!Array.isArray(expand)) return;
  for (const path of expand) {
    if (typeof path !== "string") continue;
    const depth = `${prefix}${path}`.split(".").length;
    if (depth > STRIPE_MAX_EXPAND_DEPTH) {
      throw new Error(
        `You cannot expand more than ${STRIPE_MAX_EXPAND_DEPTH} levels of a property. Property: ${prefix}${path} (${call})`,
      );
    }
  }
}

export class FakeStripe {
  readonly calls: FakeStripeCall[] = [];

  private prices: Stripe.Price[] = [];
  private subscriptions: Stripe.Subscription[] = [];
  private promotionCodeIds = new Map<string, string>();
  private verified: Stripe.Event | Error = new Error("no event configured");
  private sessionUrl: string | null = "https://checkout.stripe.com/c/pay/cs_test";
  private sessions = new Map<string, string>();
  private sessionCount = 0;
  private portalUrl = "https://billing.stripe.com/p/session/test";
  private createdCustomerId = "cus_created";
  private failures = new Map<string, Error>();

  seedPrices(prices: readonly Stripe.Price[]): this {
    this.prices = [...prices];
    return this;
  }

  seedSubscriptions(subscriptions: readonly Stripe.Subscription[]): this {
    this.subscriptions = [...subscriptions];
    return this;
  }

  /** The Dashboard-facing code mapped to the PromotionCode object id, which is
   * what the `discounts` form takes. */
  seedPromotionCode(code: string, id: string): this {
    this.promotionCodeIds.set(code.toLowerCase(), id);
    return this;
  }

  seedVerifiedEvent(event: Stripe.Event | Error): this {
    this.verified = event;
    return this;
  }

  seedSessionUrl(url: string | null): this {
    this.sessionUrl = url;
    return this;
  }

  /** A Checkout Session's lifecycle: `open`, then `complete` or `expired`. */
  seedSession(id: string, status: "open" | "complete" | "expired"): this {
    this.sessions.set(id, status);
    return this;
  }

  sessionStatus(id: string): string | undefined {
    return this.sessions.get(id);
  }

  /** The id each `checkout.sessions.create` returns, in order: `cs_test_1`, ... */
  createdSessionId(index: number): string {
    return `cs_test_${index}`;
  }

  seedCreatedCustomerId(id: string): this {
    this.createdCustomerId = id;
    return this;
  }

  failOn(method: string, error: Error): this {
    this.failures.set(method, error);
    return this;
  }

  paramsOf(method: string): unknown {
    return this.calls.find((call) => call.method === method)?.params;
  }

  optionsOf(method: string): unknown {
    return this.calls.find((call) => call.method === method)?.options;
  }

  countOf(method: string): number {
    return this.calls.filter((call) => call.method === method).length;
  }

  private record(method: string, params: unknown, options?: unknown): void {
    this.calls.push({ method, params, options });
    const queued = this.failures.get(method);
    if (queued) throw queued;
  }

  /* Arrow properties throughout, so `this` is captured lexically from the method
   * body - the returned object is handed to code that destructures methods off
   * it, and a `function` member would lose the instance. */
  asStripe(): Stripe {
    return {
      webhooks: {
        constructEvent: (
          payload: unknown,
          header: unknown,
          secret: unknown,
          tolerance?: unknown,
        ): Stripe.Event => {
          this.record("webhooks.constructEvent", {
            payload,
            header,
            secret,
            tolerance,
          });
          if (this.verified instanceof Error) throw this.verified;
          return this.verified;
        },
      },
      prices: {
        list: async (params: unknown): Promise<{ data: Stripe.Price[] }> => {
          this.record("prices.list", params);
          return { data: [...this.prices] };
        },
      },
      promotionCodes: {
        list: async (params: {
          code?: string;
        }): Promise<{ data: { id: string }[] }> => {
          this.record("promotionCodes.list", params);
          const id = this.promotionCodeIds.get((params.code ?? "").toLowerCase());
          return { data: id === undefined ? [] : [{ id }] };
        },
      },
      subscriptions: {
        retrieve: async (
          id: string,
          params: unknown,
        ): Promise<Stripe.Subscription> => {
          this.record("subscriptions.retrieve", { id, params });
          assertExpandDepth(params, "subscriptions.retrieve");
          const found = this.subscriptions.find(
            (subscription) => subscription.id === id,
          );
          if (found === undefined) {
            throw new Error(`no such subscription: ${id}`);
          }
          return found;
        },
        list: async (params: {
          customer?: string;
        }): Promise<{ data: Stripe.Subscription[] }> => {
          this.record("subscriptions.list", params);
          assertExpandDepth(params, "subscriptions.list", "data.");
          return {
            data: this.subscriptions.filter(
              (subscription) => subscription.customer === params.customer,
            ),
          };
        },
      },
      customers: {
        create: async (
          params: unknown,
          options: unknown,
        ): Promise<{ id: string }> => {
          this.record("customers.create", params, options);
          return { id: this.createdCustomerId };
        },
      },
      checkout: {
        sessions: {
          create: async (
            params: unknown,
          ): Promise<{ id: string; url: string | null; status: string }> => {
            this.record("checkout.sessions.create", params);
            this.sessionCount += 1;
            const id = this.createdSessionId(this.sessionCount);
            this.sessions.set(id, "open");
            return { id, url: this.sessionUrl, status: "open" };
          },
          retrieve: async (id: string): Promise<{ id: string; status: string }> => {
            this.record("checkout.sessions.retrieve", { id });
            const status = this.sessions.get(id);
            if (status === undefined) throw stripeError(404, `No such checkout.session: ${id}`);
            return { id, status };
          },
          // Stripe refuses to expire a session that is not `open`.
          expire: async (id: string): Promise<{ id: string; status: string }> => {
            this.record("checkout.sessions.expire", { id });
            const status = this.sessions.get(id);
            if (status === undefined) throw stripeError(404, `No such checkout.session: ${id}`);
            if (status !== "open") {
              throw stripeError(400, "Only Checkout Sessions with a status of open can be expired.");
            }
            this.sessions.set(id, "expired");
            return { id, status: "expired" };
          },
        },
      },
      billingPortal: {
        sessions: {
          create: async (params: unknown): Promise<{ url: string }> => {
            this.record("billingPortal.sessions.create", params);
            return { url: this.portalUrl };
          },
        },
      },
    } as unknown as Stripe;
  }
}

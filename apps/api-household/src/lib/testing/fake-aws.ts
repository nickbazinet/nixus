import type { CognitoIdentityProviderClient } from "@aws-sdk/client-cognito-identity-provider";
import type { S3Client } from "@aws-sdk/client-s3";
import type { SSMClient } from "@aws-sdk/client-ssm";

/*
 * Stand-ins for the three non-DynamoDB clients this service uses, each recording
 * exactly what it was asked so a spec can assert the SHAPE of the call and not
 * just its effect - "WithDecryption was requested", "If-None-Match was `*`",
 * "AdminGetUser named this pool".
 *
 * Each throws on a command it was not taught, for the same reason the DynamoDB
 * fake does: a permissive stub would let a wrong call pass as a right one.
 */

/* eslint-disable @typescript-eslint/no-explicit-any */

export interface CapturedCall {
  readonly name: string;
  readonly input: Record<string, unknown>;
}

/** A fixed key, so every HMAC a spec computes is reproducible. */
export const TEST_INVITE_EMAIL_HMAC_KEY = "test-invite-email-hmac-key";

export class FakeSsm {
  readonly calls: CapturedCall[] = [];
  private error: Error | undefined;
  private value: string | undefined = TEST_INVITE_EMAIL_HMAC_KEY;

  failWith(error: Error): this {
    this.error = error;
    return this;
  }

  holdsNoValue(): this {
    this.value = undefined;
    return this;
  }

  async send(command: any): Promise<Record<string, unknown>> {
    this.calls.push({
      name: command.constructor.name,
      input: command.input as Record<string, unknown>,
    });
    if (this.error) throw this.error;
    return { Parameter: { Value: this.value } };
  }

  asSsmClient(): SSMClient {
    return this as unknown as SSMClient;
  }
}

export class FakeCognito {
  readonly calls: CapturedCall[] = [];
  private error: Error | undefined;
  private readonly users = new Map<
    string,
    { email?: string; verified: boolean }
  >();

  withVerifiedEmail(sub: string, email: string): this {
    this.users.set(sub, { email, verified: true });
    return this;
  }

  withUnverifiedEmail(sub: string, email: string): this {
    this.users.set(sub, { email, verified: false });
    return this;
  }

  withNoEmail(sub: string): this {
    this.users.set(sub, { verified: true });
    return this;
  }

  failWith(error: Error): this {
    this.error = error;
    return this;
  }

  async send(command: any): Promise<Record<string, unknown>> {
    this.calls.push({
      name: command.constructor.name,
      input: command.input as Record<string, unknown>,
    });
    if (this.error) throw this.error;

    const sub = (command.input as { Username?: string }).Username ?? "";
    const user = this.users.get(sub);
    if (user === undefined) {
      const error = new Error("User does not exist.");
      error.name = "UserNotFoundException";
      throw error;
    }

    const attributes: { Name: string; Value: string }[] = [
      { Name: "sub", Value: sub },
      { Name: "email_verified", Value: user.verified ? "true" : "false" },
    ];
    if (user.email !== undefined) {
      attributes.push({ Name: "email", Value: user.email });
    }
    return { Username: sub, UserAttributes: attributes };
  }

  asCognitoClient(): CognitoIdentityProviderClient {
    return this as unknown as CognitoIdentityProviderClient;
  }
}

export class FakeS3 {
  readonly calls: CapturedCall[] = [];
  private readonly objects = new Set<string>();
  private error: Error | undefined;

  seedObject(key: string): this {
    this.objects.add(key);
    return this;
  }

  failWith(error: Error): this {
    this.error = error;
    return this;
  }

  get putKeys(): string[] {
    return this.calls
      .filter((call) => call.name === "PutObjectCommand")
      .map((call) => String(call.input.Key));
  }

  async send(command: any): Promise<Record<string, unknown>> {
    const input = command.input as Record<string, unknown>;
    this.calls.push({ name: command.constructor.name, input });
    if (this.error) throw this.error;

    if (command.constructor.name !== "PutObjectCommand") {
      throw new Error(
        `FakeS3 received an unsupported command: ${command.constructor.name}`,
      );
    }

    const key = String(input.Key);
    // `If-None-Match: *` is create-only, exactly as S3 enforces it.
    if (input.IfNoneMatch === "*" && this.objects.has(key)) {
      throw preconditionFailed();
    }
    this.objects.add(key);
    return {};
  }

  asS3Client(): S3Client {
    return this as unknown as S3Client;
  }
}

export function preconditionFailed(): Error {
  const error = new Error("At least one of the pre-conditions you specified did not hold");
  error.name = "PreconditionFailed";
  Object.assign(error, { $metadata: { httpStatusCode: 412 } });
  return error;
}
/* eslint-enable @typescript-eslint/no-explicit-any */

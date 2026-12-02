import { describe, expect, it } from "vitest";

import en from "@/locales/en.json";
import fr from "@/locales/fr.json";
import {
  ACCOUNT_ERROR_CODES,
  HOUSEHOLD_ERROR_CODES,
  VALIDATION_FIELDS,
  VALIDATION_REASONS,
  type AccountErrorCode,
  type ValidationField,
  type ValidationReason,
} from "@nixus/shared";
import {
  chatAttachmentMessageKey,
  cloudProfileMessageKey,
  hostedAiIsRetryable,
  hostedAiMessageKey,
  hostedAiNeedsSignIn,
  isBillingError,
  isCloudProfileError,
  isHostedAiError,
  isHouseholdError,
  isSyncError,
  parseAppError,
  projectImageMessageKey,
  userAvatarMessageKey,
  type CloudProfileError,
  type HostedAiErrorCode,
  type SyncErrorCode,
} from "../appError";

const ALL_SYNC_CODES: SyncErrorCode[] = [
  "local_only",
  "not_entitled",
  "frozen",
  "account_mismatch",
  "owner_mismatch",
  "owner_malformed",
  "state_unavailable",
  "signed_out",
  "not_configured",
  "offline",
  "identity_rejected",
  "remote_missing",
  "install_collision",
  "forbidden",
  "credentials_expired",
  "remote_changed",
  "transport",
  "snapshot_build",
  "dataset_busy",
  "update_needed",
  "snapshot_invalid",
  "restore_failed",
  "profile_create_failed",
  "not_enabled",
  "no_pending_prompt",
  "actor_unavailable",
];

function syncError(code: string, overrides: Record<string, unknown> = {}) {
  return {
    type: "sync",
    code,
    message: "backend message",
    recoverable: true,
    ...overrides,
  };
}

const ALL_CODES: HostedAiErrorCode[] = [
  "validation",
  "unauthorized",
  "reauthentication_required",
  "premium_required",
  "payload_too_large",
  "quota_exhausted",
  "hosted_unavailable",
  "unsupported_encoding",
];

function hostedAi(code: string, overrides: Record<string, unknown> = {}) {
  return {
    type: "hosted_ai",
    code,
    message: "backend message",
    recoverable: true,
    ...overrides,
  };
}

describe("parseAppError narrows the hosted_ai envelope", () => {
  it("reads the code, message, and recoverable flag", () => {
    const parsed = parseAppError(hostedAi("quota_exhausted", { recoverable: true }));

    expect(isHostedAiError(parsed)).toBe(true);
    if (!isHostedAiError(parsed)) throw new Error("unreachable");

    expect(parsed.code).toBe("quota_exhausted");
    expect(parsed.message).toBe("backend message");
    expect(parsed.recoverable).toBe(true);
  });

  it("preserves an explicitly unrecoverable flag", () => {
    const parsed = parseAppError(hostedAi("validation", { recoverable: false }));

    expect(isHostedAiError(parsed) && parsed.recoverable).toBe(false);
  });

  it("accepts every code in the closed union", () => {
    for (const code of ALL_CODES) {
      const parsed = parseAppError(hostedAi(code));
      expect(isHostedAiError(parsed) && parsed.code, code).toBe(code);
    }
  });

  /* A server that gains a code this build has never heard of is still a hosted
   * failure; dropping it would restore the silent fall-through. */
  it("degrades an unrecognized code to hosted_unavailable rather than dropping it", () => {
    for (const unknown of ["teapot", "", "VALIDATION", "123"]) {
      const parsed = parseAppError(hostedAi(unknown));
      expect(isHostedAiError(parsed)).toBe(true);
      expect(isHostedAiError(parsed) && parsed.code, unknown).toBe(
        "hosted_unavailable"
      );
    }
  });

  it("degrades a missing or non-string code the same way", () => {
    for (const raw of [undefined, null, 42, {}]) {
      const parsed = parseAppError({
        type: "hosted_ai",
        code: raw,
        message: "m",
      });
      expect(isHostedAiError(parsed) && parsed.code).toBe("hosted_unavailable");
    }
  });

  it("leaves the other AppError variants untouched", () => {
    for (const type of [
      "validation",
      "database",
      "ai_service",
      "auth",
      "file",
      "not_configured",
      "invalid_credentials",
      "unavailable",
    ]) {
      const parsed = parseAppError({ type, message: "m" });
      expect(isHostedAiError(parsed)).toBe(false);
      expect(parsed.type).toBe(type);
      expect(parsed.message).toBe("m");
    }
  });

  it("survives a non-object rejection without throwing", () => {
    expect(parseAppError("boom")).toEqual({ type: undefined, message: "boom" });
    expect(parseAppError(null)).toEqual({ type: undefined, message: undefined });
    expect(parseAppError(undefined)).toEqual({
      type: undefined,
      message: undefined,
    });
    expect(parseAppError(7)).toEqual({ type: undefined, message: undefined });
  });
});

describe("parseAppError narrows the sync envelope", () => {
  it("reads the code, message, and recoverable flag", () => {
    const parsed = parseAppError(syncError("offline"));

    expect(isSyncError(parsed)).toBe(true);
    if (!isSyncError(parsed)) throw new Error("unreachable");

    expect(parsed.code).toBe("offline");
    expect(parsed.message).toBe("backend message");
    expect(parsed.recoverable).toBe(true);
  });

  it("preserves an explicitly unrecoverable flag", () => {
    const parsed = parseAppError(syncError("account_mismatch", { recoverable: false }));

    expect(isSyncError(parsed) && parsed.recoverable).toBe(false);
  });

  it("accepts every code the backend can send", () => {
    for (const code of ALL_SYNC_CODES) {
      const parsed = parseAppError(syncError(code));
      expect(isSyncError(parsed) && parsed.code, code).toBe(code);
    }
  });

  /* A newer backend's failure is still a sync failure; dropping the code would restore
   * the silent generic message this module exists to remove. */
  it("degrades an unrecognized, missing or non-string code to transport", () => {
    for (const raw of ["teapot", "", "OFFLINE", undefined, null, 42, {}]) {
      const parsed = parseAppError({ type: "sync", code: raw, message: "m" });
      expect(isSyncError(parsed)).toBe(true);
      expect(isSyncError(parsed) && parsed.code).toBe("transport");
    }
  });

  it("is not confused with the hosted-AI envelope", () => {
    const sync = parseAppError(syncError("frozen"));
    const hosted = parseAppError(hostedAi("quota_exhausted"));

    expect(isHostedAiError(sync)).toBe(false);
    expect(isSyncError(hosted)).toBe(false);
  });
});

describe("hosted-AI message keys exist in both locales", () => {
  it("maps every code to a distinct key", () => {
    const keys = ALL_CODES.map(hostedAiMessageKey);
    expect(new Set(keys).size).toBe(ALL_CODES.length);
  });

  /* A missing key renders the raw key string to the user, which is worse than the
   * generic message it replaced. */
  it("resolves every key in en and fr", () => {
    const enKeys = en as Record<string, string>;
    const frKeys = fr as Record<string, string>;

    for (const code of ALL_CODES) {
      const key = hostedAiMessageKey(code);
      expect(enKeys[key], `${key} missing from en`).toBeTruthy();
      expect(frKeys[key], `${key} missing from fr`).toBeTruthy();
      expect(enKeys[key]).not.toBe(frKeys[key]);
    }
  });
});

describe("retry and sign-in affordances match the closed table", () => {
  /* Offering "try again" for these four invites the user to repeat something that
   * cannot succeed: the request itself, its size, its encoding, or a grant that only
   * a fresh sign-in can reissue. */
  it("never offers a retry for validation, size, encoding, or reauthentication", () => {
    for (const code of [
      "validation",
      "payload_too_large",
      "unsupported_encoding",
      "reauthentication_required",
    ] as HostedAiErrorCode[]) {
      expect(hostedAiIsRetryable(code), code).toBe(false);
    }
  });

  it("offers a retry for the transient and entitlement classes", () => {
    for (const code of [
      "unauthorized",
      "premium_required",
      "quota_exhausted",
      "hosted_unavailable",
    ] as HostedAiErrorCode[]) {
      expect(hostedAiIsRetryable(code), code).toBe(true);
    }
  });

  it("routes only the auth-layer codes to a sign-in affordance", () => {
    const needsSignIn = ALL_CODES.filter(hostedAiNeedsSignIn);
    expect(needsSignIn).toEqual(["unauthorized", "reauthentication_required"]);
  });

  it("classifies every code exhaustively", () => {
    for (const code of ALL_CODES) {
      expect(typeof hostedAiIsRetryable(code)).toBe("boolean");
      expect(typeof hostedAiNeedsSignIn(code)).toBe("boolean");
      expect(hostedAiMessageKey(code)).toMatch(/^hostedAi\./);
    }
  });
});

describe("chatAttachmentMessageKey", () => {
  const REASONS = [
    "attachment_unsupported_type",
    "attachment_empty",
    "attachment_too_large",
    "attachment_unreadable",
  ] as const;

  it("maps every Rust refusal reason to a key that exists in both locales", () => {
    for (const field of REASONS) {
      const key = chatAttachmentMessageKey({
        type: "validation",
        message: "refused",
        field,
      });

      expect(key, field).not.toBeNull();
      expect((en as Record<string, string>)[key!], field).toBeTruthy();
      expect((fr as Record<string, string>)[key!], field).toBeTruthy();
    }
  });

  it("gives each reason its own key", () => {
    const keys = REASONS.map((field) =>
      chatAttachmentMessageKey({ type: "validation", message: "m", field })
    );

    expect(new Set(keys).size).toBe(REASONS.length);
  });

  /* A validation error about some other field is a different problem, and claiming it as an
   * attachment refusal would show attachment copy for, say, a bad category name. */
  it("ignores a validation error about another field", () => {
    expect(
      chatAttachmentMessageKey({
        type: "validation",
        message: "m",
        field: "category_name",
      })
    ).toBeNull();
    expect(
      chatAttachmentMessageKey({ type: "validation", message: "m" })
    ).toBeNull();
  });

  /* A plain-object lookup inherits from Object.prototype, so these `field` values resolve to
   * functions rather than undefined and would sail past a `?? null` fallback into `t()`. */
  it("ignores inherited prototype keys", () => {
    for (const field of [
      "constructor",
      "toString",
      "hasOwnProperty",
      "valueOf",
      "__proto__",
      "isPrototypeOf",
      "propertyIsEnumerable",
      "toLocaleString",
    ]) {
      expect(
        chatAttachmentMessageKey({ type: "validation", message: "m", field }),
        field
      ).toBeNull();
    }
  });

  it("ignores every non-validation rejection shape", () => {
    for (const error of [
      { type: "hosted_ai", code: "quota_exhausted", field: "attachment_empty" },
      { type: "not_configured" },
      "attachment_empty",
      null,
      undefined,
    ]) {
      expect(chatAttachmentMessageKey(error)).toBeNull();
    }
  });
});

describe("userAvatarMessageKey", () => {
  /* The six shared literals come from `projects/image.rs`, which `avatar_store::derive_from_file`
   * reuses rather than forking; the seventh comes from `avatar_store::UNPROCESSABLE`. Pinned here
   * because the Rust side pins the same strings — a rename on either side otherwise compiles,
   * ships, and silently degrades every refusal to the generic fallback. */
  const RUST_FIELDS = [
    "project_image_unsupported_type",
    "project_image_empty",
    "project_image_too_large",
    "project_image_unreadable",
    "project_image_content_mismatch",
    "project_image_dimensions",
    "user_avatar_unprocessable",
  ] as const;

  it.each(RUST_FIELDS)("maps %s to profile-owned copy that exists in both locales", (field) => {
    const key = userAvatarMessageKey({ type: "validation", message: "m", field });

    expect(key, `${field} is unmapped`).not.toBeNull();
    expect(key?.startsWith("profile.avatar."), `${field} maps outside profile copy`).toBe(true);
    expect((en as Record<string, string>)[key as string], `${key} missing in en`).toBeTruthy();
    expect((fr as Record<string, string>)[key as string], `${key} missing in fr`).toBeTruthy();
  });

  /* Two causes collapsing onto one key would give the user one sentence for two different next
   * actions, which is exactly what the separate Rust fields exist to prevent. */
  it("gives every cause a distinct key", () => {
    const keys = RUST_FIELDS.map((field) =>
      userAvatarMessageKey({ type: "validation", message: "m", field })
    );

    expect(new Set(keys).size).toBe(RUST_FIELDS.length);
  });

  /* The project map and the avatar map read the same fields and must NOT return the same copy:
   * "project image" is the wrong noun on the profile page. */
  it("does not reuse project-image copy for the shared fields", () => {
    for (const field of RUST_FIELDS.filter((f) => f.startsWith("project_image_"))) {
      const error = { type: "validation", message: "m", field };

      expect(userAvatarMessageKey(error)).not.toBe(projectImageMessageKey(error));
    }
  });

  /* `project_id` belongs to the project write path's archived-goal guard. An avatar upload has no
   * project, so mapping it here would render copy about a goal the user was never editing. */
  it("returns null for a field this surface cannot cause", () => {
    for (const field of ["project_id", "attachment_empty", "cognito_sub", "unknown"]) {
      expect(userAvatarMessageKey({ type: "validation", message: "m", field }), field).toBeNull();
    }
  });

  it("ignores inherited prototype keys", () => {
    for (const field of [
      "constructor",
      "toString",
      "hasOwnProperty",
      "valueOf",
      "__proto__",
      "isPrototypeOf",
    ]) {
      expect(
        userAvatarMessageKey({ type: "validation", message: "m", field }),
        field
      ).toBeNull();
    }
  });

  it("ignores every non-validation rejection shape", () => {
    for (const error of [
      { type: "auth", message: "signed out", field: "user_avatar_unprocessable" },
      { type: "database", message: "locked" },
      "user_avatar_unprocessable",
      null,
      undefined,
    ]) {
      expect(userAvatarMessageKey(error)).toBeNull();
    }
  });
});

describe("parseAppError narrows the cloud_profile envelope", () => {
  it("keeps a known code, field and reason", () => {
    const parsed = parseAppError({
      type: "cloud_profile",
      code: "validation",
      message: "A profile field was refused.",
      field: "birth_date",
      reason: "too_young",
      recoverable: true,
    });
    expect(isCloudProfileError(parsed)).toBe(true);
    expect(parsed).toEqual({
      type: "cloud_profile",
      code: "validation",
      message: "A profile field was refused.",
      field: "birth_date",
      reason: "too_young",
      recoverable: true,
    });
  });

  it("degrades an unknown code to unavailable and unknown members to null", () => {
    const parsed = parseAppError({
      type: "cloud_profile",
      code: "brand_new_code",
      message: "x",
      field: "constructor",
      reason: "toString",
    });
    expect(parsed).toEqual({
      type: "cloud_profile",
      code: "unavailable",
      message: "x",
      field: null,
      reason: null,
      recoverable: true,
    });
  });

  it("is distinct from the hosted_ai and sync narrowings", () => {
    const parsed = parseAppError({
      type: "cloud_profile",
      code: "reauthentication_required",
      message: "x",
      recoverable: true,
    });
    expect(isHostedAiError(parsed)).toBe(false);
    expect(isSyncError(parsed)).toBe(false);
  });
});

describe("parseAppError narrows the household envelope (HD-12)", () => {
  it("keeps every code of the closed union and never falls through to the generic shape", () => {
    for (const code of HOUSEHOLD_ERROR_CODES) {
      const parsed = parseAppError({
        type: "household",
        code,
        message: "A household request was refused.",
        recoverable: false,
      });
      expect(isHouseholdError(parsed)).toBe(true);
      expect(parsed).toEqual({
        type: "household",
        code,
        message: "A household request was refused.",
        recoverable: code === "rate_limited",
      });
      // The generic fall-through is what this module exists to remove: a household refusal
      // must never arrive with only `{ type, message }`.
      expect(Object.keys(parsed).sort()).toEqual([
        "code",
        "message",
        "recoverable",
        "type",
      ]);
    }
  });

  it("derives recoverable from the contract, not from the backend's flag", () => {
    // `rate_limited` recovers on a retry even when the envelope claims it does not …
    expect(
      parseAppError({
        type: "household",
        code: "rate_limited",
        message: "Too many requests.",
        recoverable: false,
      }),
    ).toEqual({
      type: "household",
      code: "rate_limited",
      message: "Too many requests.",
      recoverable: true,
    });

    // … and `premium_required` never does, however the envelope is flagged: offering a retry
    // for a plan limitation would be a lie (billing AD-12).
    expect(
      parseAppError({
        type: "household",
        code: "premium_required",
        message: "This plan does not include household net worth.",
        recoverable: true,
      }),
    ).toMatchObject({ code: "premium_required", recoverable: false });
  });

  it("reports an unknown code as null rather than as a neighbouring household claim", () => {
    const parsed = parseAppError({
      type: "household",
      code: "household_imploded",
      message: "x",
    });
    expect(isHouseholdError(parsed)).toBe(true);
    expect(parsed).toEqual({
      type: "household",
      code: null,
      message: "x",
      // Nothing better to read for a code this build does not know, so the envelope's own
      // flag is honoured — and it defaults to recoverable when absent.
      recoverable: true,
    });
    // Specifically NOT any of these, each of which would make a false claim about the user.
    for (const wrong of ["not_member", "premium_required", "household_full"]) {
      expect((parsed as { code: string | null }).code).not.toBe(wrong);
    }
  });

  it("is distinct from every other narrowing", () => {
    const parsed = parseAppError({
      type: "household",
      code: "household_read_only",
      message: "x",
      recoverable: false,
    });
    expect(isHostedAiError(parsed)).toBe(false);
    expect(isSyncError(parsed)).toBe(false);
    expect(isBillingError(parsed)).toBe(false);
    expect(isCloudProfileError(parsed)).toBe(false);
    // And a sync failure is not a household one: `household_requires_sync` is about a
    // household, while a transport fault is not.
    expect(
      isHouseholdError(
        parseAppError({ type: "sync", code: "offline", message: "x" }),
      ),
    ).toBe(false);
  });
});

describe("cloudProfileMessageKey", () => {
  function error(
    code: AccountErrorCode,
    field: ValidationField | null = null,
    reason: ValidationReason | null = null,
  ): CloudProfileError {
    return {
      type: "cloud_profile",
      code,
      message: "a fixed support sentence",
      field,
      reason,
      recoverable: true,
    };
  }

  /**
   * The whole closed union, crossed with every field and reason the contract defines. This is
   * what makes "every code maps to a key that exists in both locales" a fact rather than a claim:
   * a reason added to `account.ts` fails here until its EN and FR copy is written.
   */
  it("resolves a key present in both locales for every code, field and reason", () => {
    const resolved = new Set<string>();

    for (const code of ACCOUNT_ERROR_CODES) {
      const keys = [error(code), error(code, null, null)].map(
        cloudProfileMessageKey,
      );
      for (const field of VALIDATION_FIELDS) {
        for (const reason of VALIDATION_REASONS) {
          keys.push(cloudProfileMessageKey(error(code, field, reason)));
        }
      }

      for (const key of keys) {
        expect(key, `${code} resolved an empty key`).toBeTruthy();
        expect(key.startsWith("profile.errors."), `${code} -> ${key}`).toBe(
          true,
        );
        expect(en[key as keyof typeof en], `${key} missing in en.json`).toBeTruthy();
        expect(fr[key as keyof typeof fr], `${key} missing in fr.json`).toBeTruthy();
        resolved.add(key);
      }
    }

    // Every shipped key is reachable: an orphan is copy no refusal can ever show.
    const shipped = Object.keys(en).filter((key) =>
      key.startsWith("profile.errors."),
    );
    expect([...resolved].sort()).toEqual(shipped.sort());
  });

  it("keys a non-validation code by the code alone", () => {
    expect(cloudProfileMessageKey(error("unauthorized"))).toBe(
      "profile.errors.unauthorized",
    );
    expect(cloudProfileMessageKey(error("version_conflict"))).toBe(
      "profile.errors.versionConflict",
    );
    // A field and reason that arrived alongside a non-validation code are ignored, not blended in.
    expect(
      cloudProfileMessageKey(error("unavailable", "birth_date", "too_young")),
    ).toBe("profile.errors.unavailable");
  });

  it("keys a validation by its reason, and falls back when the reason is absent", () => {
    expect(
      cloudProfileMessageKey(error("validation", "birth_date", "in_future")),
    ).toBe("profile.errors.validation.inFuture");
    expect(cloudProfileMessageKey(error("validation", "birth_date", null))).toBe(
      "profile.errors.validation.generic",
    );
    expect(cloudProfileMessageKey(error("validation", null, null))).toBe(
      "profile.errors.validation.generic",
    );
  });

  /**
   * The one field-specific override. The reason-only sentence ("that entry is required") would be
   * read as a bug on a currency the user never touched, because what the server refuses is a
   * bracket left without one.
   */
  it("prefers the field-specific key where the reason alone would mislead", () => {
    expect(
      cloudProfileMessageKey(
        error("validation", "income_bracket_currency", "required"),
      ),
    ).toBe("profile.errors.validation.incomeBracketCurrencyRequired");
    expect(
      cloudProfileMessageKey(error("validation", "first_name", "required")),
    ).toBe("profile.errors.validation.required");
  });
});

describe("userAvatarMessageKey reads a cloud_profile refusal", () => {
  function cloudProfile(
    code: string,
    field: string | null = null,
    reason: string | null = null,
  ): unknown {
    return {
      type: "cloud_profile",
      code,
      message: "a fixed support sentence",
      field,
      reason,
      recoverable: true,
    };
  }

  it("maps the server refusals that are about the picture itself", () => {
    expect(userAvatarMessageKey(cloudProfile("unsupported_media"))).toBe(
      "profile.avatar.unsupportedType",
    );
    expect(userAvatarMessageKey(cloudProfile("payload_too_large"))).toBe(
      "profile.avatar.tooLarge",
    );
    expect(
      userAvatarMessageKey(
        cloudProfile("validation", "data", "dimensions_exceeded"),
      ),
    ).toBe("profile.avatar.dimensions");
    expect(
      userAvatarMessageKey(cloudProfile("validation", "data", "invalid_format")),
    ).toBe("profile.avatar.unreadable");
  });

  it("returns null for a refusal that is about the request rather than the file", () => {
    for (const error of [
      cloudProfile("reauthentication_required"),
      cloudProfile("unauthorized"),
      cloudProfile("version_conflict"),
      cloudProfile("rate_limited"),
      cloudProfile("unavailable"),
      // A refused demographic field is not a picture problem, even with the same reason.
      cloudProfile("validation", "birth_date", "invalid_format"),
      cloudProfile("validation", "data", "required"),
      cloudProfile("validation", "data", null),
      cloudProfile("validation", null, "dimensions_exceeded"),
    ]) {
      expect(userAvatarMessageKey(error)).toBeNull();
    }
  });

  /**
   * The local half still works: one photo-picker click can be refused by either validator, and
   * both must reach the same profile-owned copy (H7).
   */
  it("still maps the local validator's refusals", () => {
    expect(
      userAvatarMessageKey({
        type: "validation",
        field: "project_image_too_large",
      }),
    ).toBe("profile.avatar.tooLarge");
  });
});

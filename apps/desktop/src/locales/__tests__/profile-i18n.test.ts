import { describe, expect, it } from "vitest";
import enLocale from "../en.json";
import frLocale from "../fr.json";

const en = enLocale as Record<string, string>;
const fr = frLocale as Record<string, string>;

const PROFILE_PREFIX = "profile.";

const REQUIRED_KEYS = [
  "profile.accountMenu",
  "profile.accountMenuTier",
  "profile.loading",
  "profile.localAccountMenu",
  "profile.signedInAs",
  "profile.tier.free",
  "profile.tier.classic",
  "profile.tier.advance",
  "profile.signOut",
  "profile.sessionExpired",
  "profile.sessionExpiredAction",
  "profile.sessionEnded",
  "profile.menuItem",
  "profile.title",
  "profile.email",
  "profile.signInRequiredTitle",
  "profile.signInRequiredBody",
  "profile.firstName",
  "profile.lastName",
  "profile.birthDate",
  "profile.birthDatePlaceholder",
  "profile.birthDateClear",
  "profile.country",
  "profile.countryPlaceholder",
  "profile.countryUnset",
  "profile.subdivision",
  "profile.subdivisionPlaceholder",
  "profile.subdivisionUnset",
  "profile.incomeBracket",
  "profile.incomeBracketPlaceholder",
  "profile.incomeBracketUnset",
  "profile.incomeBracketCurrency",
  "profile.incomeBracketCurrencyPlaceholder",
  "profile.incomeBracketCurrencyUnset",
  "profile.incomeBracketCurrencyRequired",
  "profile.bracketUnder50k",
  "profile.bracket50k99k",
  "profile.bracket100k149k",
  "profile.bracket150k249k",
  "profile.bracket250kPlus",
  "profile.saving",
  "profile.tfsaAccumulatedLimit",
  "profile.tfsaAccumulatedLimitCaption",
  "profile.tfsaAccumulatedLimitNote",
  "profile.avatar.label",
  "profile.avatar.alt",
  "profile.avatar.addAction",
  "profile.avatar.replaceAction",
  "profile.avatar.uploading",
  "profile.avatar.hint",
  "profile.avatar.filterName",
  "profile.avatar.saveFailed",
  "profile.avatar.unsupportedType",
  "profile.avatar.empty",
  "profile.avatar.tooLarge",
  "profile.avatar.unreadable",
  "profile.avatar.contentMismatch",
  "profile.avatar.dimensions",
  "profile.avatar.unprocessable",
  "profile.errors.unauthorized",
  "profile.errors.reauthenticationRequired",
  "profile.errors.versionConflict",
  "profile.errors.payloadTooLarge",
  "profile.errors.unsupportedMedia",
  "profile.errors.rateLimited",
  "profile.errors.unavailable",
  "profile.errors.validation.generic",
  "profile.errors.validation.invalidType",
  "profile.errors.validation.invalidFormat",
  "profile.errors.validation.required",
  "profile.errors.validation.notAllowed",
  "profile.errors.validation.inFuture",
  "profile.errors.validation.tooYoung",
  "profile.errors.validation.tooOld",
  "profile.errors.validation.requiresCountry",
  "profile.errors.validation.noSubdivisions",
  "profile.errors.validation.dimensionsExceeded",
  "profile.errors.validation.unknownField",
  "profile.errors.validation.incomeBracketCurrencyRequired",
  "profile.localDescription",
  "profile.cloud.reauthTitle",
  "profile.cloud.reauthBody",
  "profile.cloud.reauthAction",
  "profile.cloud.offlineNoCopyTitle",
  "profile.cloud.offlineNoCopyBody",
  "profile.cloud.offlineNotice",
  "profile.consent.title",
  "profile.consent.body",
  "profile.consent.accept",
  "profile.consent.decline",
  "profile.consent.pending",
  "profile.consent.failed",
  "profile.v2.consentEyebrow",
  "profile.validation.birthDateFormat",
  "profile.validation.birthDateFuture",
  "profile.validation.birthDateTooYoung",
  "profile.validation.birthDateTooOld",
  "profile.validation.countryNotAllowed",
  "profile.validation.subdivisionRequiresCountry",
  "profile.validation.subdivisionUnavailable",
  "profile.validation.subdivisionNotAllowed",
  "profile.validation.incomeBracketNotAllowed",
  "profile.validation.incomeCurrencyNotAllowed",
  "profile.validation.generic",
] as const;

/**
 * Every (field, reason) pair the Rust validator can refuse with, as `profileValidationMessageKey`
 * maps them. The enforcement side is `profile_store::validate_fields_at`, whose refusals carry only
 * a field and a reason now — the message is a fixed sentence that never reaches the user (AD-12) —
 * so this list is what proves each cause reaches its own localized wording instead of collapsing
 * into the generic fallback.
 */
const VALIDATION_REFUSAL_KEYS = [
  "profile.validation.birthDateFormat",
  "profile.validation.birthDateFuture",
  "profile.validation.birthDateTooYoung",
  "profile.validation.birthDateTooOld",
  "profile.validation.countryNotAllowed",
  "profile.validation.subdivisionRequiresCountry",
  "profile.validation.subdivisionUnavailable",
  "profile.validation.subdivisionNotAllowed",
  "profile.validation.incomeBracketNotAllowed",
  "profile.validation.incomeCurrencyNotAllowed",
  "profile.incomeBracketCurrencyRequired",
  "profile.validation.generic",
] as const;

/**
 * Every `profile.errors.*` key, as `cloudProfileMessageKey` resolves them. Declared here so the
 * parity and no-orphan assertions above cover the cloud-profile catalog too; the exhaustive
 * code x field x reason sweep that proves the mapper reaches each one lives in
 * `lib/__tests__/appError.test.ts`.
 */
const CLOUD_PROFILE_ERROR_KEYS = REQUIRED_KEYS.filter((key) =>
  key.startsWith("profile.errors."),
);

/**
 * The Nixus Cloud lifecycle copy `/profile` branches on (AD-7) and AD-8's consent prompt. Declared
 * so the parity and no-orphan assertions cover them, and so the AD-16 brand rule and the AD-12
 * no-value rule below sweep them rather than only the refusal catalog.
 */
const CLOUD_LIFECYCLE_KEYS = REQUIRED_KEYS.filter(
  (key) =>
    key.startsWith("profile.cloud.") || key.startsWith("profile.consent."),
);

/**
 * Every `field` a profile-picture refusal can carry, as `userAvatarMessageKey` maps them. The
 * enforcement side is `avatar_store::derive_from_file`, which reuses `projects/image.rs` — so this
 * list is what proves the shared validator's seven causes each reach profile-owned copy rather
 * than collapsing into the generic fallback.
 */
const AVATAR_REFUSAL_KEYS = [
  "profile.avatar.unsupportedType",
  "profile.avatar.empty",
  "profile.avatar.tooLarge",
  "profile.avatar.unreadable",
  "profile.avatar.contentMismatch",
  "profile.avatar.dimensions",
  "profile.avatar.unprocessable",
] as const;

const TIER_COPY_KEYS = [
  "profile.tier.free",
  "profile.tier.classic",
  "profile.tier.advance",
] as const;

/**
 * The bracket is a range label, not a monetary amount, and the currency is a separate field — a
 * symbol baked into a label would contradict whatever the user picked in the currency select.
 */
const BRACKET_LABEL_KEYS = [
  "profile.bracketUnder50k",
  "profile.bracket50k99k",
  "profile.bracket100k149k",
  "profile.bracket150k249k",
  "profile.bracket250kPlus",
] as const;

/**
 * Two of these are `aria-label` values, which is exactly why they are declared here: a missing
 * accessible name is invisible in review and in the UI, and only a screen-reader user pays for it.
 */
const ARIA_LABEL_KEYS = [
  "profile.accountMenu",
  "profile.accountMenuTier",
  "profile.loading",
  "profile.localAccountMenu",
  "profile.sessionExpiredAction",
  "profile.avatar.alt",
] as const;

const PLACEHOLDER_KEYS = [
  ["profile.accountMenu", ["{{email}}"]],
  ["profile.tfsaAccumulatedLimitCaption", ["{{year}}"]],
] as const;

/**
 * Pending-state copy uses the single-character ellipsis, not three periods. A mixed convention is
 * invisible in review and permanent once shipped.
 */
const ELLIPSIS_KEYS = [
  "profile.loading",
  "profile.saving",
  "profile.avatar.uploading",
  "profile.consent.pending",
] as const;

function profileKeys(locale: Record<string, string>): string[] {
  return Object.keys(locale).filter((key) => key.startsWith(PROFILE_PREFIX));
}

describe("profile menu i18n", () => {
  it.each(REQUIRED_KEYS)("defines %s in both locales with a value", (key) => {
    expect(en[key], `${key} missing in en.json`).toBeTruthy();
    expect(fr[key], `${key} missing in fr.json`).toBeTruthy();
  });

  it("has no profile key present in one locale but not the other", () => {
    const enKeys = profileKeys(en);
    const frKeys = profileKeys(fr);

    expect(enKeys.length).toBeGreaterThan(0);
    expect(enKeys.filter((k) => !frKeys.includes(k))).toEqual([]);
    expect(frKeys.filter((k) => !enKeys.includes(k))).toEqual([]);
  });

  it("declares every profile key it ships", () => {
    // ProfileMenu, routes/profile.tsx, components/profile/SignInRequired.tsx, and
    // components/profile/ProfileForm.tsx are the consumers — plus
    // components/financial-health/TfsaRoomPanel.tsx, which reuses the three
    // profile.tfsa* keys verbatim now that the figure lives on the guidance surfaces,
    // so an orphaned key here is copy the UI can never show — and an undeclared one escapes every
    // assertion above.
    const declared = [...REQUIRED_KEYS].sort();

    expect(profileKeys(en).sort()).toEqual(declared);
    expect(profileKeys(fr).sort()).toEqual(declared);
  });

  it.each(ARIA_LABEL_KEYS)(
    "gives %s a non-empty accessible name in both locales",
    (key) => {
      expect(en[key]?.trim(), `${key} is blank in en.json`).toBeTruthy();
      expect(fr[key]?.trim(), `${key} is blank in fr.json`).toBeTruthy();
    },
  );

  it.each(PLACEHOLDER_KEYS)(
    "keeps every interpolation placeholder of %s in both locales",
    (key, placeholders) => {
      for (const placeholder of placeholders) {
        expect(en[key], `${key} lost ${placeholder} in en.json`).toContain(
          placeholder,
        );
        expect(fr[key], `${key} lost ${placeholder} in fr.json`).toContain(
          placeholder,
        );
      }
    },
  );

  it.each(ELLIPSIS_KEYS)("spells %s with a single-character ellipsis", (key) => {
    for (const [locale, name] of [
      [en, "en.json"],
      [fr, "fr.json"],
    ] as const) {
      expect(locale[key], `${key} missing in ${name}`).toBeTruthy();
      expect(locale[key], `${key} uses "..." in ${name}`).not.toContain("...");
      expect(locale[key], `${key} lost its ellipsis in ${name}`).toContain(
        "\u2026",
      );
    }
  });

  it("retires profile.signIn from both locales (Story 35.5)", () => {
    // The account menu's cloud entry point moved to the `datasets.*` namespace once Story 35.3 made
    // it unconditionally "Migrate to Nixus Cloud" in a local profile. A survivor here is copy no
    // component reads, and the declared-keys assertion above is what would drift with it.
    expect(en["profile.signIn"]).toBeUndefined();
    expect(fr["profile.signIn"]).toBeUndefined();
  });

  it.each(BRACKET_LABEL_KEYS)("gives %s a currency-free label in both locales", (key) => {
    for (const [locale, name] of [
      [en, "en.json"],
      [fr, "fr.json"],
    ] as const) {
      expect(locale[key], `${key} missing in ${name}`).toBeTruthy();
      for (const symbol of ["$", "€", "£", "¥", "CAD", "USD"]) {
        expect(locale[key], `${key} embeds ${symbol} in ${name}`).not.toContain(
          symbol,
        );
      }
    }
  });

  it("ships exactly the five allow-listed bracket labels", () => {
    const bracketKeys = profileKeys(en).filter((key) =>
      key.startsWith("profile.bracket"),
    );
    expect(bracketKeys.sort()).toEqual([...BRACKET_LABEL_KEYS].sort());
  });

  it("labels the TFSA figure as accumulated room, never as available or remaining (AC #2)", () => {
    // Nixus tracks balances, not contributions, so remaining room is not
    // computable. The label is the one place a user could misread the figure as
    // spendable headroom, so the forbidden words are asserted, not reviewed.
    expect(en["profile.tfsaAccumulatedLimit"]).toContain("accumulated");
    expect(fr["profile.tfsaAccumulatedLimit"]).toContain("accumulés");

    for (const [locale, name] of [
      [en, "en.json"],
      [fr, "fr.json"],
    ] as const) {
      const label = locale["profile.tfsaAccumulatedLimit"].toLowerCase();
      for (const word of [
        "available",
        "remaining",
        "restants",
        "disponibles",
      ]) {
        expect(label, `label says "${word}" in ${name}`).not.toContain(word);
      }
    }
  });

  it("negates remaining room in the caption and disclaims tracking in the note (AC #2)", () => {
    expect(en["profile.tfsaAccumulatedLimitCaption"]).toContain(
      "not your remaining room",
    );
    expect(fr["profile.tfsaAccumulatedLimitCaption"]).toContain(
      "droits restants",
    );
    expect(en["profile.tfsaAccumulatedLimitNote"]).toContain(
      "does not track your contributions or withdrawals",
    );
    expect(fr["profile.tfsaAccumulatedLimitNote"]).toContain(
      "ne suit pas vos cotisations ni vos retraits",
    );
  });

  it.each(TIER_COPY_KEYS)("defines %s in both locales with a value", (key) => {
    expect(en[key], `${key} missing in en.json`).toBeTruthy();
    expect(fr[key], `${key} missing in fr.json`).toBeTruthy();
  });

  it("keeps every tier label inside its copy ceiling", () => {
    for (const key of TIER_COPY_KEYS) {
      expect(en[key].length).toBeLessThanOrEqual(20);
      expect(fr[key].length).toBeLessThanOrEqual(20);
    }
  });

  it("names the three tiers distinctly within each locale", () => {
    for (const locale of [en, fr]) {
      const labels = TIER_COPY_KEYS.map((key) => locale[key]);
      expect(new Set(labels).size).toBe(labels.length);
    }
  });

  it.each(TIER_COPY_KEYS)("makes no usage or quota claim in %s", (key) => {
    // Request counts and limits are deliberately absent from the IPC boundary, so copy that implied
    // one could never be made true. Asserted rather than reviewed because a well-meaning "3 of 200
    // requests left" edit here reads as an improvement.
    for (const [locale, name] of [
      [en, "en.json"],
      [fr, "fr.json"],
    ] as const) {
      expect(locale[key], `${key} carries a figure in ${name}`).not.toMatch(/\d/);
      for (const word of [
        "request",
        "quota",
        "limit",
        "remaining",
        "requête",
        "restant",
        "limite",
      ]) {
        expect(
          locale[key].toLowerCase(),
          `${key} says "${word}" in ${name}`,
        ).not.toContain(word);
      }
    }
  });

  it("keeps the plan account-owned rather than branding the sidebar", () => {
    expect(en["sidebar.premium"]).toBeUndefined();
    expect(fr["sidebar.premium"]).toBeUndefined();
  });

  it("never labels an account Premium: the plan is named by its tier", () => {
    for (const [locale, name] of [
      [en, "en.json"],
      [fr, "fr.json"],
    ] as const) {
      const premiumKeys = profileKeys(locale).filter((key) =>
        key.toLowerCase().includes("premium"),
      );
      expect(premiumKeys, `premium copy in ${name}`).toEqual([]);
      for (const key of [...TIER_COPY_KEYS, "profile.accountMenuTier"] as const) {
        expect(
          locale[key].toLowerCase(),
          `${key} says Premium in ${name}`,
        ).not.toContain("premium");
      }
    }
  });

  it.each(AVATAR_REFUSAL_KEYS)(
    "gives %s its own non-empty wording in both locales",
    (key) => {
      expect(en[key]?.trim(), `${key} is blank in en.json`).toBeTruthy();
      expect(fr[key]?.trim(), `${key} is blank in fr.json`).toBeTruthy();
    },
  );

  it("keeps every avatar refusal distinguishable within each locale", () => {
    // Two causes sharing one sentence is the failure this guards: the shared validator reports six
    // distinct fields plus the derivation failure, and the user's next action differs across them
    // ("pick a smaller file" versus "pick a different file").
    for (const [locale, name] of [
      [en, "en.json"],
      [fr, "fr.json"],
    ] as const) {
      const messages = AVATAR_REFUSAL_KEYS.map((key) => locale[key]);
      expect(new Set(messages).size, `duplicate refusal copy in ${name}`).toBe(
        AVATAR_REFUSAL_KEYS.length,
      );
    }
  });

  it("never names a filesystem path or the account identifier in avatar copy (AD-11)", () => {
    // The picked path and the Cognito subject are the two values this feature must never surface.
    // Rust withholds both; copy that asked the user to check "C:\..." would reintroduce the idea.
    for (const [locale, name] of [
      [en, "en.json"],
      [fr, "fr.json"],
    ] as const) {
      for (const key of profileKeys(locale).filter((k) =>
        k.startsWith("profile.avatar."),
      )) {
        expect(locale[key], `${key} looks path-like in ${name}`).not.toMatch(
          /[/\\]{1,}[A-Za-z]|[A-Za-z]:\\/,
        );
        expect(
          locale[key].toLowerCase(),
          `${key} mentions the subject in ${name}`,
        ).not.toContain("cognito");
      }
    }
  });

  it("ships exactly the declared avatar keys", () => {
    const declared = [
      ...REQUIRED_KEYS.filter((key) => key.startsWith("profile.avatar.")),
    ].sort();

    for (const [locale, name] of [
      [en, "en.json"],
      [fr, "fr.json"],
    ] as const) {
      const shipped = profileKeys(locale)
        .filter((key) => key.startsWith("profile.avatar."))
        .sort();
      expect(shipped, `unexpected avatar copy in ${name}`).toEqual(declared);
    }
  });

  it.each(CLOUD_PROFILE_ERROR_KEYS)(
    "gives %s its own non-empty wording in both locales",
    (key) => {
      expect(en[key]?.trim(), `${key} is blank in en.json`).toBeTruthy();
      expect(fr[key]?.trim(), `${key} is blank in fr.json`).toBeTruthy();
    },
  );

  it("keeps every cloud-profile refusal distinguishable within each locale", () => {
    // Two codes sharing one sentence is the failure this guards: the user's next action differs
    // across them ("sign in again" versus "reload and retry" versus "pick a smaller picture").
    for (const [locale, name] of [
      [en, "en.json"],
      [fr, "fr.json"],
    ] as const) {
      const messages = CLOUD_PROFILE_ERROR_KEYS.map((key) => locale[key]);
      expect(new Set(messages).size, `duplicate refusal copy in ${name}`).toBe(
        CLOUD_PROFILE_ERROR_KEYS.length,
      );
    }
  });

  it("leaves Nixus Cloud untranslated in the French cloud-profile copy (AD-16)", () => {
    // Every profile string that names the brand, not only the refusals: the lifecycle states and
    // the consent prompt name it too, and AD-16 scopes the rule to every surface.
    const branded = profileKeys(en).filter((key) =>
      en[key].includes("Nixus Cloud"),
    );
    expect(branded.length).toBeGreaterThan(0);
    const lifecycle = new Set<string>(CLOUD_LIFECYCLE_KEYS);
    expect(branded.filter((key) => lifecycle.has(key)).length).toBeGreaterThan(
      0,
    );

    for (const key of branded) {
      expect(fr[key], `${key} dropped the brand term in fr.json`).toContain(
        "Nixus Cloud",
      );
      expect(fr[key], `${key} translated the brand term`).not.toMatch(
        /[Nn]uage Nixus/,
      );
    }
  });

  it("never echoes a submitted value or an identifier in cloud-profile copy (AD-12)", () => {
    // The copy is resolved from code + field + reason precisely so no value has to appear in it;
    // an interpolation placeholder here would be a request for one.
    for (const [locale, name] of [
      [en, "en.json"],
      [fr, "fr.json"],
    ] as const) {
      for (const key of [...CLOUD_PROFILE_ERROR_KEYS, ...CLOUD_LIFECYCLE_KEYS]) {
        expect(locale[key], `${key} interpolates in ${name}`).not.toContain(
          "{{",
        );
        expect(
          locale[key].toLowerCase(),
          `${key} mentions the subject in ${name}`,
        ).not.toContain("cognito");
      }
    }
  });

  it.each(VALIDATION_REFUSAL_KEYS)(
    "gives %s its own non-empty wording in both locales",
    (key) => {
      expect(en[key]?.trim(), `${key} is blank in en.json`).toBeTruthy();
      expect(fr[key]?.trim(), `${key} is blank in fr.json`).toBeTruthy();
    },
  );

  it("keeps every validation refusal distinguishable within each locale", () => {
    // Two causes sharing one sentence is the failure this guards: the user's next action differs
    // across them ("pick from the list" versus "you must be at least 18").
    for (const [locale, name] of [
      [en, "en.json"],
      [fr, "fr.json"],
    ] as const) {
      const messages = VALIDATION_REFUSAL_KEYS.map((key) => locale[key]);
      expect(new Set(messages).size, `duplicate refusal copy in ${name}`).toBe(
        VALIDATION_REFUSAL_KEYS.length,
      );
    }
  });

  it("never echoes a submitted value into validation copy (AD-12)", () => {
    // The Rust refusal carries no value at all, so there is nothing to interpolate — a key that
    // grew a placeholder would be asking for one.
    for (const [locale, name] of [
      [en, "en.json"],
      [fr, "fr.json"],
    ] as const) {
      for (const key of profileKeys(locale).filter((k) =>
        k.startsWith("profile.validation."),
      )) {
        expect(locale[key], `${key} interpolates a value in ${name}`).not.toContain(
          "{{",
        );
      }
    }
  });

  it("leaves the neighbouring update.* block intact", () => {
    // These keys sit immediately after the insertion point. A JSON edit that clobbered one would
    // still parse, still pass every assertion above, and only surface as a raw key in the UI.
    // Was the auth.* block until Story 33.5 deleted it outright; update.* is what neighbours the
    // insertion point now.
    for (const key of [
      "update.available",
      "update.downloading",
      "update.restarting",
      "update.notNow",
      "update.updateRestart",
      "update.failed",
    ]) {
      expect(en[key], `${key} missing in en.json`).toBeTruthy();
      expect(fr[key], `${key} missing in fr.json`).toBeTruthy();
    }
  });
});

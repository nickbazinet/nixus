import { describe, expect, it } from "vitest";
import enLocale from "../en.json";
import frLocale from "../fr.json";
import { HOUSEHOLD_MESSAGE_KEYS } from "@/lib/household";

const en = enLocale as Record<string, string>;
const fr = frLocale as Record<string, string>;

const HOUSEHOLD_PREFIX = "household.";

/**
 * `HouseholdSwitcher.tsx` and `TopBar.tsx` are the consumers of these keys. `t()` on a missing key
 * renders the raw key string rather than failing, so an en-only addition ships silently (NFR-7).
 *
 * Story 36.10 adds the Settings surface's copy below, in the same `household.*` namespace: one
 * prefix for the whole feature, so the privacy guard and the parity assertions watch one place.
 */
const REQUIRED_KEYS = [
  "household.switcherLabel",
  "household.switchToMe",
  "household.searchPlaceholder",
  "household.switchFailed",
] as const;

/**
 * Story 36.10's copy: the Settings surface, the create and join dialogs, the invite card, the
 * Today callout, and the closed error map `lib/household.ts` resolves (36.2's recorded decision
 * that the FIRST household UI story lands `householdMessageKey`).
 *
 * Declared exhaustively for the same reason the shell's list is: `t()` on a missing key renders
 * the key itself rather than failing, so an en-only addition would ship silently (NFR-7).
 */
const SETTINGS_KEYS = [
  "household.budgetCopyBody",
  "household.budgetCopyTitle",
  "household.budgetEmptyBody",
  "household.budgetEmptyTitle",
  "household.budgetStarterBody",
  "household.budgetStarterTitle",
  "household.cancel",
  "household.checkPartnerBody",
  "household.checkPartnerTitle",
  "household.checkPlanMet",
  "household.checkPlanMissing",
  "household.checkPlanTitle",
  "household.checkSyncMet",
  "household.checkSyncMissing",
  "household.checkSyncTitle",
  "household.createCta",
  "household.createReassurance",
  "household.createSubmit",
  "household.createSubtitle",
  "household.createTitle",
  "household.decline",
  "household.displayNameHint",
  "household.errorAlreadyInHousehold",
  "household.errorHouseholdFull",
  "household.errorInviteEmailMismatch",
  "household.errorInviteExpired",
  "household.errorInviteNotFound",
  "household.errorNotMember",
  "household.errorPremiumRequired",
  "household.errorRateLimited",
  "household.errorReadOnly",
  "household.errorRequiresSync",
  "household.errorSignInAgain",
  "household.errorUnavailable",
  "household.errorUnsupportedOperation",
  "household.fieldDisplayName",
  "household.fieldName",
  "household.fieldNamePlaceholder",
  "household.householdFullNote",
  "household.introBody",
  "household.introTitle",
  "household.inviteBody",
  "household.inviteEmailLabel",
  "household.inviteEmailPlaceholder",
  "household.inviteFull",
  "household.inviteFullBody",
  "household.inviteReceivedBody",
  "household.inviteReceivedTitle",
  "household.inviteSubmit",
  "household.inviteTitle",
  "household.joinFactLeaveBody",
  "household.joinFactLeaveTitle",
  "household.joinFactPrivateBody",
  "household.joinFactPrivateTitle",
  "household.joinFactShareBody",
  "household.joinFactShareTitle",
  "household.joinSubmit",
  "household.joinSubtitle",
  "household.joinTitle",
  "household.memberCount",
  "household.memberSharesItems_one",
  "household.memberSharesItems_other",
  "household.memberSince",
  "household.memberYou",
  "household.openHousehold",
  "household.pendingExpires",
  "household.pendingNoEmail",
  "household.rename",
  "household.renameSubmit",
  "household.renameSubtitle",
  "household.renameTitle",
  "household.reviewInvite",
  "household.revoke",
  "household.rosterUnavailable",
  "household.upgradeAdvance",
  "household.settingsNav",
  "household.startingBudget",
  "household.statusActive",
  "household.statusGrace",
  "household.statusRemoved",
  "household.turnOnSync",
] as const;

/**
 * Story 38.1's copy: the per-item share control, the list chip, and the Settings card that says
 * what is currently shared (FR-17, UX-DR5, UX-DR7).
 */
const SHARING_KEYS = [
  "household.canSeeEverything",
  "household.canSeeNever",
  "household.canSeeNo",
  "household.canSeeShared_one",
  "household.canSeeShared_other",
  "household.canSeeSharedNone",
  "household.canSeeTitle",
  "household.canSeeTitleGeneric",
  "household.canSeeYes",
  "household.shareHelper",
  "household.shareHelperGeneric",
  "household.shareWithHousehold",
  "household.sharedChip",
  "household.whatYouShareEmpty",
  "household.whatYouShareHelp",
  "household.whatYouShareTitle",
] as const;

/**
 * Story 37.3's and 37.7's copy: the leave dialog's four facts (mockup `19-leave`), the member-row
 * removal confirmation, the one-time note naming a member who has left, HD-10's departure notice,
 * and the UX-DR24 picker badge.
 */
const DEPARTURE_KEYS = [
  "household.copyBadge",
  "household.departureBody",
  "household.departureDismiss",
  "household.departureOpenCopy",
  "household.departureOpenFailed",
  "household.departureTitle",
  "household.leaveCta",
  "household.leaveFactCopyBody",
  "household.leaveFactCopyTitle",
  "household.leaveFactPersonalBody",
  "household.leaveFactPersonalTitle",
  "household.leaveFactReturnBody",
  "household.leaveFactReturnTitle",
  "household.leaveFactSharedBody",
  "household.leaveFactSharedBodyUnnamed",
  "household.leaveFactSharedTitle",
  "household.leavePartnerFallback",
  "household.leaveSectionBody",
  "household.leaveSectionTitle",
  "household.leaveSubmit",
  "household.leaveSubtitle",
  "household.leaveTitle",
  "household.leaving",
  "household.memberActions",
  "household.memberLeftDismiss",
  "household.memberLeftNote",
  "household.removeCta",
  "household.removeFactCopyBody",
  "household.removeFactCopyTitle",
  "household.removeFactKeepBody",
  "household.removeFactKeepTitle",
  "household.removeSubmit",
  "household.removeSubtitle",
  "household.removeTitle",
] as const;

/**
 * Story 36.11's copy: the joint-ledger wording on Accounts and Budget, and FR-14's row cue.
 */
const LEDGER_KEYS = [
  "household.accountsSubtitle",
  "household.addJointAccount",
  "household.budgetSubtitle",
  "household.jointAccounts",
  "household.jointAccountsCaption",
  "household.jointDebts",
  "household.jointGroup",
  "household.jointGroupDebts",
  "household.seeNetWorth",
  "household.updatedByMember",
  "household.updatedByYou",
] as const;

/**
 * Story 37.6's copy: FR-41's read-only week — the lock tooltip every disabled affordance carries,
 * the lapsed member's caution banner (mockup `17-grace-lapsed`) with its explainer, and the
 * partner's dismissible banner (mockup `18-grace-partner`).
 *
 * Each sentence has a DATED and an undated variant, because `grace_ends_at` is the service's to
 * state and a member whose row is half-transitioned has none: a banner reading "until " would be
 * worse than one that says "a few more days".
 */
const GRACE_KEYS = [
  "household.graceDismiss",
  "household.graceExplainerBody",
  "household.graceExplainerBodyDated",
  "household.graceExplainerClose",
  "household.graceExplainerTitle",
  "household.graceLapsed",
  "household.graceLapsedDated",
  "household.graceLapsedLead",
  "household.gracePartner",
  "household.gracePartnerDated",
  "household.graceRenew",
  "household.graceWhatHappens",
  "household.viewOnlyTooltip",
] as const;

/**
 * Story 38.3's copy: the view-only groups of what each member shares, their two stat cards and the
 * `By type | By who` donut toggle (UX-DR6, UX-DR8, UX-DR9).
 */
const SHARED_ITEM_KEYS = [
  "household.donutByType",
  "household.donutByWho",
  "household.donutJoint",
  "household.donutMemberShares",
  "household.donutYourShares",
  "household.sharedAsOf",
  "household.sharedByMember",
  "household.sharedByMemberUnnamed",
  "household.sharedByMembers",
  "household.sharedByYou",
  "household.sharedDebts",
  "household.sharedEditInMeAccounts",
  "household.sharedEditInMeAssets",
  "household.sharedEditInMePrefix",
  "household.sharedSplitYou",
  "household.viewOnly",
  "household.youShareThis",
] as const;

/**
 * Story 38.4's copy: the household Net worth page — its three section cards, the one-snapshot-a-day
 * caption and the card that states what this page does NOT change (FR-21, FR-22, UX-DR10).
 *
 * The three section TITLES are 38.3's `donut*` keys, deliberately reused: the Assets donut's
 * `By who` toggle already names the same three groups, and two spellings of "Your shares" would
 * eventually drift apart.
 */
const NET_WORTH_KEYS = [
  "household.netWorthChooseShares",
  "household.netWorthMemberSharesNothing",
  "household.netWorthNothingShared",
  "household.netWorthOtherShared",
  "household.netWorthPersonalUnchangedBody",
  "household.netWorthPersonalUnchangedTitle",
  "household.netWorthSnapshotCaption",
  "household.netWorthSubtitle",
  "household.netWorthTitle",
  "household.netWorthToday",
] as const;

/**
 * Story 38.5's copy: the household glance on a member's PERSONAL Today (FR-37, UX-DR14, mockup
 * `07-p-today`). `summaryAsOf` is a SECOND "as of" beside 38.3's `sharedAsOf` on purpose: that
 * one dates a partner's published item by its age, this one dates the whole cached card by the
 * clock time it was taken at.
 */
const SUMMARY_KEYS = [
  "household.summaryAsOf",
  "household.summaryBudgetLeft",
  "household.summaryChangedSince",
  "household.summaryNetWorth",
  "household.summaryNeverOpened",
  "household.summaryOpen",
] as const;

/**
 * Story 39.2: "Add to household budget" — the row action, the dialog of mockup
 * `09-p-transactions` (summary, picker, the three facts, the offline note), the
 * `In household budget` chip and the two-way prompt for deleting an assigned original.
 */
const ASSIGN_KEYS = [
  "household.assignAction",
  "household.assignAdded",
  "household.assignCategoryLabel",
  "household.assignConfirm",
  "household.assignFactLinkedBody",
  "household.assignFactLinkedTitle",
  "household.assignFactNoAccountBody",
  "household.assignFactNoAccountTitle",
  "household.assignFactSeenBody",
  "household.assignFactSeenFallbackName",
  "household.assignFactSeenTitle",
  "household.assignFailed",
  "household.assignManyMerchants",
  "household.assignNoCategories",
  "household.assignOfflineNote",
  "household.assignRemoveAction",
  "household.assignRemoved",
  "household.assignSameName",
  "household.assignSubtitle",
  "household.assignTitle",
  "household.deleteAssignedBody",
  "household.deleteAssignedBoth",
  "household.deleteAssignedKeep",
  "household.deleteAssignedTitle",
  "household.inBudgetChip",
  "household.inBudgetChipWithCategory",
] as const;

/**
 * Story 39.3: member-added spending in the household budget — the "added by members" sub-line of
 * `Spent so far`, the `Everyone | Joint only | Added by members` lens, and the row cues of mockup
 * `06-hh-budget` (the `From <Name>` chip and the personal card that paid).
 */
const MEMBER_SPEND_KEYS = [
  "household.budgetAddedByMembers",
  "household.budgetWhoseFilter",
  "household.filterAddedByMembers",
  "household.filterEveryone",
  "household.filterJointOnly",
  "household.fromAMember",
  "household.fromMember",
  "household.fromYou",
  "household.paidPersonally",
  "household.paidPersonallyMember",
  "household.paidPersonallyYou",
] as const;

/**
 * Story 40.1: household Today — the three stats, the "what changed since you last looked" feed
 * (one sentence per kind and action, so no line is assembled from fragments) and the "who brings
 * what" split.
 */
const TODAY_KEYS = [
  "household.todayBudgetCaption",
  "household.todayBudgetLeft",
  "household.todayChanges_one",
  "household.todayChanges_other",
  "household.todayChangesBy_one",
  "household.todayChangesBy_other",
  "household.todayDeltaDown",
  "household.todayDeltaFlat",
  "household.todayDeltaUp",
  "household.todayFeedAccountAdded",
  "household.todayFeedAccountAddedMine",
  "household.todayFeedAccountUpdated",
  "household.todayFeedAccountUpdatedMine",
  "household.todayFeedAssetAdded",
  "household.todayFeedAssetAddedMine",
  "household.todayFeedAssetUpdated",
  "household.todayFeedAssetUpdatedMine",
  "household.todayFeedEmpty",
  "household.todayFeedEmptyFirst",
  "household.todayFeedExpenseAdded",
  "household.todayFeedExpenseAddedMine",
  "household.todayFeedExpenseUpdated",
  "household.todayFeedExpenseUpdatedMine",
  "household.todayFeedProjectAdded",
  "household.todayFeedProjectAddedMine",
  "household.todayFeedProjectUpdated",
  "household.todayFeedProjectUpdatedMine",
  "household.todayFeedSomeone",
  "household.todayFeedTitle",
  "household.todayProjects",
  "household.todayProjectsCaption_one",
  "household.todayProjectsCaption_other",
  "household.todaySettings",
  "household.todaySharesNote",
  "household.todayStands",
  "household.todayWhoBringsWhat",
] as const;

const MOVE_KEYS = [
  "household.moveAction",
  "household.moveActionHelper",
  "household.moveBlockedProjects",
  "household.moveCategories",
  "household.moveCategoriesIn",
  "household.moveCategoriesYours",
  "household.moveCaution",
  "household.moveBlockedChip",
  "household.moveBlockedChipTooltip",
  "household.moveCautionDebt",
  "household.moveCautionHelp",
  "household.moveChipNew",
  "household.moveChipSameName",
  "household.moveConfirm",
  "household.moveLoading",
  "household.moveNothingLost",
  "household.moveNothingLostHelp",
  "household.moveSubtitle",
  "household.moveSubtitleGeneric",
  "household.moveTileHoldings",
  "household.moveTileIncome",
  "household.moveTileRecurring",
  "household.moveTileTransactions",
  "household.moveToast",
  "household.moveTransfers_one",
  "household.moveTransfers_other",
  "household.moveTransfersHelp",
  "household.moveTitle",
  "household.movingChip",
  "household.movingChipTooltip",
  "household.theHousehold",
] as const;

const DUPLICATE_KEYS = [
  "household.duplicateBlockedTitle",
  "household.duplicateBody",
  "household.duplicateLater",
  "household.duplicateNo",
  "household.duplicateTitle",
  "household.duplicateUndoNote",
  "household.duplicateYes",
] as const;

const ALL_KEYS = [
  ...REQUIRED_KEYS,
  ...TODAY_KEYS,
  ...SETTINGS_KEYS,
  ...SHARING_KEYS,
  ...DEPARTURE_KEYS,
  ...LEDGER_KEYS,
  ...GRACE_KEYS,
  ...SHARED_ITEM_KEYS,
  ...NET_WORTH_KEYS,
  ...SUMMARY_KEYS,
  ...ASSIGN_KEYS,
  ...MEMBER_SPEND_KEYS,
  ...MOVE_KEYS,
  ...DUPLICATE_KEYS,
] as const;

function householdKeys(locale: Record<string, string>): string[] {
  return Object.keys(locale).filter((key) => key.startsWith(HOUSEHOLD_PREFIX));
}

describe("household shell i18n", () => {
  it.each(ALL_KEYS)("defines %s in both locales with a value", (key) => {
    expect(en[key], `${key} missing in en.json`).toBeTruthy();
    expect(fr[key], `${key} missing in fr.json`).toBeTruthy();
  });

  it("has no household key present in one locale but not the other", () => {
    const enKeys = householdKeys(en);
    const frKeys = householdKeys(fr);

    expect(enKeys.length).toBeGreaterThan(0);
    expect(enKeys.filter((key) => !frKeys.includes(key))).toEqual([]);
    expect(frKeys.filter((key) => !enKeys.includes(key))).toEqual([]);
  });

  it("declares every household key it ships", () => {
    // An orphaned key is copy no surface can render, and an undeclared one escapes the assertions
    // above.
    expect(householdKeys(en).sort()).toEqual([...ALL_KEYS].sort());
    expect(householdKeys(fr).sort()).toEqual([...ALL_KEYS].sort());
  });

  it("dates the cached household glance and names who changed it, in both locales (FR-37)", () => {
    // UX-DR14: the card is a CACHE on screen. The time it was taken at and the partner's name are
    // the whole honesty of it — a figure with no "as of" would read as live, and "somebody made
    // changes" would not say who to ask.
    for (const locale of [en, fr]) {
      expect(locale["household.summaryAsOf"]).toContain("{{time}}");
      expect(locale["household.summaryChangedSince"]).toContain("{{name}}");
      // The never-opened line and the button both name the household, so neither can be rendered
      // for the wrong one by a missing interpolation.
      expect(locale["household.summaryNeverOpened"]).toContain("{{name}}");
      expect(locale["household.summaryOpen"]).toContain("{{name}}");
      // It never claims to be the member's OWN money: the two figures say household.
      expect(locale["household.summaryNetWorth"]).not.toBe(
        locale["household.summaryBudgetLeft"],
      );
    }
    expect(fr["household.summaryNetWorth"]).toContain("ménage");
  });

  it("says which money the search field is searching, in both locales", () => {
    // UX-DR3: the one affordance that looks identical in both scopes has to say which one it is
    // asking about, or a member types a household question into their personal ledger.
    expect(en["household.searchPlaceholder"]).toBe("Search the household or ask AI...");
    expect(fr["household.searchPlaceholder"]).toContain("ménage");
    for (const locale of [en, fr]) {
      expect(locale["household.searchPlaceholder"]).not.toBe(
        locale["topbar.searchPlaceholder"],
      );
    }
  });

  it("says what a household budget contains, in both locales (FR-24/FR-25)", () => {
    // The subtitle is the one place the surface explains why a transaction nobody paid from a
    // joint account is on it, so the "personal card" half is load-bearing in both locales.
    expect(en["household.budgetSubtitle"]).toBe(
      "Joint spending plus anything one of you added from a personal card.",
    );
    expect(fr["household.budgetSubtitle"]).toContain("carte personnelle");
  });

  it("says a shared item is view-only and how old it is, in both locales (FR-18)", () => {
    // UX-DR6: the lock's spoken name and the age are the whole honesty of a view-only row — the
    // partner's balance is as current as their last publish, never as current as this screen.
    for (const locale of [en, fr]) {
      expect(locale["household.sharedAsOf"]).toContain("{{age}}");
      expect(locale["household.sharedByMember"]).toContain("{{name}}");
      expect(locale["household.viewOnly"]).toBeTruthy();
      // The named group and the member's own group are different sentences, so neither can be
      // rendered for the wrong person by a missing interpolation.
      expect(locale["household.sharedByYou"]).not.toContain("{{name}}");
    }
    expect(en["household.viewOnly"]).toBe("View only");
    expect(fr["household.viewOnly"]).toBe("Lecture seule");
    expect(fr["household.sharedByMembers"]).toContain("Partagé");
  });

  it("attributes a change to a person and never to a device", () => {
    // FR-14 replaces the "changed on another device" cue with a NAME, so both forms carry the
    // age and the named one carries the name.
    for (const locale of [en, fr]) {
      expect(locale["household.updatedByMember"]).toContain("{{age}}");
      expect(locale["household.updatedByMember"]).toContain("{{name}}");
      expect(locale["household.updatedByYou"]).toContain("{{age}}");
      expect(locale["household.updatedByYou"]).not.toContain("{{name}}");
    }
  });

  it("calls the joint sections joint, in both locales", () => {
    expect(en["household.jointAccounts"]).toBe("Joint accounts");
    expect(en["household.jointDebts"]).toBe("Joint debts");
    expect(en["household.addJointAccount"]).toBe("Add a joint account");
    for (const key of [
      "household.jointAccounts",
      "household.jointDebts",
      "household.addJointAccount",
    ]) {
      expect(fr[key]?.toLowerCase()).toContain("conjoint");
    }
  });

  it("asks the duplicate question as a question and never as a statement (FR-33)", () => {
    // UX-DR22: nothing is removed automatically, so the callout's title must be interrogative in
    // both locales — a title that ASSERTED the two accounts were the same would be claiming the
    // match is a fact, and the match is a guess made from an institution, a type and a balance.
    for (const locale of [en, fr]) {
      expect(locale["household.duplicateTitle"]).toMatch(/\?$/);
      // The three answers, and the 30-day undo the destructive one is safe because of.
      expect(locale["household.duplicateUndoNote"]).toContain("30");
      for (const key of [
        "household.duplicateBody",
        "household.duplicateYes",
        "household.duplicateNo",
        "household.duplicateLater",
      ]) {
        expect(locale[key]).toBeTruthy();
      }
    }

    // The fact line names BOTH accounts, both institutions and the personal balance: it is what
    // the member decides from, so every interpolation the component passes must be used.
    for (const placeholder of [
      "{{name}}",
      "{{householdAccount}}",
      "{{institution}}",
      "{{type}}",
      "{{personalAccount}}",
      "{{personalInstitution}}",
      "{{balance}}",
    ]) {
      expect(en["household.duplicateBody"]).toContain(placeholder);
      expect(fr["household.duplicateBody"]).toContain(placeholder);
    }
    expect(fr["household.duplicateTitle"].toLowerCase()).toContain("personnellement");
  });

  it("labels the switcher's personal side without naming a profile", () => {
    // The option is about whose money is on screen, not about which profile file is open — and it
    // sits beside a household name that can run long, so it stays one word.
    expect(en["household.switchToMe"]).toBe("Me");
    expect(fr["household.switchToMe"]).toBe("Moi");
    for (const locale of [en, fr]) {
      expect(locale["household.switchToMe"].length).toBeLessThanOrEqual(12);
      expect(locale["household.switchToMe"]).not.toMatch(/profil/i);
    }
  });

  it("names the group for a screen reader rather than leaving two bare options", () => {
    // A radio group with no accessible name announces "radio group" and nothing else, which makes
    // the two options a guess.
    for (const locale of [en, fr]) {
      expect(locale["household.switcherLabel"]).toBeTruthy();
      expect(locale["household.switcherLabel"]).not.toBe(locale["household.switchToMe"]);
    }
  });

  it("tells a member a failed swap left them where they were", () => {
    // The hot swap can fail on a dataset that will not open, and the honest reassurance is that
    // nothing moved — a bare "something went wrong" would leave them unsure which ledger they are
    // now looking at.
    expect(en["household.switchFailed"]).toMatch(/still where you were/i);
    expect(fr["household.switchFailed"]).toMatch(/toujours au même endroit/i);
  });

  it("speaks of a household, never of a dataset, in user-facing copy", () => {
    // The naming rule Epic 33 set for profiles, applied to this feature: identifiers may say
    // dataset, copy may not.
    for (const key of ALL_KEYS) {
      expect(en[key], `${key} leaks "dataset" into en copy`).not.toMatch(/dataset/i);
      expect(fr[key], `${key} leaks "dataset" into fr copy`).not.toMatch(/dataset/i);
    }
  });

  /**
   * HD-12's closed union resolves to copy on BOTH sides, and `householdMessageKey`'s own
   * `Record<HouseholdErrorCode, string>` is what makes a new code a compile error rather than a
   * missing sentence — this asserts the other half: every key it can answer actually exists.
   */
  it("has copy for every household refusal the closed union can state", () => {
    for (const key of HOUSEHOLD_MESSAGE_KEYS) {
      expect(en[key], `${key} missing in en.json`).toBeTruthy();
      expect(fr[key], `${key} missing in fr.json`).toBeTruthy();
    }
  });

  it("names the capability and never a tier when a plan is the problem", () => {
    // Billing AD-12: a subscriber on a paid plan that excludes the household ledger is still a
    // paying customer, so the copy may not call them un-premium or name the tier as the fault.
    for (const locale of [en, fr]) {
      for (const key of ["household.checkPlanMissing", "household.errorPremiumRequired"]) {
        expect(locale[key]).not.toMatch(/premium|advance|classic/i);
      }
    }
  });

  it("tells the inviter that nothing was emailed, with the invitee's full address in the sentence", () => {
    // FR-6: Nixus sends no mail, so an invitation nobody is told about simply expires. The
    // sentence carries the ADDRESS, not a name guessed from its local part — an invitee has no
    // display name anywhere, and the address is what the inviter has to reach them at.
    expect(en["household.pendingNoEmail"]).toMatch(/doesn't send an email/i);
    expect(en["household.pendingNoEmail"]).toContain("{{email}}");
    expect(fr["household.pendingNoEmail"]).toMatch(/n'envoie pas de courriel/i);
    expect(fr["household.pendingNoEmail"]).toContain("{{email}}");
    for (const locale of [en, fr]) {
      expect(locale["household.pendingNoEmail"]).not.toContain("{{name}}");
    }
  });

  it("states the three facts a join dialog has to state", () => {
    // UX-DR17: what becomes visible, what does not, and how to get out — in that order.
    for (const locale of [en, fr]) {
      for (const key of [
        "household.joinFactShareBody",
        "household.joinFactPrivateBody",
        "household.joinFactLeaveBody",
      ]) {
        expect(locale[key]).toBeTruthy();
      }
    }
    expect(en["household.joinFactLeaveBody"]).toMatch(/full copy/i);
    expect(fr["household.joinFactLeaveBody"]).toMatch(/copie compl/i);
  });

  it("retires the single-user limitation now that household copy ships", () => {
    // The other half of Story 36.1's guard (`privacy-claims-i18n.test.ts` fails the moment a
    // `household.*` key exists while that claim still stands). Asserted here too, from the side of
    // the story that landed the copy: the sentence now points at the household ledger instead of
    // denying it exists.
    expect(en["settings.aboutLimitSingleUser"]).not.toMatch(/no household sharing/i);
    expect(fr["settings.aboutLimitSingleUser"]).not.toMatch(/pas encore de partage familial/i);
    expect(en["settings.aboutLimitSingleUser"]).toMatch(/household/i);
    expect(fr["settings.aboutLimitSingleUser"]).toMatch(/ménage/i);
  });

  it("says exactly what a shared item discloses, in both locales", () => {
    // UX-DR7: the helper under the toggle is the whole informed-consent claim of FR-17. "The name
    // and the balance" is what the projection carries (HD-8), so the copy may not promise less.
    expect(en["household.shareHelper"]).toMatch(/name and balance/i);
    expect(en["household.shareHelperGeneric"]).toMatch(/name and balance/i);
    expect(fr["household.shareHelper"]).toMatch(/nom et le solde/i);
    expect(fr["household.shareHelperGeneric"]).toMatch(/nom et le solde/i);

    // The named form interpolates the partner; the fallback names nobody and must not leave the
    // placeholder on screen.
    for (const locale of [en, fr]) {
      expect(locale["household.shareHelper"]).toContain("{{partner}}");
      expect(locale["household.shareHelperGeneric"]).not.toContain("{{");
    }
  });

  it("keeps the row menu's household copy short enough to stay on one line", () => {
    // The menu renders the label, the helper and the move item with `whitespace-nowrap` inside a
    // 16rem-minimum, content-sized panel. Copy that grows back into a paragraph would widen the
    // panel instead of wrapping, so the budget for each line is asserted here rather than left to
    // whoever edits the string next.
    for (const locale of [en, fr]) {
      expect(locale["household.shareWithHousehold"].length).toBeLessThanOrEqual(30);
      expect(locale["household.shareHelper"].length).toBeLessThanOrEqual(50);
      expect(locale["household.shareHelperGeneric"].length).toBeLessThanOrEqual(50);
      expect(locale["household.moveAction"].length).toBeLessThanOrEqual(30);
      // The move item's helper is a tooltip, never a second line in the menu.
      expect(locale["household.moveActionHelper"].length).toBeLessThanOrEqual(30);
    }
    expect(en["household.moveActionHelper"]).toMatch(/history/i);
    expect(fr["household.moveActionHelper"]).toMatch(/historique/i);
  });

  it("labels the chip and the control as sharing, never as a status", () => {
    // The chip is a fact about visibility, so it reads "Shared with household" rather than a bare
    // adjective, and it is not the same string as the control that sets it.
    expect(en["household.sharedChip"]).toBe("Shared with household");
    expect(fr["household.sharedChip"]).toContain("ménage");
    for (const locale of [en, fr]) {
      expect(locale["household.sharedChip"]).not.toBe(
        locale["household.shareWithHousehold"],
      );
    }
  });

  it("tells a member the shared list is view-only for the partner", () => {
    // FR-18: the partner never edits what you share, and the Settings card is where that is said.
    expect(en["household.whatYouShareHelp"]).toMatch(/view-only/i);
    expect(fr["household.whatYouShareHelp"]).toMatch(/lecture seule/i);
    expect(en["household.whatYouShareEmpty"]).toMatch(/Share with household/);
    expect(fr["household.whatYouShareEmpty"]).toMatch(/Partager avec le ménage/);
  });

  it("states the boundary of what a partner can see, in both locales (UX-DR19)", () => {
    // The ✓/✗ card of mockup `14-set-member`. The affirmative lines name the household and the
    // five fields a projection carries (HD-8); the refusal is a CLOSED claim, so it has to say
    // "never" and reach the personal ledger as a whole rather than list two examples.
    for (const locale of [en, fr]) {
      expect(locale["household.canSeeTitle"]).toContain("{{name}}");
      expect(locale["household.canSeeTitleGeneric"]).not.toContain("{{");
      expect(locale["household.canSeeEverything"]).toContain("{{household}}");
      expect(locale["household.canSeeShared_other"]).toContain("{{count}}");
      expect(locale["household.canSeeShared_one"]).not.toContain("{{count}}");
      expect(locale["household.canSeeYes"]).not.toBe(locale["household.canSeeNo"]);
    }
    expect(en["household.canSeeNever"]).toMatch(/never/i);
    expect(en["household.canSeeNever"]).toMatch(/transactions/i);
    expect(en["household.canSeeNever"]).toMatch(/personal ledger/i);
    expect(fr["household.canSeeNever"]).toMatch(/jamais/i);
    expect(fr["household.canSeeNever"]).toMatch(/registre personnel/i);
  });

  it("keeps the grace deadline inside the sentence the banner emphasises", () => {
    // Mockup `17-grace-lapsed`: the lead is bold and the END DATE is bold inside the rest, so the
    // two are separate strings — and the dated form has to keep the placeholder, or the banner
    // promises a week with no day in it.
    for (const locale of [en, fr]) {
      expect(locale["household.graceLapsedLead"]).not.toContain("{{");
      expect(locale["household.graceLapsedDated"]).toContain("{{date}}");
      expect(locale["household.graceLapsedDated"]).toContain("{{household}}");
      expect(locale["household.graceLapsed"]).not.toContain("{{date}}");
      // The lead states the fact once: repeating it inside the sentence would print it twice.
      expect(locale["household.graceLapsedDated"]).not.toContain(
        locale["household.graceLapsedLead"],
      );
    }
  });

  it("marks a joint account group as joint, in both locales", () => {
    // Mockup `02-hh-accounts`: "Joint · Cash" beside "Shared by <Name>" groups on the same page,
    // so the group header is what distinguishes money both members edit from money one of them
    // only shows the other.
    expect(en["household.jointGroup"]).toBe("Joint · {{type}}");
    expect(fr["household.jointGroup"]).toContain("{{type}}");
    expect(fr["household.jointGroup"].toLowerCase()).toContain("conjoint");
    expect(en["household.jointGroupDebts"]).toBe("Debts");
    expect(fr["household.jointGroupDebts"]).toBe("Dettes");
  });

  it("states the four facts of leaving, with the copy's name and the partner's", () => {
    // UX-DR19 / mockup `19-leave`: the private copy, what the partner stops seeing, what is NOT
    // touched, and how to come back. The copy's own name is interpolated, because the whole point
    // of the first fact is that the member recognises the profile afterwards.
    for (const locale of [en, fr]) {
      expect(locale["household.leaveFactCopyBody"]).toContain("{{copy}}");
      expect(locale["household.leaveFactCopyBody"]).toContain("{{name}}");
      expect(locale["household.leaveFactSharedBody"]).toContain("{{items}}");
      expect(locale["household.leaveFactSharedBodyUnnamed"]).not.toContain("{{items}}");
      expect(locale["household.leaveFactPersonalBody"]).toBeTruthy();
      expect(locale["household.leaveFactReturnBody"]).toContain("{{name}}");
    }
    expect(en["household.leaveFactPersonalBody"]).toMatch(/stay in your budget/i);
    expect(fr["household.leaveFactPersonalBody"]).toMatch(/restent dans votre budget/i);
  });

  it("promises the removed member a private copy rather than a deletion", () => {
    // FR-39: removing takes nothing from the person removed, and the remaining member is deciding
    // on that basis — copy that read as a deletion would be a false claim about someone's money.
    expect(en["household.removeFactCopyBody"]).toMatch(/private profile/i);
    expect(en["household.removeFactCopyBody"]).toMatch(/nothing of theirs is deleted/i);
    expect(fr["household.removeFactCopyBody"]).toMatch(/profil priv/i);
    for (const locale of [en, fr]) {
      expect(locale["household.removeFactCopyBody"]).toContain("{{name}}");
      expect(locale["household.removeFactKeepBody"]).toContain("{{household}}");
    }
  });

  it("names the household, the member and the day in the one-time departure note", () => {
    for (const locale of [en, fr]) {
      for (const placeholder of ["{{name}}", "{{household}}", "{{date}}"]) {
        expect(locale["household.memberLeftNote"]).toContain(placeholder);
      }
    }
  });

  it("tells a departed member where their data went, and never that it is gone", () => {
    // HD-10's notice is the only thing standing between "the shared ledger disappeared" and "it
    // is a profile of my own now", so it names the household and the copy and offers to open it.
    expect(en["household.departureTitle"]).toMatch(/no longer in/i);
    expect(en["household.departureBody"]).toMatch(/saved a copy/i);
    expect(fr["household.departureBody"]).toMatch(/copie/i);
    for (const locale of [en, fr]) {
      expect(locale["household.departureTitle"]).toContain("{{household}}");
      expect(locale["household.departureBody"]).toContain("{{copy}}");
      expect(locale["household.departureOpenCopy"]).toBeTruthy();
    }
  });

  it("tells a member to leave the household before sync can be turned off", () => {
    // Story 37.7 / FR-4 / D-A: the toggle is disabled, so the reason and the way out both have to
    // be on screen beside it — a dim with no sentence is indistinguishable from a bug.
    expect(en["sync.disableHouseholdReason"]).toMatch(/leave the household first/i);
    expect(fr["sync.disableHouseholdReason"]).toMatch(/quittez d'abord le ménage/i);
    expect(en["sync.disableHouseholdLink"]).toMatch(/household/i);
    expect(fr["sync.disableHouseholdLink"]).toMatch(/ménage/i);
  });

  it("names the member, the entity, the amount and the moment on household Today (FR-14)", () => {
    // Story 40.1: every feed line is ONE key, so a sentence can never be assembled from fragments
    // in an order French does not have. The four pieces an entry must carry are asserted on the
    // expense sentence (the only kind with a category) and the empty state's time.
    for (const locale of [en, fr]) {
      for (const piece of ["{{name}}", "{{entity}}", "{{amount}}", "{{detail}}"]) {
        expect(locale["household.todayFeedExpenseAdded"]).toContain(piece);
      }
      expect(locale["household.todayFeedEmpty"]).toContain("{{time}}");
      // 39.1/39.2: the chip says WHOSE card paid, which is a different member from the author —
      // and it is 39.3's avatar chip (`household.fromMember`), not a second spelling of it.
      expect(locale["household.fromMember"]).toContain("{{name}}");
      // UX-DR4: a member's own change is addressed to them in the second person, so the `…Mine`
      // sentence is a whole sentence rather than "You" interpolated into a third-person one.
      expect(locale["household.todayFeedExpenseAddedMine"]).not.toContain("{{name}}");
      for (const piece of ["{{entity}}", "{{amount}}", "{{detail}}"]) {
        expect(locale["household.todayFeedExpenseAddedMine"]).toContain(piece);
      }
      expect(locale["household.todayBudgetLeft"]).toContain("{{month}}");
    }
    expect(fr["household.todaySettings"]).toMatch(/ménage/i);
  });

  /**
   * Story 39.4, review finding 4: for a LIABILITY the money member is a debt, so "your net worth
   * goes down by X" is backwards — paying a debt out of your ledger raises it. The two sentences
   * must therefore state OPPOSITE directions in both locales, and both must carry the figure (the
   * dialog always passes a magnitude, because a card balance may be stored with either sign).
   */
  it("states opposite net-worth directions for an asset and a debt, in both locales", () => {
    expect(en["household.moveCaution"]).toMatch(/goes down/i);
    expect(en["household.moveCautionDebt"]).toMatch(/goes up/i);
    expect(fr["household.moveCaution"]).toMatch(/baisse/i);
    expect(fr["household.moveCautionDebt"]).toMatch(/augmente/i);
    for (const locale of [en, fr]) {
      expect(locale["household.moveCaution"]).toContain("{{amount}}");
      expect(locale["household.moveCautionDebt"]).toContain("{{amount}}");
      // Finding 3: the promise is about what is removed HERE, and says nothing about restoring a
      // moved account together with its history in one click (which the restore view cannot do).
      expect(locale["household.moveNothingLostHelp"]).toContain("30");
      expect(locale["household.moveBlockedChipTooltip"]).toContain("{{projects}}");
    }
  });
});

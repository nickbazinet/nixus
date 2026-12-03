import { useTranslation } from "react-i18next";
import { Link } from "@tanstack/react-router";
import { Lock } from "lucide-react";
import {
  Badge,
  Card,
  CardAction,
  CardContent,
  CardHeader,
  CardTitle,
  IconChip,
  Money,
} from "@nixus/shared";
import { AccountAvatar } from "@/components/auth/AccountAvatar";
import { useMaskProps } from "@/contexts/ValuesVisibilityContext";
import { relativeChangeAge } from "@/lib/householdAttribution";
import {
  displayAmountCents,
  groupNetCents,
  sharedAssetsCents,
  type ContributionGroup,
  type HouseholdContribution,
} from "@/lib/householdContributions";
import { ACCOUNT_TYPE_ICONS, ACCOUNT_TYPE_KEYS } from "@/lib/accountUtils";
import { ASSET_TYPE_ICONS, ASSET_TYPE_KEYS } from "@/lib/assetUtils";

/**
 * UX-DR6 / FR-18: the partner's shared items in household view — itemized, dated, and untouchable.
 *
 * THE LOCK REPLACES THE MENU, it is not added beside it. A `···` that opens a menu with nothing in
 * it, or a disabled one, both say "you could do something here"; a lock with the spoken name "View
 * only" says the true thing, and it occupies the same column so the rows still line up with the
 * joint ones above. The amount is plain text rather than the inline-editable money of an own row
 * for the same reason — the underline is this app's affordance for "click to change".
 *
 * "Shared by you" is the same rendering with one addition: a link back to where the item CAN be
 * edited. The household ledger cannot edit it either — it is a personal row the member's own
 * computer published (HD-8) — so the group states where it lives instead of pretending.
 */
function AsOfLine({ asOf }: { asOf: string }) {
  const { t, i18n } = useTranslation();
  const age = relativeChangeAge(asOf, i18n.language);

  if (age === null) return null;

  return <>{t("household.sharedAsOf", { age })}</>;
}

function ViewOnlyLock() {
  const { t } = useTranslation();

  return (
    <span
      className="inline-flex size-7 shrink-0 items-center justify-center text-ink-dim"
      data-testid="shared-item-lock"
    >
      <Lock className="size-4" role="img" aria-label={t("household.viewOnly")} />
    </span>
  );
}

function MemberAvatar({ name }: { name: string }) {
  return (
    <AccountAvatar
      avatar={null}
      premium={false}
      sizeClassName="size-6"
      alt=""
      name={name}
      imageTestId="shared-group-avatar-image"
      placeholderTestId="shared-group-avatar"
    />
  );
}

/** The header of a shared group: whose items these are, that they are read-only, and the subtotal. */
function SharedGroupTitle({
  memberName,
  isMine,
}: {
  memberName: string | null;
  isMine: boolean;
}) {
  const { t } = useTranslation();

  if (isMine) {
    return (
      <span className="flex items-center gap-2">
        {t("household.sharedByYou")}
        <Badge variant="brand" data-testid="shared-by-you-chip">
          {t("household.youShareThis")}
        </Badge>
      </span>
    );
  }

  return (
    <span className="flex items-center gap-2">
      {memberName
        ? t("household.sharedByMember", { name: memberName })
        : t("household.sharedByMemberUnnamed")}
      <Badge variant="brand" data-testid="shared-view-only-chip">
        {memberName ? <MemberAvatar name={memberName} /> : null}
        {t("household.viewOnly")}
      </Badge>
    </span>
  );
}

/** Where a member's own shared item is actually edited (UX-DR6's "Edit it in Me → Accounts"). */
function EditItInMe({ target }: { target: "accounts" | "assets" }) {
  const { t } = useTranslation();

  return (
    <p className="text-caption text-ink-dim" data-testid="shared-edit-in-me">
      {t("household.sharedEditInMePrefix")}{" "}
      <Link
        to={target === "accounts" ? "/wealth/accounts" : "/wealth/assets"}
        className="text-brand-ink underline underline-offset-2"
      >
        {t(
          target === "accounts"
            ? "household.sharedEditInMeAccounts"
            : "household.sharedEditInMeAssets"
        )}
      </Link>
    </p>
  );
}

/** One line of avatars and amounts under a shared stat card: who the figure is made of (UX-DR8). */
export function SharedMemberSplit({
  groups,
  nameOf,
  amountOf,
  testId,
}: {
  groups: ContributionGroup[];
  nameOf: (memberSub: string) => string | null;
  amountOf: (group: ContributionGroup) => number;
  testId?: string;
}) {
  const { t, i18n } = useTranslation();
  const maskProps = useMaskProps();
  const parts = groups.filter((group) => amountOf(group) !== 0);

  if (parts.length === 0) return null;

  return (
    <span className="flex flex-wrap items-center gap-x-2 gap-y-1" data-testid={testId}>
      {parts.map((group) => {
        // The member's OWN face, from the roster, and not the initial of the word "You" — mockup
        // `02-hh-accounts` draws the two members' monograms side by side here, so a "Y" would be
        // the one avatar in the pair that is not a person.
        const monogramName =
          nameOf(group.memberSub) ??
          (group.isMine
            ? t("household.sharedSplitYou")
            : t("household.sharedByMemberUnnamed"));

        return (
          <span key={group.memberSub} className="inline-flex items-center gap-1.5">
            <MemberAvatar name={monogramName} />
            <span className="money">
              <Money
                cents={amountOf(group)}
                locale={i18n.language}
                sign="never"
                {...maskProps}
              />
            </span>
          </span>
        );
      })}
    </span>
  );
}

function SharedAccountRow({ item }: { item: HouseholdContribution }) {
  const { i18n, t } = useTranslation();
  const maskProps = useMaskProps();
  const typeLabel = ACCOUNT_TYPE_KEYS[item.item_type]
    ? t(ACCOUNT_TYPE_KEYS[item.item_type])
    : item.item_type;
  const TypeIcon =
    ACCOUNT_TYPE_ICONS[item.item_type] ?? ACCOUNT_TYPE_ICONS.chequing;

  return (
    <li className="border-b border-line last:border-b-0">
      <div
        className="flex items-center gap-3 py-3.5"
        data-testid="shared-account-row"
      >
        <IconChip icon={TypeIcon} size="sm" />
        <div className="min-w-0 flex-1">
          <span className="truncate text-label font-bold text-ink">
            {item.name}
          </span>
          <p className="text-caption text-ink-dim">
            {[item.institution, typeLabel, item.currency]
              .filter(Boolean)
              .join(" · ")}
          </p>
          <p className="text-caption text-ink-dim" data-testid="shared-as-of">
            <AsOfLine asOf={item.as_of} />
          </p>
        </div>
        {/* Plain text, never the inline-editable money: the underline is the app's own cue for
          * "click to change", and nothing here can be changed. */}
        <span className="money shrink-0 text-label font-bold text-ink">
          <Money
            cents={displayAmountCents(item)}
            locale={i18n.language}
            {...maskProps}
          />
        </span>
        <ViewOnlyLock />
      </div>
    </li>
  );
}

/**
 * One member's shared ACCOUNTS as a card, matching the joint sections above it (`02-hh-accounts`).
 */
export function SharedAccountsGroup({
  group,
  memberName,
}: {
  group: ContributionGroup;
  memberName: string | null;
}) {
  const { i18n } = useTranslation();
  const maskProps = useMaskProps();

  if (group.accounts.length === 0) return null;

  return (
    <Card data-testid="shared-accounts-group">
      <CardHeader>
        <CardTitle>
          <SharedGroupTitle memberName={memberName} isMine={group.isMine} />
        </CardTitle>
        <CardAction className="self-center pr-11">
          <span className="money text-h1 font-bold text-ink">
            <Money
              cents={groupNetCents(group)}
              locale={i18n.language}
              {...maskProps}
            />
          </span>
        </CardAction>
      </CardHeader>
      <CardContent>
        <ul>
          {group.accounts.map((item) => (
            <SharedAccountRow key={item.source_uuid} item={item} />
          ))}
        </ul>
        {group.isMine && <EditItInMe target="accounts" />}
      </CardContent>
    </Card>
  );
}

/**
 * One member's shared ASSETS, in the quiet type-group shape the Assets page uses (`03-hh-assets`).
 */
export function SharedAssetsGroup({
  group,
  memberName,
}: {
  group: ContributionGroup;
  memberName: string | null;
}) {
  const { i18n, t } = useTranslation();
  const maskProps = useMaskProps();

  if (group.assets.length === 0) return null;

  return (
    <section
      className="flex flex-col gap-3"
      data-testid="shared-assets-group"
    >
      <div className="flex items-baseline justify-between gap-3 px-1">
        <h2 className="text-h3 text-ink-dim">
          <SharedGroupTitle memberName={memberName} isMine={group.isMine} />
        </h2>
        <span className="money text-label font-bold text-ink-dim">
          <Money
            cents={sharedAssetsCents(group)}
            locale={i18n.language}
            {...maskProps}
          />
        </span>
      </div>
      {group.assets.map((item) => {
        const typeLabel = ASSET_TYPE_KEYS[item.item_type]
          ? t(ASSET_TYPE_KEYS[item.item_type])
          : item.item_type;
        const TypeIcon = ASSET_TYPE_ICONS[item.item_type] ?? ASSET_TYPE_ICONS.other;

        return (
          <Card key={item.source_uuid} data-testid="shared-asset-row">
            <CardContent>
              <div className="flex items-start gap-3">
                <IconChip icon={TypeIcon} size="sm" />
                <div className="min-w-0 flex-1">
                  <p className="truncate text-h3 font-bold text-ink">
                    {item.name}
                  </p>
                  <p className="text-caption text-ink-dim" data-testid="shared-as-of">
                    {typeLabel} · <AsOfLine asOf={item.as_of} />
                  </p>
                  <p className="money mt-3 text-h1 font-bold text-ink">
                    <Money
                      cents={displayAmountCents(item)}
                      locale={i18n.language}
                      {...maskProps}
                    />
                  </p>
                  {group.isMine && <EditItInMe target="assets" />}
                </div>
                <ViewOnlyLock />
              </div>
            </CardContent>
          </Card>
        );
      })}
    </section>
  );
}

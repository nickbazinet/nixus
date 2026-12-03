import { useTranslation } from "react-i18next";
import { Badge } from "@nixus/shared";
import { AccountAvatar } from "@/components/auth/AccountAvatar";

/**
 * Mockup `06-hh-budget`'s `From <Name>` / `From you` cue on a household expense a member paid for
 * from their own card (FR-24, UX-DR4).
 *
 * The member's face at xs rather than a generic icon: the surface's question at month end is WHOSE
 * card this was, and the roster's avatars are the same two faces the header already shows. A name
 * the roster cannot supply (a network read that has not arrived, a member removed since) reads
 * "From a member" — never a guessed name, and never a bare chip that explains nothing.
 */
export function FromMemberChip({
  name,
  isMine,
}: {
  name: string | null;
  isMine: boolean;
}) {
  const { t } = useTranslation();
  const label = isMine
    ? t("household.fromYou")
    : name != null
      ? t("household.fromMember", { name })
      : t("household.fromAMember");

  return (
    <Badge variant="brand" data-testid="from-member-chip">
      <AccountAvatar
        avatar={null}
        premium={false}
        sizeClassName="size-4"
        alt=""
        name={isMine ? null : name}
        imageTestId="from-member-avatar-image"
        placeholderTestId="from-member-avatar"
      />
      {label}
    </Badge>
  );
}

/**
 * The paying card of a member-added expense: there is none the household holds, and saying so in
 * words is the point of the cell (mockup `06-hh-budget`'s "<Name>'s personal card").
 *
 * It replaces the personal ledger's "Not linked" badge, which would be wrong here twice over: the
 * row is not missing an account, and the account it has is deliberately not the household's (the
 * copy never names the member's card, HD-8).
 */
export function PersonalCardCell({
  name,
  isMine,
}: {
  name: string | null;
  isMine: boolean;
}) {
  const { t } = useTranslation();

  return (
    <span data-testid="paid-personally">
      {isMine
        ? t("household.paidPersonallyYou")
        : name != null
          ? t("household.paidPersonally", { name })
          : t("household.paidPersonallyMember")}
    </span>
  );
}

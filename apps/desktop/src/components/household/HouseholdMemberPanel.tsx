import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { House, MoreHorizontal, Pencil, UserMinus } from "lucide-react";
import {
  Badge,
  Button,
  Card,
  CardContent,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
  Input,
  Label,
} from "@nixus/shared";
import { HOUSEHOLD_NAME_MAX_LENGTH, type HouseholdMembership, type Member } from "@nixus/shared";
import { isHouseholdError, parseAppError } from "@/lib/appError";
import { householdMessageKey } from "@/lib/household";
import { formatHouseholdDate } from "@/lib/householdFormat";
import { LeaveHouseholdDialog } from "@/components/household/LeaveHouseholdDialog";
import { MemberLeftNote } from "@/components/household/MemberLeftNote";
import { RemoveMemberDialog } from "@/components/household/RemoveMemberDialog";
import { useRenameHousehold } from "@/hooks/useHouseholdAdmin";
import { useHouseholdSwitcher } from "@/hooks/useHousehold";
import { useSharedItemCount } from "@/hooks/useShareWithHousehold";

/** The chip each membership state reads as (37.1's vocabulary). */
const STATUS_KEYS: Record<string, string> = {
  active: "household.statusActive",
  grace: "household.statusGrace",
  removed: "household.statusRemoved",
};

/**
 * Mockup `14-set-member`: the household header, Rename, "Open <name>", and one row per member.
 *
 * The roster is the service's (`GET /v1/household/me`) and never the cache's: the cached status
 * knows this computer's own membership and nothing about the partner, so a member list derived
 * from it would be a list of one. While the read is in flight the header still renders from the
 * cache — the name and the member count are what the member came here for, and making them wait
 * on a network call would make Settings feel broken offline (NFR-8).
 *
 * Story 37.3 added the departure affordances: `Remove <Name>…` in the other member's row menu, the
 * `Leave <household>` footer, and the one-time note naming a member who has left.
 */
export function HouseholdMemberPanel({
  householdName,
  membership,
}: {
  readonly householdName: string;
  readonly membership: HouseholdMembership | null;
}) {
  const { t, i18n } = useTranslation();
  const switcher = useHouseholdSwitcher();
  const sharedItemCount = useSharedItemCount();
  const [renaming, setRenaming] = useState(false);
  const [leaving, setLeaving] = useState(false);
  const [removing, setRemoving] = useState<Member | null>(null);

  const members = membership?.members ?? [];
  const live = members.filter((member) => member.status !== "removed");
  const maxMembers = membership?.household.max_members ?? live.length;
  const full = live.length >= maxMembers;
  const name = membership?.household.name ?? householdName;
  const selfSub = membership?.member_sub ?? null;
  const partner = live.find((member) => member.member_sub !== selfSub) ?? null;
  // The most recent tombstone, which is the departure the remaining member has not been told
  // about yet. 37.1 keeps `MEMBER#` rows for ever, so a household can accumulate several.
  const tombstones = members
    .filter((member) => member.status === "removed" && member.removed_at !== null)
    .sort((a, b) => (a.removed_at ?? "").localeCompare(b.removed_at ?? ""));
  const departed: Member | undefined = tombstones[tombstones.length - 1];

  return (
    <Card data-testid="household-member-panel">
      <CardContent className="flex flex-col gap-0">
        <div className="flex items-start gap-3 pb-4">
          <span
            aria-hidden="true"
            className="flex size-10 shrink-0 items-center justify-center rounded-full bg-brand-soft text-brand-ink"
          >
            <House className="size-5" />
          </span>
          <div className="min-w-0 flex-1">
            <h2
              className="truncate font-display text-h1 text-ink"
              data-testid="household-name"
            >
              {name}
            </h2>
            <p className="mt-1 text-caption text-ink-dim">
              {membership !== null
                ? t("household.memberCount", {
                    count: live.length,
                    max: maxMembers,
                  })
                : t("household.rosterUnavailable")}
              {full ? ` · ${t("household.householdFullNote")}` : ""}
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <Button
              variant="outline"
              size="sm"
              onClick={() => setRenaming(true)}
              data-testid="household-rename-open"
            >
              <Pencil aria-hidden="true" />
              {t("household.rename")}
            </Button>
            {switcher.visible && switcher.context === "me" ? (
              <Button
                size="sm"
                disabled={switcher.pending}
                onClick={() =>
                  switcher.select("household", () =>
                    toast.error(t("household.switchFailed"))
                  )
                }
                data-testid="household-open"
              >
                {t("household.openHousehold", { name })}
              </Button>
            ) : null}
          </div>
        </div>

        {members.length > 0 ? (
          <ul className="flex flex-col" data-testid="household-members">
            {members.map((member) => (
              <MemberRow
                key={member.member_sub}
                member={member}
                isSelf={member.member_sub === selfSub}
                // Mockup `14-set-member`'s "· shares N items": known for THIS member only, from
                // the flags on their own ledger. A partner's count lives in their projection,
                // which Settings (a personal-ledger surface) cannot read — so their row omits the
                // clause rather than guessing a number about someone else's privacy.
                sharedItemCount={
                  member.member_sub === selfSub ? sharedItemCount : null
                }
                locale={i18n.language}
                onRemove={() => setRemoving(member)}
              />
            ))}
          </ul>
        ) : null}

        {departed !== undefined && departed.removed_at !== null ? (
          <div className="border-t border-line pt-4">
            <MemberLeftNote
              householdId={membership?.household.household_id ?? ""}
              householdName={name}
              memberName={departed.display_name}
              memberSub={departed.member_sub}
              removedAt={departed.removed_at}
            />
          </div>
        ) : null}

        {/* Mockup `14-set-member`'s footer: leaving is the last thing on the page and it is stated
          * with its consequence beside it, so the button is never the first mention of the copy. */}
        <div className="flex items-start gap-3 border-t border-line pt-4">
          <div className="min-w-0 flex-1">
            <p className="text-label text-ink">
              {t("household.leaveSectionTitle", { household: name })}
            </p>
            <p className="mt-0.5 text-caption text-ink-dim">
              {t("household.leaveSectionBody", {
                name: partner?.display_name ?? t("household.leavePartnerFallback"),
              })}
            </p>
          </div>
          {/* `outline` here and `destructive` on the dialog's confirm: the entry point opens a
            * dialog and destroys nothing, so the solid `--over` fill is reserved for the control
            * that actually leaves (the mockup draws it exactly this way). */}
          <Button
            variant="outline"
            size="sm"
            className="shrink-0 border-over/40 text-over-ink hover:border-over hover:bg-over-bg"
            onClick={() => setLeaving(true)}
            data-testid="household-leave-open"
          >
            {t("household.leaveCta")}
          </Button>
        </div>
      </CardContent>

      <RenameHouseholdDialog
        open={renaming}
        currentName={name}
        onOpenChange={setRenaming}
      />

      <LeaveHouseholdDialog
        open={leaving}
        householdName={name}
        partnerName={partner?.display_name ?? null}
        // 38.1's share flags are not on this surface yet, so the fact is stated without naming the
        // items. Never omitted: the partner loses sight of them either way.
        sharedItemNames={[]}
        onOpenChange={setLeaving}
      />

      {removing !== null ? (
        <RemoveMemberDialog
          open
          householdName={name}
          memberName={removing.display_name}
          memberSub={removing.member_sub}
          onOpenChange={(next: boolean) => {
            if (!next) setRemoving(null);
          }}
        />
      ) : null}
    </Card>
  );
}

function MemberRow({
  member,
  isSelf,
  sharedItemCount,
  locale,
  onRemove,
}: {
  readonly member: Member;
  readonly isSelf: boolean;
  /** How many personal items this member shares, or `null` when this computer cannot know. */
  readonly sharedItemCount: number | null;
  readonly locale: string;
  readonly onRemove: () => void;
}) {
  const { t } = useTranslation();
  const statusKey = STATUS_KEYS[member.status] ?? "household.statusActive";
  // Offered for a LIVE OTHER member only: 37.1 refuses self-removal through this route as a
  // malformed request and `client::delete_member` refuses it before the request is even formed, so
  // a menu on one's own row could only ever be a control that fails. A `removed` tombstone has
  // nothing left to remove.
  const removable = !isSelf && member.status !== "removed";
  // "Member since Dec 2 · shares 2 items". Each clause is dropped rather than rendered empty when
  // its fact is missing: a row reading "· shares items" would be worse than the date alone.
  const subLine = [
    t("household.memberSince", {
      date: formatHouseholdDate(member.joined_at, locale),
    }),
    sharedItemCount !== null && sharedItemCount > 0
      ? t("household.memberSharesItems", { count: sharedItemCount })
      : null,
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <li
      className="flex items-center gap-3 border-t border-line py-3"
      data-testid="household-member-row"
      data-member-status={member.status}
    >
      <span
        aria-hidden="true"
        className="flex size-9 shrink-0 items-center justify-center rounded-full bg-brand text-label text-brand-on"
      >
        {member.display_name.charAt(0).toUpperCase()}
      </span>
      <div className="min-w-0 flex-1">
        <p className="truncate text-label text-ink">
          {isSelf
            ? t("household.memberYou", { name: member.display_name })
            : member.display_name}
        </p>
        <p className="mt-0.5 text-caption text-ink-dim" data-testid="household-member-meta">
          {subLine}
        </p>
      </div>
      <Badge
        variant={member.status === "active" ? "good" : "neutral"}
        data-testid="household-member-status"
      >
        {t(statusKey)}
      </Badge>
      {removable ? (
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                className="shrink-0 text-ink-dim hover:text-ink"
                aria-label={t("household.memberActions", { name: member.display_name })}
                data-testid="household-member-menu"
              />
            }
          >
            <MoreHorizontal aria-hidden="true" />
          </DropdownMenuTrigger>
          {/* The floor is load-bearing, the picker row menu's reasoning: anchored to an icon
            * button the content collapses to `min-w-32`, narrower than the label in either
            * locale, which breaks it onto two lines and reads as two actions. */}
          <DropdownMenuContent align="end" className="min-w-56">
            <DropdownMenuItem
              variant="destructive"
              onClick={onRemove}
              className="whitespace-nowrap"
              data-testid="household-remove-open"
            >
              <UserMinus aria-hidden="true" />
              {t("household.removeCta", { name: member.display_name })}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      ) : null}
    </li>
  );
}

/**
 * FR-15's rename, through `PATCH /v1/household` (member-only).
 *
 * The dialog stays open on a refusal and reports inline: the one refusal this call can make is
 * `household_read_only` for a `grace` membership (HD-9), which is a fact about the plan rather
 * than about the name, and the member needs to read it beside the field they just filled in.
 */
function RenameHouseholdDialog({
  open,
  currentName,
  onOpenChange,
}: {
  readonly open: boolean;
  readonly currentName: string;
  readonly onOpenChange: (open: boolean) => void;
}) {
  const { t } = useTranslation();
  const rename = useRenameHousehold();
  const [name, setName] = useState(currentName);
  const [failure, setFailure] = useState<string | null>(null);

  const pending = rename.isPending;
  const canSubmit = name.trim().length > 0 && name.trim() !== currentName && !pending;

  const submit = () => {
    if (!canSubmit) return;
    setFailure(null);
    rename.mutate(name.trim(), {
      onSuccess: () => onOpenChange(false),
      onError: (error) => {
        const parsed = parseAppError(error);
        setFailure(
          isHouseholdError(parsed)
            ? t(householdMessageKey(parsed.code))
            : t("household.errorUnavailable")
        );
      },
    });
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next: boolean) => {
        if (pending) return;
        if (next) {
          setName(currentName);
          setFailure(null);
        }
        onOpenChange(next);
      }}
    >
      <DialogContent data-testid="household-rename-dialog">
        <DialogHeader>
          <DialogTitle>{t("household.renameTitle")}</DialogTitle>
          <DialogDescription>{t("household.renameSubtitle")}</DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="household-rename-input">
            {t("household.fieldName")}
          </Label>
          <Input
            id="household-rename-input"
            value={name}
            maxLength={HOUSEHOLD_NAME_MAX_LENGTH}
            onChange={(event) => setName(event.target.value)}
            data-testid="household-rename-input"
          />
        </div>

        {failure !== null ? (
          <p
            role="status"
            className="text-caption text-caution-ink"
            data-testid="household-rename-error"
          >
            {failure}
          </p>
        ) : null}

        <DialogFooter>
          <Button
            variant="outline"
            disabled={pending}
            onClick={() => onOpenChange(false)}
            data-testid="household-rename-cancel"
          >
            {t("household.cancel")}
          </Button>
          <Button
            disabled={!canSubmit}
            onClick={submit}
            data-testid="household-rename-submit"
          >
            {t("household.renameSubmit")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

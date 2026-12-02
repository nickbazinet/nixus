import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { House, Pencil } from "lucide-react";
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
  Input,
  Label,
} from "@nixus/shared";
import { HOUSEHOLD_NAME_MAX_LENGTH, type HouseholdMembership, type Member } from "@nixus/shared";
import { isHouseholdError, parseAppError } from "@/lib/appError";
import { householdMessageKey } from "@/lib/household";
import { formatHouseholdDate } from "@/lib/householdFormat";
import { useRenameHousehold } from "@/hooks/useHouseholdAdmin";
import { useHouseholdSwitcher } from "@/hooks/useHousehold";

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
 * The leave and remove affordances of the mockup are deliberately NOT here: they are Story 37.3's,
 * and a control that cannot complete its own consequence (the private copy) is worse than one that
 * is not there yet.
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
  const [renaming, setRenaming] = useState(false);

  const members = membership?.members ?? [];
  const live = members.filter((member) => member.status !== "removed");
  const maxMembers = membership?.household.max_members ?? live.length;
  const full = live.length >= maxMembers;
  const name = membership?.household.name ?? householdName;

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
                isSelf={member.member_sub === membership?.member_sub}
                locale={i18n.language}
              />
            ))}
          </ul>
        ) : null}
      </CardContent>

      <RenameHouseholdDialog
        open={renaming}
        currentName={name}
        onOpenChange={setRenaming}
      />
    </Card>
  );
}

function MemberRow({
  member,
  isSelf,
  locale,
}: {
  readonly member: Member;
  readonly isSelf: boolean;
  readonly locale: string;
}) {
  const { t } = useTranslation();
  const statusKey = STATUS_KEYS[member.status] ?? "household.statusActive";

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
        <p className="mt-0.5 text-caption text-ink-dim">
          {t("household.memberSince", {
            date: formatHouseholdDate(member.joined_at, locale),
          })}
        </p>
      </div>
      <Badge
        variant={member.status === "active" ? "good" : "neutral"}
        data-testid="household-member-status"
      >
        {t(statusKey)}
      </Badge>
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

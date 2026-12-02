import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Mail } from "lucide-react";
import { Button, Card, CardContent, Input } from "@nixus/shared";
import { HOUSEHOLD_DEFAULT_MAX_MEMBERS } from "@nixus/shared";
import { isHouseholdError, parseAppError } from "@/lib/appError";
import { householdMessageKey } from "@/lib/household";
import {
  useInvitePartner,
  useRevokeInvite,
  type SentInvite,
} from "@/hooks/useHouseholdAdmin";
import { formatHouseholdDate } from "@/lib/householdFormat";

/**
 * Mockup `12-set-invite`: the address field, and one pending row per invitation THIS computer
 * sent (FR-6, FR-7, FR-8).
 *
 * The pending row's address comes from this computer's own record and from nowhere else, because
 * nowhere else has it: `Invite.email` is always `null` on the wire (NFR-5 — the service keeps the
 * address only as a keyed HMAC) and no service route lists the inviting household's invitations.
 * The honest consequence, and it is visible rather than hidden: an invitation sent from the
 * member's OTHER computer has no row here, since this one does not know who it was sent to.
 *
 * "Nixus doesn't send an email" is on every row and not in a help article: nothing in this product
 * sends mail, so an invitation nobody is told about is an invitation that silently expires after
 * seven days. The name in that sentence is the local part of the address the member typed, which
 * is the only name this computer has for a person who is not a member yet.
 *
 * At capacity the field is replaced by "Household is full" rather than disabled: a disabled field
 * with no explanation reads as a bug, and FR-8 counts live members PLUS pending invitations, which
 * is why one pending row can fill a two-person household.
 */
export function InvitePartnerCard({
  liveMembers,
  maxMembers = HOUSEHOLD_DEFAULT_MAX_MEMBERS,
  sentInvites,
}: {
  readonly liveMembers: number;
  readonly maxMembers?: number;
  readonly sentInvites: readonly SentInvite[];
}) {
  const { t, i18n } = useTranslation();
  const invite = useInvitePartner();
  const revoke = useRevokeInvite();

  const [email, setEmail] = useState("");
  const [failure, setFailure] = useState<string | null>(null);

  const full = liveMembers + sentInvites.length >= maxMembers;
  const pending = invite.isPending;
  const canSend = email.trim().length > 0 && !pending && !full;

  const describe = (error: unknown): string => {
    const parsed = parseAppError(error);
    return isHouseholdError(parsed)
      ? t(householdMessageKey(parsed.code))
      : t("household.errorUnavailable");
  };

  const send = () => {
    if (!canSend) return;
    setFailure(null);
    invite.mutate(email.trim(), {
      onSuccess: () => setEmail(""),
      onError: (error) => setFailure(describe(error)),
    });
  };

  return (
    <Card data-testid="household-invite-card">
      <CardContent className="flex flex-col gap-4">
        <div>
          <h2 className="font-display text-h1 text-ink">
            {t("household.inviteTitle")}
          </h2>
          <p className="mt-1 text-caption text-ink-dim">
            {t("household.inviteBody")}
          </p>
        </div>

        {full ? (
          <p
            role="status"
            className="text-label text-ink"
            data-testid="household-invite-full"
          >
            {t("household.inviteFull")}
            <span className="mt-0.5 block text-caption font-normal text-ink-dim">
              {t("household.inviteFullBody")}
            </span>
          </p>
        ) : (
          <div className="flex items-start gap-2">
            <div className="min-w-0 flex-1">
              <Input
                type="email"
                aria-label={t("household.inviteEmailLabel")}
                value={email}
                placeholder={t("household.inviteEmailPlaceholder")}
                onChange={(event) => setEmail(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    send();
                  }
                }}
                data-testid="household-invite-email"
              />
            </div>
            <Button
              disabled={!canSend}
              onClick={send}
              data-testid="household-invite-submit"
            >
              {t("household.inviteSubmit")}
            </Button>
          </div>
        )}

        {failure !== null ? (
          <p
            role="status"
            className="text-caption text-caution-ink"
            data-testid="household-invite-error"
          >
            {failure}
          </p>
        ) : null}

        {sentInvites.length > 0 ? (
          <ul
            role="status"
            className="flex flex-col gap-2"
            data-testid="household-pending-invites"
          >
            {sentInvites.map((row) => (
              <li
                key={row.invite_id}
                className="flex items-start gap-3 rounded-lg bg-glass px-card-pad py-3"
                data-testid="household-pending-invite"
              >
                <Mail
                  aria-hidden="true"
                  className="mt-0.5 size-4 shrink-0 text-brand-ink"
                />
                <div className="min-w-0 flex-1">
                  <p className="truncate text-label text-ink">{row.email}</p>
                  <p className="mt-0.5 text-caption text-ink-dim">
                    {t("household.pendingExpires", {
                      date: formatHouseholdDate(row.expires_at, i18n.language),
                    })}
                  </p>
                  <p className="mt-0.5 text-caption font-medium text-ink">
                    {t("household.pendingNoEmail", {
                      name: invitedName(row.email),
                    })}
                  </p>
                </div>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={revoke.isPending}
                  onClick={() => {
                    setFailure(null);
                    revoke.mutate(row.invite_id, {
                      onError: (error) => setFailure(describe(error)),
                    });
                  }}
                  data-testid="household-revoke-invite"
                >
                  {t("household.revoke")}
                </Button>
              </li>
            ))}
          </ul>
        ) : null}
      </CardContent>
    </Card>
  );
}

/**
 * The name to use in "let <Name> know": the address's local part, capitalised.
 *
 * It is a guess and it is the only one available — an invitee is not a member, so there is no
 * display name anywhere to read — and it is better than the alternative, which is addressing the
 * member's partner by their full email inside a sentence.
 */
function invitedName(email: string): string {
  const local = email.split("@")[0] ?? email;
  const first = local.split(/[._+-]/)[0] ?? local;
  if (first.length === 0) return email;

  return first.charAt(0).toUpperCase() + first.slice(1);
}

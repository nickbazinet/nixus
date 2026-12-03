import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "@tanstack/react-router";
import { Button, Card, CardContent } from "@nixus/shared";
import { BillingUpgradeAction } from "@/components/billing/BillingUpgradeAction";
import { CreateHouseholdDialog } from "@/components/household/CreateHouseholdDialog";
import { HouseholdEligibilityChecklist } from "@/components/household/HouseholdEligibilityChecklist";
import { HouseholdMemberPanel } from "@/components/household/HouseholdMemberPanel";
import { InvitePartnerCard } from "@/components/household/InvitePartnerCard";
import { WhatYouShareCard } from "@/components/household/WhatYouShareCard";
import { WhatMemberCanSeeCard } from "@/components/household/WhatMemberCanSeeCard";
import { useHouseholdSettings } from "@/hooks/useHouseholdAdmin";
import { useActiveProfile } from "@/hooks/useDatasets";
import { useUserProfile } from "@/hooks/useProfile";
import { deriveProfileSource } from "@/lib/profileSource";

/**
 * Settings › Household: the one surface that forms a household, invites into it, and shows who is
 * in it (FR-1, FR-3, FR-6, FR-7, FR-8, FR-15; mockups `10-set-ineligible`, `12-set-invite`,
 * `14-set-member`).
 *
 * Three states and they are decided in this order, which is the order of what the member can do:
 *
 * 1. a MEMBER sees the household and its people, plus the invite card while there is a free slot;
 * 2. a non-member who is ELIGIBLE sees the pitch and `Create a household`;
 * 3. anyone else sees the checklist of what is missing, with the one action per row they can take.
 *
 * Membership is read first and never gated on eligibility: FR-41's grace week keeps a member whose
 * plan lapsed inside their household read-only, and showing them an eligibility checklist instead
 * of their household would tell them they had been removed from it.
 */
export function HouseholdSettings() {
  const { t } = useTranslation();
  const settings = useHouseholdSettings();
  const [creating, setCreating] = useState(false);

  const activeProfile = useActiveProfile();
  const source = deriveProfileSource(activeProfile.data);
  const profile = useUserProfile(source.source_key);
  const prefilledName = profile.data?.first_name ?? "";

  if (settings.member) {
    const membership = settings.me?.membership ?? null;
    const live = (membership?.members ?? []).filter(
      (member) => member.status !== "removed"
    );
    // Before the roster arrives this computer knows of exactly one member: itself. The invite card
    // is still correct — the pending rows are local, and the service refuses `household_full`
    // anyway, which is the only authority on capacity.
    const liveMembers = membership === null ? 1 : live.length;
    // The other live member, for the privacy card's title. `null` while the roster is in flight or
    // in a household of one: UX-DR19's card is about the BOUNDARY, which holds either way, and
    // naming the wrong person on a privacy claim is the one mistake it may not make.
    const partnerName =
      live.find((member) => member.member_sub !== membership?.member_sub)
        ?.display_name ?? null;

    return (
      <div className="flex flex-col gap-grid-gap" data-testid="household-settings">
        <HouseholdMemberPanel
          householdName={settings.status?.household_name ?? ""}
          membership={membership}
        />
        <InvitePartnerCard
          liveMembers={liveMembers}
          maxMembers={membership?.household.max_members}
          sentInvites={settings.sentInvites}
        />
        {/* Mockup `14-set-member` sets these two side by side, and they are one thought in two
          * halves: what crosses (FR-17) and what cannot (UX-DR19). Both render nothing in
          * household view, where the open ledger is not the member's own. */}
        <div className="grid gap-grid-gap md:grid-cols-2 md:items-start">
          <WhatYouShareCard />
          <WhatMemberCanSeeCard
            householdName={
              settings.status?.household_name ?? membership?.household.name ?? ""
            }
            memberName={partnerName}
          />
        </div>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-grid-gap" data-testid="household-settings">
      <Card>
        <CardContent className="flex flex-col gap-4">
          <div className="flex items-start gap-4">
            <div className="min-w-0 flex-1">
              <h2 className="font-display text-h1 text-ink">
                {t("household.introTitle")}
              </h2>
              <p className="mt-1 text-body text-ink-dim">
                {t("household.introBody")}
              </p>
            </div>
          </div>

          <HouseholdEligibilityChecklist
            eligibility={settings.eligibility}
            planAction={
              <BillingUpgradeAction
                labelKey="household.upgradeAdvance"
                testId="household-see-plans"
              />
            }
            syncAction={<TurnOnSyncAction enabled={settings.eligibility.plan} />}
          />

          {settings.eligibility.eligible ? (
            <div>
              <Button
                onClick={() => setCreating(true)}
                data-testid="household-create-open"
              >
                {t("household.createCta")}
              </Button>
            </div>
          ) : null}
        </CardContent>
      </Card>

      <CreateHouseholdDialog
        open={creating}
        defaultDisplayName={prefilledName}
        onOpenChange={setCreating}
        onCreated={() => undefined}
      />
    </div>
  );
}

/**
 * `Turn on sync`, DISABLED until the capability is granted (the story's own wording).
 *
 * Disabled rather than hidden, and with a reason beside it: the member has to know that both rows
 * are required, and a control that appeared only after they paid would make the checklist read as
 * one item. It links to the sync settings rather than enabling sync itself — turning sync on is a
 * flow with its own choices (link or replace, AD-15), and a household page may not shortcut it.
 */
function TurnOnSyncAction({ enabled }: { readonly enabled: boolean }) {
  const { t } = useTranslation();

  if (!enabled) {
    return (
      <div className="flex flex-col items-end gap-1">
        <Button
          variant="outline"
          size="sm"
          disabled
          data-testid="household-turn-on-sync"
        >
          {t("household.turnOnSync")}
        </Button>
      </div>
    );
  }

  return (
    <Button
      variant="outline"
      size="sm"
      render={<Link to="/settings/ai-provider" search={{ section: "data" }} />}
      data-testid="household-turn-on-sync"
    >
      {t("household.turnOnSync")}
    </Button>
  );
}

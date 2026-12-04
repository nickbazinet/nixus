import { useEffect, useRef, useState } from "react";
import { Link, useNavigate } from "@tanstack/react-router";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ArrowLeftRight, CreditCard, LogIn, LogOut, User, Users } from "lucide-react";
import {
  Button,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@nixus/shared";
import { cn } from "@/lib/utils";
import { householdIdOfDataset } from "@/lib/householdScope";
import {
  useAuthSession,
  useBillingEntitlementState,
  usePremiumEntitlement,
  useSignIn,
  useSignOut,
} from "@/hooks/useAuth";
import { useUserAvatar } from "@/hooks/useProfile";
import { AccountAvatar } from "@/components/auth/AccountAvatar";
import { PlanTierBadge } from "@/components/auth/PlanTierBadge";
import { useActiveProfile } from "@/hooks/useDatasets";
import { deriveProfileSource } from "@/lib/profileSource";
import { queryKeys } from "@/lib/constants";
import { isBillingError, parseAppError } from "@/lib/appError";
import {
  billingMessageKey,
  billingNeedsSignIn,
  holdsPaidPlan,
  planTierOf,
  useOpenBillingPortal,
} from "@/lib/billing";

type SessionState =
  | "loading"
  | "logged-out"
  | "logged-in"
  | "session-expired"
  | "unavailable";

const TRIGGER_TESTID = "profile-menu-trigger";

/**
 * Reached for a confirmed `cloud-linked` profile AND for an open HOUSEHOLD one — a household
 * dataset records an account too (`is_signed_in` is Rust's single statement about it, Story
 * 36.11), so the member keeps the one control that shows their own face and opens their own
 * account while the shared ledger is on screen. Without that branch the household view fell
 * through to the bare "Switch profile" button at the bottom of this file.
 *
 * `unavailable` is still a live path, not defensive padding: `get_auth_session` rejects when the
 * keyring entry cannot be decoded, and a cloud-linked profile whose payload carries no recognised
 * `status` lands here too. That row must render a silent, benign affordance — a toast or an error
 * surface would fire on a header that is mounted on every screen, and Base UI's focus trap would
 * aria-hide the app if it were ever promoted to a dialog.
 */
function deriveState(
  isLoading: boolean,
  isError: boolean,
  status: "LoggedOut" | "LoggedIn" | "SessionExpired" | undefined,
): SessionState {
  if (isLoading) {
    return "loading";
  }
  if (isError) {
    return "unavailable";
  }
  switch (status) {
    case "LoggedOut":
      return "logged-out";
    case "LoggedIn":
      return "logged-in";
    case "SessionExpired":
      return "session-expired";
    default:
      return "unavailable";
  }
}

/**
 * Top-right header entry point for the Nixus account: identity when signed in, a way in when not.
 * Propless and self-contained, mirroring UpdateChecker — the header mounts it unconditionally and
 * the component decides what it has to show.
 *
 * `get_active_profile` is the profile-kind authority and it is read *first*: a local profile is a
 * purely local concept (NFR7), so this menu is wholly auth-unaware while one is open — no keyring
 * read, no Cognito refresh, no identity, no expiry. Only a confirmed `cloud-linked` profile has an
 * account to show, and only it enables the session query.
 *
 * It owns no auth state of its own: every reader of the account goes through the same
 * `["auth", "session"]` cache entry, so no two surfaces can drift from each other. The signed-in
 * badge is likewise not computed here — Rust compares the session's subject to the profile's own
 * and answers with a boolean (AD-10).
 */
export function ProfileMenu() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const activeProfile = useActiveProfile();
  const signIn = useSignIn();
  const signOut = useSignOut();
  const portal = useOpenBillingPortal();
  const [open, setOpen] = useState(false);
  const expiredNotifiedRef = useRef(false);

  const cloudProfile =
    activeProfile.data !== undefined &&
    activeProfile.data !== null &&
    (activeProfile.data.kind === "cloud-linked" ||
      householdIdOfDataset(activeProfile.data) !== null)
      ? activeProfile.data
      : null;
  // One dataset is open at a time (AD-6), so the OPEN profile's kind already answers "is the
  // shared ledger on screen" — no `useInHouseholdView` here, because this menu is mounted on
  // every surface and the answer is a field it has already read (D11).
  const inHouseholdView =
    cloudProfile !== null && householdIdOfDataset(cloudProfile) !== null;
  const session = useAuthSession({ enabled: cloudProfile !== null });

  // Read through the gate, never straight off the query: a disabled useQuery still serves whatever
  // `/profile` or the retirement hooks have already written into the shared `["auth", "session"]`
  // entry, so an ungated read would let a local profile inherit — and announce — a SessionExpired it
  // is not allowed to know about.
  const state =
    cloudProfile === null
      ? null
      : deriveState(session.isLoading, session.isError, session.data?.status);
  const account =
    cloudProfile !== null && session.data?.status === "LoggedIn"
      ? session.data
      : null;

  // The trigger's gold ring is a claim about hosted AI, so `hosted_ai` is the right thing for it to
  // test. The hook owns profile/session gating and costs no extra IPC. What it is not allowed to
  // decide is the plan named in the menu, or whether the account has a plan to manage.
  const isPremium = usePremiumEntitlement();

  // The CAPABILITY answer, which is a different question from the one above and the reason this
  // menu reads two: "has a paid plan" is "holds at least one capability", and a Classic
  // subscriber holds `multi_device_sync` without ever holding `hosted_ai`. The plan NAMED in the
  // menu (Free, Classic, Advance) comes from the same answer, as a display-only label.
  const entitlement = useBillingEntitlementState();
  const planTier = planTierOf(entitlement);

  // The source key is DERIVED from the active-profile query rather than read through a command of
  // its own: this header is always mounted, so a new `invoke()` here would put every existing
  // Playwright spec's mock one command short and render the shell in its error state (D11).
  // Gated on a confirmed account for the same reason the session read is: a picture belongs to a
  // Nixus Cloud account, so an ungated read would open the OS secure store for a local profile.
  const source = deriveProfileSource(activeProfile.data);
  const avatar = useUserAvatar({
    sourceKey: source.source_key,
    enabled: account !== null,
  });

  const startCloudFlow = () => {
    signIn.mutate(
      { intent: { kind: "Login" }, entry: "SignIn" },
      { onError: () => toast.error(t("datasets.cloudFailed")) },
    );
  };

  /* Opens the Stripe-hosted Customer Portal in the system browser. The menu is deliberately held
   * open across the round trip (`closeOnClick={false}` below): launching a browser is slow enough
   * to invite a second click, and a closed menu would have nowhere to show that the first one was
   * accepted.
   *
   * A sign-in refusal is routed back into the account layer rather than toasted: `resetQueries`
   * drops the identity this menu is drawing from, so it re-derives into the state where signing
   * back in is the offered action — which is the recovery that actually works. Every other code
   * is a real refusal of this request and is reported as one. `client_too_old` deliberately
   * lands here and NOT in the sign-in branch: it means install a newer Nixus, and signing the
   * user out over it is the confusion AD-12 forbids. */
  const openPortal = () => {
    if (portal.isPending) return;
    portal.mutate(undefined, {
      onError: (error: unknown) => {
        const parsed = parseAppError(error);
        if (isBillingError(parsed) && billingNeedsSignIn(parsed.code)) {
          void queryClient.resetQueries({ queryKey: queryKeys.auth.session });
          return;
        }
        toast.error(
          isBillingError(parsed)
            ? t(billingMessageKey(parsed.code))
            : t("billing.errorUnavailable"),
        );
      },
    });
  };

  // Keyed on the derived status rather than on the query result: a refetch that returns the same
  // SessionExpired state must not re-announce it, or a user with a dead refresh token collects a
  // toast per window focus. The ref re-arms only once the session is something else again.
  useEffect(() => {
    if (state !== "session-expired") {
      expiredNotifiedRef.current = false;
      return;
    }
    if (!expiredNotifiedRef.current) {
      expiredNotifiedRef.current = true;
      toast.error(t("profile.sessionExpired"));
    }
  }, [state, t]);

  // A cloud-linked profile renders the panel even while signed out: the badge is the whole point of
  // Story 35.4, and it has to be readable in exactly the state where signing back in is the answer.
  if (cloudProfile !== null) {
    const displayName = account?.name?.trim() ?? "";
    const menuEmail = account?.email ?? cloudProfile.label;
    const showPremium = state === "logged-in" && isPremium;
    const showTier = state === "logged-in" && planTier !== null;

    return (
      <DropdownMenu open={open} onOpenChange={setOpen}>
        <DropdownMenuTrigger
          render={
            <Button
              variant="ghost"
              size="icon"
              // `size-10` overrides the variant's own `size-9`: a 36px monogram needs a target
              // bigger than itself. Safe to grow only because TopBar lays this out in the
              // right-hand cluster, which keeps its size while the search field shrinks.
              className={cn(
                "size-10",
                state === "session-expired" && "text-caution-ink",
              )}
              aria-label={
                showTier
                  ? t("profile.accountMenuTier", {
                      email: menuEmail,
                      tier: t(`profile.tier.${planTier}`),
                    })
                  : t("profile.accountMenu", { email: menuEmail })
              }
              data-testid={TRIGGER_TESTID}
              data-auth-state={state}
              data-premium={showPremium ? "true" : undefined}
              data-tier={showTier ? planTier : undefined}
              data-cloud-status={
                cloudProfile.is_signed_in ? "signed-in" : "signed-out"
              }
            />
          }
        >
          <AccountAvatar
            avatar={avatar.data}
            premium={showPremium}
            sizeClassName="size-9"
            // Decorative: the trigger's own `aria-label` already names the account this picture
            // belongs to, so an alt here would only say it twice.
            alt=""
            imageTestId="profile-menu-avatar"
            placeholderTestId="profile-menu-icon"
            name={displayName || account?.email || cloudProfile.label}
          />
        </DropdownMenuTrigger>

        {/* The explicit width is load-bearing: DropdownMenuContent is `w-(--anchor-width) min-w-32`,
         * so anchored to a 40px icon button it collapses to the 128px floor and truncates every
         * address the panel exists to show. */}
        <DropdownMenuContent
          align="end"
          className="w-68"
          data-testid="profile-menu-panel"
        >
          {/* The identity block: read, never actuated, and hairline-separated from the actions
            * below it exactly as a card's header is from its rows. */}
          <DropdownMenuGroup className="-mx-1 -mt-1 mb-1 border-b border-line px-3 py-2.5">
            {!cloudProfile.is_signed_in ? (
              // Read, never actuated, so a plain element for the same reason the address below is
              // one: a menu item here would take roving focus for a label.
              <div
                className="text-caption text-ink-dim"
                data-testid="profile-menu-cloud-status"
              >
                {t("datasets.signedOut")}
              </div>
            ) : null}

            {account !== null ? (
              <>
                <DropdownMenuLabel className="px-0 pt-0 pb-0.5 text-micro uppercase tracking-[0.1em]">
                  {t("profile.signedInAs")}
                </DropdownMenuLabel>
                {/* Plain elements, not DropdownMenuItems: identity is read, never actuated, and menu
                 * items take roving focus and typeahead that would strand the keyboard here. */}
                <div
                  className="truncate text-label text-ink"
                  title={account.email}
                  data-testid="profile-menu-email"
                >
                  {account.email}
                </div>
                {displayName ? (
                  <div
                    className="truncate text-caption text-ink-dim"
                    title={displayName}
                    data-testid="profile-menu-name"
                  >
                    {displayName}
                  </div>
                ) : null}
                {/* A plain element for the same reason the identity rows above are. The plan is a
                 * durable account fact, never `good` or `caution`, and it only renders once the
                 * entitlement is ESTABLISHED: an unreachable server must not read as "Free". The
                 * word remains the carrier, so forced colors lose nothing when the colour ramp is
                 * flattened. */}
                {planTier !== null ? (
                  <div
                    className="mt-1.5 flex items-center"
                    data-testid="profile-menu-tier"
                  >
                    <PlanTierBadge tier={planTier} />
                  </div>
                ) : null}
              </>
            ) : null}
          </DropdownMenuGroup>

          {account !== null ? (
            // `render` rather than a nested anchor: Base UI's menu item owns roving focus and
            // typeahead, and an anchor child would take the tab stop away from it.
            <DropdownMenuItem
              render={<Link to="/profile" data-testid="profile-menu-profile" />}
            >
              <User aria-hidden="true" />
              {t("profile.menuItem")}
            </DropdownMenuItem>
          ) : null}

          {account !== null && planTier === "advance" ? (
            <DropdownMenuItem
              render={
                <Link to="/settings/household" data-testid="profile-menu-household" />
              }
            >
              <Users aria-hidden="true" />
              {t("household.settingsNav")}
            </DropdownMenuItem>
          ) : null}

          {/* Gated on the capability LIST, never on a tier and never on the hosted-AI boolean.
            *
            * The boolean was wrong in both directions. A Classic subscriber holds
            * `multi_device_sync` and no `hosted_ai`, so a paying customer could not reach the
            * Portal to manage or cancel their own subscription. And the boolean is fail-closed, so
            * it reads the same `false` for "verified free" as for "the entitlement could not be
            * established" — `holdsPaidPlan` requires `established`, which is why an unreachable
            * server hides this row rather than offering a Portal session that would be refused. */}
          {account !== null && holdsPaidPlan(entitlement) ? (
            <DropdownMenuItem
              closeOnClick={false}
              disabled={portal.isPending}
              onClick={openPortal}
              data-testid="profile-menu-manage-plan"
              data-pending={portal.isPending ? "true" : undefined}
            >
              <CreditCard aria-hidden="true" />
              {portal.isPending ? t("billing.opening") : t("billing.managePlan")}
            </DropdownMenuItem>
          ) : null}


          {/* Sign-in, never migrate: this profile is already linked, so migrating it again would
           * only produce a second copy. Reattaching the account is the one cloud action left. */}
          {!cloudProfile.is_signed_in ? (
            <DropdownMenuItem
              onClick={() => {
                startCloudFlow();
                setOpen(false);
              }}
              data-testid="profile-menu-cloud-action"
            >
              <LogIn aria-hidden="true" />
              {t("datasets.signInWithCloud")}
            </DropdownMenuItem>
          ) : null}

          {/* Keeps the session: the picker then offers "Continue as <email>" alongside the local
            * profiles. Sign out below is the action that actually ends the session.
            *
            * Hidden in household view: switching PROFILES is not a question the shared ledger can
            * answer — the switcher beside this menu is how a member leaves it, and routing them to
            * the picker would close the household dataset behind their back. */}
          {account !== null && !inHouseholdView ? (
            <DropdownMenuItem
              onClick={() => {
                void navigate({ to: "/picker", search: { from: "switch" } });
                setOpen(false);
              }}
              data-testid="profile-menu-switch-profile"
            >
              <ArrowLeftRight aria-hidden="true" />
              {t("datasets.switchProfile")}
            </DropdownMenuItem>
          ) : null}

          {account !== null ? (
            <DropdownMenuItem
              // Closed unconditionally rather than in onSuccess: sign-out can fail, and a panel
              // pinned open behind a failed request reads as a frozen app.
              onClick={() => {
                signOut.mutate();
                setOpen(false);
              }}
              data-testid="profile-menu-sign-out"
            >
              <LogOut aria-hidden="true" />
              {t("profile.signOut")}
            </DropdownMenuItem>
          ) : null}
        </DropdownMenuContent>
      </DropdownMenu>
    );
  }

  // Icon-only and disabled, and only in this state: rendering "Loading account…" would resize the
  // trigger on every launch. Inert on purpose — the action below switches the active profile, and
  // offering it before the open profile's kind is known is offering it about nothing.
  if (activeProfile.isPending) {
    return (
      <Button
        variant="ghost"
        size="icon"
        disabled
        aria-label={t("profile.loading")}
        data-testid={TRIGGER_TESTID}
        data-profile-kind="pending"
      >
        <User aria-hidden="true" className="size-5" />
      </Button>
    );
  }

  // A local profile has demographics of its own, kept on this computer, so the Profile entry is
  // visible for it (AD-6) — but it still has no account, so there is no identity, no sign-out and
  // no session read, and a single header click may not start a cloud flow: completing one creates
  // or reopens a cloud dataset and switches the active profile away from this one, taking any
  // in-progress work on it along. The picker is where a deliberate cloud sign-in lives.
  //
  // `from: "switch"` is the arrival context, not a preference: a user who came here to change
  // profiles lands with the local list already open instead of having to ask for it again.
  if (activeProfile.data?.kind === "local") {
    return (
      <DropdownMenu open={open} onOpenChange={setOpen}>
        <DropdownMenuTrigger
          render={
            <Button
              variant="ghost"
              size="icon"
              className="size-10"
              aria-label={t("profile.localAccountMenu")}
              data-testid={TRIGGER_TESTID}
              data-profile-kind="local"
            />
          }
        >
          <AccountAvatar
            avatar={null}
            premium={false}
            sizeClassName="size-9"
            alt=""
            imageTestId="profile-menu-local-avatar"
            placeholderTestId="profile-menu-local-monogram"
            name={activeProfile.data.label}
          />
        </DropdownMenuTrigger>

        <DropdownMenuContent
          align="end"
          className="w-68"
          data-testid="profile-menu-panel"
        >
          <DropdownMenuItem
            render={<Link to="/profile" data-testid="profile-menu-profile" />}
          >
            <User aria-hidden="true" />
            {t("profile.menuItem")}
          </DropdownMenuItem>

          <DropdownMenuItem
            onClick={() => {
              void navigate({ to: "/picker", search: { from: "switch" } });
              setOpen(false);
            }}
            data-testid="profile-menu-switch-profile"
          >
            <ArrowLeftRight aria-hidden="true" />
            {t("datasets.switchProfile")}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    );
  }

  // A profile whose kind could not be read. It gets neither an account panel nor a Profile entry:
  // the one claim this branch can make is that switching is reversible, and offering a profile
  // surface for a profile of unknown kind would be a claim about where its data lives.
  return (
    <Button
      variant="ghost"
      aria-label={t("datasets.switchProfile")}
      onClick={() => void navigate({ to: "/picker", search: { from: "switch" } })}
      data-testid={TRIGGER_TESTID}
      data-profile-kind={activeProfile.data?.kind ?? "unknown"}
    >
      <ArrowLeftRight aria-hidden="true" />
      {t("datasets.switchProfile")}
    </Button>
  );
}

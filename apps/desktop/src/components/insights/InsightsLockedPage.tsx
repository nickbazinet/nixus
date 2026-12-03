import { useEffect } from "react";
import { useRouterState } from "@tanstack/react-router";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { CalendarRangeIcon, ChartLine, ChartNoAxesColumnIcon, PiggyBank, TriangleAlert } from "lucide-react";
import {
  Alert,
  AlertDescription,
  AlertTitle,
  Button,
  Card,
  IconChip,
} from "@nixus/shared";
import type { LucideIcon } from "lucide-react";
import { BillingUpgradeAction } from "@/components/billing/BillingUpgradeAction";
import { InsightsPreview } from "@/components/insights/InsightsPreview";
import { InsightsMovedNotice } from "@/components/insights/InsightsMovedNotice";
import { PageHeader } from "@/components/shared/PageHeader";
import { useSignIn } from "@/hooks/useAuth";
import { useActiveProfile } from "@/hooks/useDatasets";
import { CLASSIC_PLAN_LOOKUP_KEY } from "@/lib/billing";
import { queryKeys } from "@/lib/constants";
import type { InsightsAccess } from "@/lib/insightsAccess";

type LockedState = Exclude<InsightsAccess, "resolving" | "granted">;

const SUB_TABS = ["trends", "year", "projection", "retirement"] as const;
type SubTab = (typeof SUB_TABS)[number];

const BENEFIT_ICONS: Record<SubTab, LucideIcon> = {
  trends: ChartNoAxesColumnIcon,
  year: CalendarRangeIcon,
  projection: ChartLine,
  retirement: PiggyBank,
};

const NAV_LABEL_KEYS: Record<SubTab, string> = {
  trends: "nav.trends",
  year: "nav.yearSummary",
  projection: "nav.projection",
  retirement: "nav.retirement",
};

function subTabOf(pathname: string): SubTab {
  if (pathname.endsWith("/year-summary")) return "year";
  if (pathname.endsWith("/projection")) return "projection";
  if (pathname.endsWith("/retirement")) return "retirement";
  return "trends";
}

/**
 * What an Insights route shows instead of its content when the plan does not include it. The
 * header and the sub-tab pills stay, and the one way forward that fits the state is offered:
 * only `upgrade` may sell, because an unverifiable plan may already be paid for (billing AD-9).
 */
export function InsightsLockedPage({ state }: { state: LockedState }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const current = subTabOf(pathname);

  // A user who pays in the browser and comes back should see Insights open in place (UX-DR5).
  useEffect(() => {
    const refresh = () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.billingEntitlement });
    };
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [queryClient]);

  const subtitle =
    current === "year"
      ? t("surface.subtitle.yearSummary", { year: new Date().getFullYear() })
      : current === "retirement"
        ? t("surface.subtitle.retirementNoAge")
        : t(`surface.subtitle.${current}`);
  const benefits = [current, ...SUB_TABS.filter((tab) => tab !== current)];

  return (
    <div data-testid="insights-locked" data-state={state}>
      <PageHeader title={t(NAV_LABEL_KEYS[current])} subtitle={subtitle} period={false} />

      {state === "unverified" ? (
        <UnverifiedAlert
          onRetry={() => {
            void queryClient.invalidateQueries({ queryKey: queryKeys.billingEntitlement });
          }}
        />
      ) : (
        <section aria-labelledby="insights-locked-title" data-testid="insights-locked-pitch">
          <InsightsMovedNotice />
          <Card tone="glass" className="mb-section-gap gap-0 px-card-pad">
            <div className="grid items-center gap-x-8 gap-y-5 @3xl:grid-cols-[1.25fr_1fr]">
              <div>
                <h2 id="insights-locked-title" className="text-h1 text-ink">
                  {t("insights.locked.title")}{" "}
                  <span className="text-gradient">{t("insights.locked.titleAccent")}</span>
                </h2>
                <p className="mt-2 max-w-[52ch] text-body text-ink-dim">
                  {t("insights.locked.body")}
                </p>
                <LockedActions state={state} />
              </div>

              <ul aria-label={t("insights.locked.benefitsLabel")} className="grid gap-2.5">
                {benefits.map((tab) => (
                  <li
                    key={tab}
                    className="flex items-start gap-3 rounded-2xl bg-card/70 px-3.5 py-3"
                    data-testid={`insights-locked-benefit-${tab}`}
                  >
                    <IconChip icon={BENEFIT_ICONS[tab]} size="sm" tone="card" />
                    <div className="min-w-0">
                      <p className="text-label text-ink">{t(`insights.locked.benefit.${tab}.title`)}</p>
                      <p className="text-caption text-ink-dim">
                        {t(`insights.locked.benefit.${tab}.body`)}
                      </p>
                    </div>
                  </li>
                ))}
              </ul>
            </div>
          </Card>
          <InsightsPreview />
        </section>
      )}
    </div>
  );
}

function UnverifiedAlert({ onRetry }: { onRetry: () => void }) {
  const { t } = useTranslation();

  return (
    <Alert
      variant="caution"
      icon={<TriangleAlert />}
      data-testid="insights-locked-unverified"
    >
      <AlertTitle>{t("insights.locked.unverifiedTitle")}</AlertTitle>
      <AlertDescription>{t("insights.locked.unverifiedBody")}</AlertDescription>
      <Button
        size="sm"
        variant="outline"
        className="mt-2"
        onClick={onRetry}
        data-testid="insights-locked-retry"
      >
        {t("insights.locked.retry")}
      </Button>
    </Alert>
  );
}

function LockedActions({ state }: { state: Exclude<LockedState, "unverified"> }) {
  const { t } = useTranslation();
  const profile = useActiveProfile();
  const signIn = useSignIn();

  const start = (request: Parameters<typeof signIn.mutate>[0]) => {
    signIn.mutate(request, { onError: () => toast.error(t("datasets.cloudFailed")) });
  };

  return (
    <div className="mt-5 flex flex-wrap items-center gap-x-3 gap-y-2">
      {state === "upgrade" ? (
        <BillingUpgradeAction
          labelKey="insights.locked.ctaUpgrade"
          planLookupKey={CLASSIC_PLAN_LOOKUP_KEY}
          testId="insights-locked-upgrade"
          size="lg"
        />
      ) : null}

      {state === "signed_out" ? (
        <Button
          size="lg"
          onClick={() => start({ intent: { kind: "Login" }, entry: "SignIn" })}
          disabled={signIn.isPending}
          data-testid="insights-locked-sign-in"
        >
          {t("insights.locked.ctaSignIn")}
        </Button>
      ) : null}

      {state === "local_profile" ? (
        <>
          <Button
            size="lg"
            disabled={signIn.isPending || profile.data === undefined}
            onClick={() => {
              if (profile.data === undefined) return;
              start({
                intent: { kind: "Migrate", source_dataset_id: profile.data.dataset_id },
                entry: "SignUp",
              });
            }}
            data-testid="insights-locked-create-account"
          >
            {t("insights.locked.ctaCreateAccount")}
          </Button>
          <Button
            variant="ghost"
            size="lg"
            className="text-brand-ink"
            disabled={signIn.isPending}
            onClick={() => start({ intent: { kind: "Login" }, entry: "SignIn" })}
            data-testid="insights-locked-have-account"
          >
            {t("insights.locked.ctaHaveAccount")}
          </Button>
          <p className="basis-full text-caption text-ink-dim">
            {t("insights.locked.createAccountCaption")}
          </p>
        </>
      ) : null}
    </div>
  );
}

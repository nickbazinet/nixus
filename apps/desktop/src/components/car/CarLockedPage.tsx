import { useEffect } from "react";
import { useRouterState } from "@tanstack/react-router";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { BellRing, CarFront, History, TriangleAlert, Wrench } from "lucide-react";
import { Alert, AlertDescription, AlertTitle, Button, Card, IconChip } from "@nixus/shared";
import type { LucideIcon } from "lucide-react";
import { BillingUpgradeAction } from "@/components/billing/BillingUpgradeAction";
import type { CapabilityGateState } from "@/components/billing/CapabilityGate";
import { PageHeader } from "@/components/shared/PageHeader";
import { useSignIn } from "@/hooks/useAuth";
import { useActiveProfile } from "@/hooks/useDatasets";
import { CLASSIC_PLAN_LOOKUP_KEY } from "@/lib/billing";
import { queryKeys } from "@/lib/constants";

const BENEFITS = ["garage", "schedule", "history", "reminders"] as const;
type Benefit = (typeof BENEFITS)[number];

const BENEFIT_ICONS: Record<Benefit, LucideIcon> = {
  garage: CarFront,
  schedule: Wrench,
  history: History,
  reminders: BellRing,
};

/**
 * What a Car route shows instead of its content when the plan does not include it. The one way
 * forward that fits the state is offered: only `upgrade` may sell, because an unverifiable plan
 * may already be paid for (billing AD-9).
 */
export function CarLockedPage({ state }: { state: CapabilityGateState }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const onGarage = pathname.endsWith("/garage");

  // A user who pays in the browser and comes back should see the Car module open in place.
  useEffect(() => {
    const refresh = () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.billingEntitlement });
    };
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [queryClient]);

  return (
    <div data-testid="car-locked" data-state={state}>
      <PageHeader
        title={t(onGarage ? "nav.maintenanceGarage" : "nav.carDashboard")}
        subtitle={t("maintenance.v2.subtitle")}
        period={false}
      />

      {state === "unverified" ? (
        <Alert variant="caution" icon={<TriangleAlert />} data-testid="car-locked-unverified">
          <AlertTitle>{t("car.locked.unverifiedTitle")}</AlertTitle>
          <AlertDescription>{t("car.locked.unverifiedBody")}</AlertDescription>
          <Button
            size="sm"
            variant="outline"
            className="mt-2"
            onClick={() => {
              void queryClient.invalidateQueries({ queryKey: queryKeys.billingEntitlement });
            }}
            data-testid="car-locked-retry"
          >
            {t("car.locked.retry")}
          </Button>
        </Alert>
      ) : (
        <section aria-labelledby="car-locked-title" data-testid="car-locked-pitch">
          <Card tone="glass" className="mb-section-gap gap-0 px-card-pad">
            <div className="grid items-center gap-x-8 gap-y-5 @3xl:grid-cols-[1.25fr_1fr]">
              <div>
                <h2 id="car-locked-title" className="text-h1 text-ink">
                  {t("car.locked.title")}{" "}
                  <span className="text-gradient">{t("car.locked.titleAccent")}</span>
                </h2>
                <p className="mt-2 max-w-[52ch] text-body text-ink-dim">{t("car.locked.body")}</p>
                <LockedActions state={state} />
              </div>

              <ul aria-label={t("car.locked.benefitsLabel")} className="grid gap-2.5">
                {BENEFITS.map((benefit) => (
                  <li
                    key={benefit}
                    className="flex items-start gap-3 rounded-2xl bg-card/70 px-3.5 py-3"
                    data-testid={`car-locked-benefit-${benefit}`}
                  >
                    <IconChip icon={BENEFIT_ICONS[benefit]} size="sm" tone="card" />
                    <div className="min-w-0">
                      <p className="text-label text-ink">{t(`car.locked.benefit.${benefit}.title`)}</p>
                      <p className="text-caption text-ink-dim">
                        {t(`car.locked.benefit.${benefit}.body`)}
                      </p>
                    </div>
                  </li>
                ))}
              </ul>
            </div>
          </Card>
        </section>
      )}
    </div>
  );
}

function LockedActions({ state }: { state: Exclude<CapabilityGateState, "unverified"> }) {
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
          labelKey="car.locked.ctaUpgrade"
          planLookupKey={CLASSIC_PLAN_LOOKUP_KEY}
          testId="car-locked-upgrade"
          size="lg"
        />
      ) : null}

      {state === "signed_out" ? (
        <Button
          size="lg"
          onClick={() => start({ intent: { kind: "Login" }, entry: "SignIn" })}
          disabled={signIn.isPending}
          data-testid="car-locked-sign-in"
        >
          {t("car.locked.ctaSignIn")}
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
            data-testid="car-locked-create-account"
          >
            {t("car.locked.ctaCreateAccount")}
          </Button>
          <Button
            variant="ghost"
            size="lg"
            className="text-brand-ink"
            disabled={signIn.isPending}
            onClick={() => start({ intent: { kind: "Login" }, entry: "SignIn" })}
            data-testid="car-locked-have-account"
          >
            {t("car.locked.ctaHaveAccount")}
          </Button>
          <p className="basis-full text-caption text-ink-dim">
            {t("car.locked.createAccountCaption")}
          </p>
        </>
      ) : null}
    </div>
  );
}

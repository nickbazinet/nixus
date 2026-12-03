import type { ReactNode } from "react";
import { Link } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { ChartLine, FileText, KeyRound, MessageCircle, X, type LucideIcon } from "lucide-react";
import { Button, Card, Eyebrow, IconChip } from "@nixus/shared";
import { BillingUpgradeAction } from "@/components/billing/BillingUpgradeAction";

const BENEFITS: readonly { icon: LucideIcon; key: string }[] = [
  { icon: MessageCircle, key: "ask" },
  { icon: FileText, key: "statements" },
  { icon: ChartLine, key: "views" },
];

/**
 * What the Ask panel becomes when the plan does not include Nixus Cloud AI (`not_premium`) and
 * there is no key of the user's own: a pitch, not a disabled prompt. Nothing here can be typed
 * into, so there is no dead control to explain.
 *
 * Both ways in stay on the page — the plan, and a key of their own in Settings — because a user
 * who can do it for free must never be nudged into paying (AD-12). The dismissal is the user's:
 * it lasts until their plan changes (see `useHomeAiUpgradeDismissal`).
 *
 * `children` is the upkeep row, which keeps working without AI.
 */
export function HomeUpgradePitch({
  onDismiss,
  children,
}: {
  onDismiss: () => void;
  children?: ReactNode;
}) {
  const { t } = useTranslation();

  return (
    <Card
      tone="glass"
      className="mb-section-gap gap-0 px-card-pad"
      data-testid="home-upgrade-pitch"
    >
      <div className="flex items-start justify-between gap-3">
        <Eyebrow>{t("home.panel.title")}</Eyebrow>
        <Button
          size="xs"
          variant="ghost"
          className="-mt-1 text-ink-dim"
          onClick={onDismiss}
          data-testid="home-upgrade-dismiss"
        >
          <X aria-hidden="true" />
          {t("home.pitch.dismiss")}
        </Button>
      </div>

      <div className="mt-3 grid items-center gap-x-8 gap-y-5 @3xl:grid-cols-[1.25fr_1fr]">
        <div>
          <h2 className="text-h1 text-ink">
            {t("home.pitch.titleLead")}{" "}
            <span className="text-gradient">{t("home.pitch.titleAccent")}</span>
          </h2>
          <p className="mt-2 max-w-[52ch] text-body text-ink-dim">{t("home.pitch.body")}</p>

          <div className="mt-5 flex flex-wrap items-center gap-x-3 gap-y-2">
            <BillingUpgradeAction
              labelKey="home.locked.upgradeAction"
              testId="home-locked-upgrade"
              size="lg"
            />
            <Button
              variant="ghost"
              size="lg"
              className="text-brand-ink"
              render={<Link to="/settings" />}
              data-testid="home-upgrade-own-key"
            >
              <KeyRound aria-hidden="true" />
              {t("home.pitch.ownKey")}
            </Button>
          </div>

          {children && <div className="mt-4">{children}</div>}
        </div>

        <ul aria-label={t("home.pitch.benefitsLabel")} className="grid gap-2.5">
          {BENEFITS.map(({ icon, key }) => (
            <li key={key} className="flex items-start gap-3 rounded-2xl bg-card/70 px-3.5 py-3">
              <IconChip icon={icon} size="sm" tone="card" />
              <div className="min-w-0">
                <p className="text-label text-ink">{t(`home.pitch.benefit.${key}.title`)}</p>
                <p className="text-caption text-ink-dim">{t(`home.pitch.benefit.${key}.body`)}</p>
              </div>
            </li>
          ))}
        </ul>
      </div>
    </Card>
  );
}

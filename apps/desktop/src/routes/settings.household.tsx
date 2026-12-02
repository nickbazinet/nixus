import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { PageHeader } from "@/components/shared/PageHeader";
import { SettingsSubNav } from "@/components/settings/SettingsSubNav";
import { HouseholdSettings } from "@/components/household/HouseholdSettings";

/**
 * Settings › Household (Story 36.10).
 *
 * A real route rather than a fifth search-param section of `/settings/ai-provider`, because this
 * is the one Settings surface other things address: the switcher's discovery path for a
 * non-member, and anywhere the household has to be explained.
 */
export const Route = createFileRoute("/settings/household")({
  component: HouseholdSettingsPage,
});

function HouseholdSettingsPage() {
  const { t } = useTranslation();

  return (
    <div>
      <SettingsSubNav active="household" />

      <PageHeader
        title={t("settings.title")}
        subtitle={t("surface.subtitle.settings")}
        eyebrow={t("sidebar.settings")}
      />

      <div className="max-w-4xl">
        <HouseholdSettings />
      </div>
    </div>
  );
}

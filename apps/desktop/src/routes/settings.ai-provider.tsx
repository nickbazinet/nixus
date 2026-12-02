import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { PageHeader } from "../components/shared/PageHeader";
import { SettingsSubNav } from "../components/settings/SettingsSubNav";
import { GeneralSettings } from "../components/settings/GeneralSettings";
import { ReadingStatementsSettings } from "../components/settings/ReadingStatementsSettings";
import { YourDataSettings } from "../components/settings/YourDataSettings";
import { AboutSettings } from "../components/settings/AboutSettings";

const SECTIONS = ["general", "reading", "data", "about"] as const;
type SettingsSectionId = (typeof SECTIONS)[number];

function isSectionId(value: unknown): value is SettingsSectionId {
  return SECTIONS.some((section) => section === value);
}

// The four sub-surfaces are search-param destinations on this one route rather than four route
// files, so that they stay one page with one strip. Household sits beside them as a real route
// (`/settings/household`), because it is the one Settings surface other things address.
export const Route = createFileRoute("/settings/ai-provider")({
  component: SettingsPage,
  validateSearch: (
    search: Record<string, unknown>
  ): { section?: SettingsSectionId } =>
    isSectionId(search.section) ? { section: search.section } : {},
});

function SettingsPage() {
  const { t } = useTranslation();
  const { section } = Route.useSearch();
  const active: SettingsSectionId = section ?? "general";

  return (
    <div>
      {/* Sections sit above the title, exactly where Finance's sub-surfaces sit, so every module
       * reads tabs -> kicker -> title in the same order. The strip itself is shared with
       * `/settings/household`, which is a real route beside these four sections. */}
      <SettingsSubNav active={active} />

      <PageHeader
        title={t("settings.title")}
        subtitle={t("surface.subtitle.settings")}
        eyebrow={t("sidebar.settings")}
      />

      <div className="max-w-4xl">
        {active === "general" && <GeneralSettings />}
        {active === "reading" && <ReadingStatementsSettings />}
        {active === "data" && <YourDataSettings />}
        {active === "about" && <AboutSettings />}
      </div>
    </div>
  );
}

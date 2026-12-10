import { Link } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { SegmentedNav, SegmentedNavItem } from "@nixus/shared";

/**
 * The Settings strip, shared by the four search-param sections of `/settings/ai-provider` and by
 * the one real route beside them, `/settings/household`.
 *
 * Household is a ROUTE and not a fifth section because the story names `/settings/household` and
 * because it is the only Settings surface anything else links to — the invite flow, a toast and
 * the switcher's discovery path all need an address. The strip is extracted here so the two route
 * files cannot disagree about what Settings contains or which item is current.
 */
export type SettingsSubNavId = SettingsSectionId | "household";

/** The four sections of `/settings/ai-provider`, which take their id as a search param. */
type SettingsSectionId = "general" | "reading" | "data" | "about";

const SECTION_ITEMS: { id: SettingsSectionId; labelKey: string }[] = [
  { id: "general", labelKey: "settings.navGeneral" },
  { id: "reading", labelKey: "settings.navReadingStatements" },
  { id: "data", labelKey: "settings.navYourData" },
  { id: "about", labelKey: "settings.navAbout" },
];

type SettingsNavItem = { id: SettingsSubNavId; labelKey: string };

/** Household reads right after General: it is a route of its own, but one of the first things a
 * member looks for. */
const NAV_ITEMS: SettingsNavItem[] = [
  SECTION_ITEMS[0],
  { id: "household", labelKey: "household.settingsNav" },
  ...SECTION_ITEMS.slice(1),
];

export function SettingsSubNav({ active }: { readonly active: SettingsSubNavId }) {
  const { t } = useTranslation();

  return (
    <SegmentedNav
      aria-label={t("settings.subNavLabel")}
      className="mb-section-gap"
      data-testid="settings-sub-nav"
    >
      {NAV_ITEMS.map((item) => (
        <SegmentedNavItem
          key={item.id}
          active={item.id === active}
          render={
            item.id === "household" ? (
              <Link to="/settings/household" data-testid="settings-nav-household" />
            ) : (
              <Link
                to="/settings/ai-provider"
                search={{ section: item.id }}
                data-testid={`settings-nav-${item.id}`}
              />
            )
          }
        >
          {t(item.labelKey)}
        </SegmentedNavItem>
      ))}
    </SegmentedNav>
  );
}

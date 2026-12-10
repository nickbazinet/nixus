import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getVersion } from "@tauri-apps/api/app";
import { CircleAlert, Info, Send } from "lucide-react";
import { Badge } from "@nixus/shared";
import { SettingRow, SettingsSection } from "./SettingRow";

const LIMIT_KEYS = [
  "settings.aboutLimitLocal",
  "settings.aboutLimitNoBank",
  "settings.aboutLimitSingleUser",
  "settings.aboutLimitNotAdvice",
  "settings.aboutLimitEarly",
];

export function AboutSettings() {
  const { t } = useTranslation();
  const [version, setVersion] = useState("");

  useEffect(() => {
    getVersion()
      .then(setVersion)
      .catch(() => {});
  }, []);

  return (
    <div className="flex flex-col gap-grid-gap" data-testid="settings-about">
      <SettingsSection
        heading={t("settings.aboutTitle")}
        icon={Info}
        description={t("settings.aboutDescription")}
      >
        {version !== "" && (
          <SettingRow
            title={t("settings.aboutVersionLabel")}
            description={version}
            control={<Badge variant="brand">{t("settings.aboutStage")}</Badge>}
            data-testid="setting-version"
          />
        )}
      </SettingsSection>

      {/* Required UI, not optional reassurance: the product's whole positioning is local-first, so
        * a user who hands over an API key is owed an exact statement of what leaves the machine.
        * One row per AI surface, because what they send differs — an import carries the statement
        * and the names it is filed under, a chat turn carries a summary of the user's finances, and
        * the Home composer carries no figures at all. A single row cannot be true for all three. */}
      <SettingsSection
        heading={t("settings.sectionWhatGetsSent")}
        icon={Send}
        data-testid="settings-what-gets-sent"
        collapsible
      >
        <SettingRow
          title={t("settings.whatGetsSentTitle")}
          description={t("settings.whatGetsSentBody")}
          data-testid="setting-what-gets-sent"
        />
        <SettingRow
          title={t("settings.whatGetsSentChatTitle")}
          description={t("settings.whatGetsSentChatBody")}
          data-testid="setting-what-gets-sent-chat"
        />
        <SettingRow
          title={t("settings.whatGetsSentInsightsTitle")}
          description={t("settings.whatGetsSentInsightsBody")}
          data-testid="setting-what-gets-sent-insights"
        />
        <SettingRow
          title={t("settings.whatGetsSentHostedTitle")}
          description={t("settings.whatGetsSentHostedBody")}
          data-testid="setting-what-gets-sent-hosted"
        />
        <SettingRow
          title={t("settings.rememberMerchantsTitle")}
          description={t("settings.rememberMerchantsBody")}
          data-testid="setting-remember-merchants"
        />
      </SettingsSection>

      <SettingsSection
        heading={t("settings.aboutLimitsTitle")}
        icon={CircleAlert}
        data-testid="settings-limits"
        collapsible
      >
        {LIMIT_KEYS.map((key) => (
          <SettingRow key={key} title={t(key)} />
        ))}
      </SettingsSection>
    </div>
  );
}

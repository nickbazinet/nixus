import { useState } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { Database, LayoutTemplate, RotateCcw } from "lucide-react";
import { Alert, AlertTitle, AlertDescription, Button } from "@nixus/shared";
import {
  useApplySystemTemplate,
  useExportBudgetTemplate,
  useImportBudgetTemplate,
  useSystemTemplates,
} from "@/hooks/useBudgetTemplates";
import { DangerZone } from "./DangerZone";
import { RecentlyDeletedSettings } from "./RecentlyDeletedSettings";
import { SyncSettings } from "./SyncSettings";
import { SettingRow, SettingsSection } from "./SettingRow";
import { useInHouseholdView } from "@/hooks/useHousehold";

function getErrorMessage(err: unknown): string {
  const e = err as { message?: string };
  return e?.message ?? (typeof err === "string" ? err : "");
}

// Rust ships every system template's name and description as English-only consts, so the id slug
// is the only stable i18n anchor. An unmapped id falls back to the backend strings.
const STARTER_TEMPLATE_COPY: Record<string, { nameKey: string; bodyKey: string }> = {
  "canadian-starter": {
    nameKey: "settings.templateStarterCanadianName",
    bodyKey: "settings.templateStarterCanadianBody",
  },
};

export function YourDataSettings() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { inHousehold } = useInHouseholdView();
  const [saving, setSaving] = useState(false);
  const [restoring, setRestoring] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const exportTemplate = useExportBudgetTemplate();
  const importTemplate = useImportBudgetTemplate();
  const starterTemplates = useSystemTemplates();
  const applyStarterTemplate = useApplySystemTemplate();
  const busy =
    saving ||
    restoring ||
    exportTemplate.isPending ||
    importTemplate.isPending ||
    applyStarterTemplate.isPending;
  const starters = starterTemplates.data ?? [];
  const applyingId = applyStarterTemplate.isPending
    ? applyStarterTemplate.variables?.templateId
    : undefined;

  const handleSaveCopy = async () => {
    setSaving(true);
    setError(null);
    try {
      const result = await invoke<{ path: string } | null>("export_backup");
      if (result) toast.success(t("sidebar.backupSaved", { path: result.path }));
    } catch (err: unknown) {
      setError(getErrorMessage(err) || t("sidebar.backupFailed"));
    } finally {
      setSaving(false);
    }
  };

  const handleRestore = async () => {
    setRestoring(true);
    setError(null);
    try {
      const restored = await invoke<boolean>("import_backup");
      if (restored) {
        queryClient.clear();
        toast.success(t("sidebar.restoreSuccess"));
      }
    } catch (err: unknown) {
      setError(getErrorMessage(err) || t("sidebar.restoreFailed"));
    } finally {
      setRestoring(false);
    }
  };

  const handleExportTemplate = async () => {
    setError(null);
    try {
      const result = await exportTemplate.mutateAsync();
      if (result) toast.success(t("settings.templateSaved", { path: result.path }));
    } catch (err: unknown) {
      setError(getErrorMessage(err) || t("settings.templateSaveFailed"));
    }
  };

  const handleImportTemplate = async () => {
    setError(null);
    try {
      const result = await importTemplate.mutateAsync();
      if (!result) return; // User cancelled the native dialog
      const skipped = result.skipped_groups.join(", ");
      if (result.groups_created === 0) {
        toast.info(t("settings.templateImportAllSkipped", { skipped }));
      } else if (result.skipped_groups.length > 0) {
        toast.success(
          t("settings.templateImportedSkipped", {
            groups: result.groups_created,
            categories: result.categories_created,
            skipped,
          })
        );
      } else {
        toast.success(
          t("settings.templateImported", {
            groups: result.groups_created,
            categories: result.categories_created,
          })
        );
      }
    } catch (err: unknown) {
      setError(getErrorMessage(err) || t("settings.templateImportFailed"));
    }
  };

  const handleApplyStarterTemplate = async (templateId: string) => {
    setError(null);
    try {
      const result = await applyStarterTemplate.mutateAsync({ templateId });
      const skipped = result.skipped_groups.join(", ");
      // Checked first: every group collided, so "added 0 groups" would read as a success.
      if (result.groups_created === 0) {
        toast.info(t("settings.templateApplyAllSkipped", { skipped }));
      } else if (result.skipped_groups.length > 0) {
        toast.success(
          t("settings.templateAppliedSkipped", {
            groups: result.groups_created,
            categories: result.categories_created,
            skipped,
          })
        );
      } else {
        toast.success(
          t("settings.templateApplied", {
            groups: result.groups_created,
            categories: result.categories_created,
          })
        );
      }
    } catch (err: unknown) {
      setError(getErrorMessage(err) || t("settings.templateApplyFailed"));
    }
  };

  return (
    <div className="flex flex-col gap-grid-gap" data-testid="settings-your-data">
      {error !== null && (
        <Alert variant="over" data-testid="your-data-error">
          {error}
        </Alert>
      )}

      <SettingsSection
        heading={t("settings.sectionBackup")}
        icon={Database}
        description={t("settings.yourDataDescription")}
      >
        <SettingRow
          title={t("settings.backupSaveTitle")}
          description={t("settings.backupSaveBody")}
          control={
            <Button
              onClick={handleSaveCopy}
              disabled={busy}
              aria-disabled={busy || undefined}
              data-testid="your-data-save-copy"
            >
              {saving ? t("settings.backupSaving") : t("settings.backupSaveAction")}
            </Button>
          }
          data-testid="setting-backup"
        />
        <SettingRow
          title={t("settings.dataLocationTitle")}
          description={t("settings.dataLocationUnknown")}
          data-testid="setting-data-location"
        />
      </SettingsSection>

      <SettingsSection heading={t("settings.sectionTemplates")} icon={LayoutTemplate}>
        {starterTemplates.isPending ? (
          <SettingRow
            title={t("settings.templateStarterLoading")}
            data-testid="setting-template-starter-loading"
          />
        ) : starters.length === 0 ? (
          <SettingRow
            title={t("settings.templateStarterUnavailable")}
            data-testid="setting-template-starter-empty"
          />
        ) : (
          starters.map((template) => {
            const copy = STARTER_TEMPLATE_COPY[template.id];
            return (
              <SettingRow
                key={template.id}
                title={copy === undefined ? template.name : t(copy.nameKey)}
                description={
                  copy === undefined
                    ? (template.description ?? undefined)
                    : t(copy.bodyKey)
                }
                control={
                  <Button
                    variant="outline"
                    onClick={() => handleApplyStarterTemplate(template.id)}
                    disabled={busy}
                    aria-disabled={busy || undefined}
                    data-testid={`your-data-template-apply-${template.id}`}
                  >
                    {applyingId === template.id
                      ? t("settings.templateStarterApplying")
                      : t("settings.templateStarterApplyAction")}
                  </Button>
                }
                data-testid={`setting-template-starter-${template.id}`}
              />
            );
          })
        )}
        <SettingRow
          title={t("settings.templateExportTitle")}
          description={t("settings.templateExportBody")}
          control={
            <Button
              variant="outline"
              onClick={handleExportTemplate}
              disabled={busy}
              aria-disabled={busy || undefined}
              data-testid="your-data-template-export"
            >
              {exportTemplate.isPending
                ? t("settings.templateExporting")
                : t("settings.templateExportAction")}
            </Button>
          }
          data-testid="setting-template-export"
        />
        <SettingRow
          title={t("settings.templateImportTitle")}
          description={t("settings.templateImportBody")}
          control={
            <Button
              variant="outline"
              onClick={handleImportTemplate}
              disabled={busy}
              aria-disabled={busy || undefined}
              data-testid="your-data-template-import"
            >
              {importTemplate.isPending
                ? t("settings.templateImporting")
                : t("settings.templateImportAction")}
            </Button>
          }
          data-testid="setting-template-import"
        />
      </SettingsSection>

      <SyncSettings />

      {/* The warning sits above the control rather than inside a confirm dialog after the fact:
        * "restore replaces everything" is the thing to know before choosing a file, not after. */}
      <SettingsSection
        heading={t("settings.sectionRestore")}
        icon={RotateCcw}
        data-testid="settings-restore"
        collapsible
      >
        <div className="px-card-pad pt-4">
          <Alert variant="caution">
            <AlertTitle>{t("settings.restoreWarningTitle")}</AlertTitle>
            <AlertDescription>{t("settings.restoreWarningBody")}</AlertDescription>
          </Alert>
        </div>
        <SettingRow
          title={t("settings.restoreTitle")}
          description={t("settings.restoreBody")}
          control={
            <Button
              variant="outline"
              onClick={handleRestore}
              disabled={busy}
              aria-disabled={busy || undefined}
              data-testid="your-data-restore"
            >
              {restoring ? t("settings.restoring") : t("settings.restoreAction")}
            </Button>
          }
          data-testid="setting-restore"
        />
      </SettingsSection>

      <RecentlyDeletedSettings />

      {/* FR-9/FR-12: the wipe deletes the OPEN dataset, which in household view is the other
        * member's ledger as much as this one's — `danger_zone::delete_all_data` refuses it outright
        * (Story 36.8), so the section is hidden rather than shown to be refused. */}
      {!inHousehold && <DangerZone />}
    </div>
  );
}

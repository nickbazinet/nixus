import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "@tanstack/react-router";
import { Cloud } from "lucide-react";
import { Alert, AlertDescription, AlertTitle, Button, focusRing } from "@nixus/shared";
import { isSyncError, parseAppError, syncMessageKey } from "@/lib/appError";
import { isHouseholdError } from "@/lib/appError";
import { householdMessageKey } from "@/lib/household";
import { syncStateLabelKey } from "@/lib/syncState";
import { cn } from "@/lib/utils";
import { useDuplicates, useRemoveDuplicates } from "@/hooks/useDuplicates";
import { isHouseholdMember, useHouseholdStatus } from "@/hooks/useHousehold";
import {
  useDisableSync,
  useExportSyncDiagnostics,
  useSyncDiagnostics,
  useSyncStatusValue,
} from "@/hooks/useSync";
import { SettingRow, SettingsSection } from "./SettingRow";

export function SyncSettings() {
  const { t } = useTranslation();
  const status = useSyncStatusValue();
  const [diagnosticsRequested, setDiagnosticsRequested] = useState(false);
  const diagnostics = useSyncDiagnostics({ enabled: diagnosticsRequested });
  const exportDiagnostics = useExportSyncDiagnostics();
  const disableSync = useDisableSync();
  const [exportedPath, setExportedPath] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [duplicatesRequested, setDuplicatesRequested] = useState(false);
  const [duplicatesRemoved, setDuplicatesRemoved] = useState<number | null>(null);
  const duplicates = useDuplicates({ enabled: duplicatesRequested });
  const removeDuplicates = useRemoveDuplicates();
  // FR-4 / D-A: the household lives in the cloud, so a member may not turn sync off. Read from
  // the cached status, which is a disk read — the same answer the command itself will give, and
  // available offline, so the control is never enabled only to be refused.
  const inHousehold = isHouseholdMember(useHouseholdStatus().data ?? null);

  const payload = status.data;

  const describeFailure = (err: unknown): string => {
    const parsed = parseAppError(err);
    if (isHouseholdError(parsed)) return t(householdMessageKey(parsed.code));
    if (isSyncError(parsed)) return t(syncMessageKey(parsed.code));
    return t("sync.errorTransport");
  };

  // A cancelled save dialog answers `null` and must leave no trace: no error, and no stale
  // "saved to…" line from a previous export either.
  const handleExportDiagnostics = () => {
    setError(null);
    setExportedPath(null);
    exportDiagnostics.mutate(undefined, {
      onSuccess: (result) => setExportedPath(result?.path ?? null),
      onError: (err) => setError(describeFailure(err)),
    });
  };

  const handleLookForDuplicates = () => {
    setError(null);
    setDuplicatesRemoved(null);
    // A second look is a second scan: the query stays enabled, so asking again has to refetch.
    if (duplicatesRequested) {
      void duplicates.refetch();
    } else {
      setDuplicatesRequested(true);
    }
  };

  const handleRemoveDuplicates = () => {
    setError(null);
    removeDuplicates.mutate(undefined, {
      onSuccess: (removed) => {
        // What was asked about is gone, so the question is closed: asking again is a fresh scan,
        // and the number on screen is what was removed rather than a stale count of what remained.
        setDuplicatesRequested(false);
        setDuplicatesRemoved(removed.total);
      },
      onError: () => setError(t("sync.duplicatesFailed")),
    });
  };

  const found = duplicates.data;
  const duplicatesDescription = ((): string => {
    if (duplicatesRemoved !== null) {
      return t("sync.duplicatesRemoved", { count: duplicatesRemoved });
    }
    if (duplicatesRequested && duplicates.isFetching) return t("sync.duplicatesChecking");
    if (duplicatesRequested && duplicates.isError) return t("sync.duplicatesFailed");
    if (duplicatesRequested && found !== undefined) {
      if (!found.sync_available) return t("sync.duplicatesUnavailable");
      if (found.total === 0) return t("sync.duplicatesNone");
      return t("sync.duplicatesFound", { count: found.total });
    }
    return t("sync.duplicatesBody");
  })();

  const statusError =
    payload?.error_code === undefined || payload.error_code === null
      ? null
      : describeFailure({
          type: "sync",
          code: payload.error_code,
          message: "",
          recoverable: payload.recoverable,
        });

  return (
    <SettingsSection
      heading={t("sync.sectionHeading")}
      icon={Cloud}
      data-testid="settings-sync"
      collapsible
    >
      {/* Rendered only while sync is actually on: "turn it off" with nothing to turn off is a dead
        * control, and a household member always has it on by construction (FR-3 requires it to
        * form a household and FR-4 is why it cannot then be turned off). */}
      {payload?.enabled === true ? (
        <SettingRow
          title={t("sync.disableTitle")}
          description={
            inHousehold ? (
              <span className="flex flex-wrap items-center gap-1">
                <span data-testid="sync-disable-household-reason">
                  {t("sync.disableHouseholdReason")}
                </span>
                {/* A sentence-inline link, not a Button: it continues the reason rather than
                  * offering a second action beside the disabled control. */}
                <Link
                  to="/settings/household"
                  className={cn("text-brand-ink underline-offset-4 hover:underline", focusRing)}
                  data-testid="sync-disable-household-link"
                >
                  {t("sync.disableHouseholdLink")}
                </Link>
              </span>
            ) : (
              t("sync.disableBody")
            )
          }
          control={
            <Button
              variant="outline"
              size="sm"
              // Both spellings, this surface's convention: the native attribute takes the control
              // out of the tab order, `aria-disabled` is what assistive tech reports, so the dim
              // is never the only signal — and the reason is beside it either way.
              disabled={inHousehold || disableSync.isPending}
              aria-disabled={inHousehold || disableSync.isPending || undefined}
              onClick={() => {
                setError(null);
                disableSync.mutate(undefined, {
                  onError: (err) => setError(describeFailure(err)),
                });
              }}
              data-testid="sync-disable-button"
            >
              {t("sync.disableAction")}
            </Button>
          }
          data-testid="setting-sync-disable"
        />
      ) : null}

      <SettingRow
        title={t("sync.diagnosticsTitle")}
        description={
          diagnostics.data === undefined ? (
            t("sync.diagnosticsBody")
          ) : (
            <span data-testid="sync-diagnostics-output">
              {t("sync.diagnosticsSummary", {
                state: t(syncStateLabelKey(diagnostics.data.state)),
                uploads: diagnostics.data.uploads,
                conflicts: diagnostics.data.conflicts,
                restores: diagnostics.data.restores,
                failures: diagnostics.data.failures,
                blocked: diagnostics.data.blocked,
              })}
            </span>
          )
        }
        control={
          <Button
            variant="link"
            onClick={() => setDiagnosticsRequested(true)}
            disabled={diagnostics.isFetching}
            aria-disabled={diagnostics.isFetching || undefined}
            data-testid="sync-diagnostics-button"
          >
            {diagnostics.isFetching
              ? t("sync.diagnosticsLoading")
              : t("sync.diagnosticsAction")}
          </Button>
        }
        data-testid="setting-sync-diagnostics"
      />

      <SettingRow
        title={t("sync.diagnosticsExportTitle")}
        description={
          exportedPath === null ? (
            t("sync.diagnosticsExportBody")
          ) : (
            <span data-testid="sync-diagnostics-export-path">
              {t("sync.diagnosticsExportSaved", { path: exportedPath })}
            </span>
          )
        }
        control={
          <Button
            variant="outline"
            size="sm"
            onClick={handleExportDiagnostics}
            disabled={exportDiagnostics.isPending}
            aria-disabled={exportDiagnostics.isPending || undefined}
            data-testid="sync-diagnostics-export-button"
          >
            {exportDiagnostics.isPending
              ? t("sync.diagnosticsExporting")
              : t("sync.diagnosticsExportAction")}
          </Button>
        }
        data-testid="setting-sync-diagnostics-export"
      />

      <SettingRow
        title={t("sync.duplicatesTitle")}
        description={<span data-testid="sync-duplicates-output">{duplicatesDescription}</span>}
        control={
          duplicatesRequested && found !== undefined && found.total > 0 ? (
            <Button
              variant="destructive"
              size="sm"
              onClick={handleRemoveDuplicates}
              disabled={removeDuplicates.isPending}
              aria-disabled={removeDuplicates.isPending || undefined}
              data-testid="sync-duplicates-remove-button"
            >
              {removeDuplicates.isPending
                ? t("sync.duplicatesRemoving")
                : t("sync.duplicatesRemove", { count: found.total })}
            </Button>
          ) : (
            <Button
              variant="outline"
              size="sm"
              onClick={handleLookForDuplicates}
              disabled={duplicates.isFetching}
              aria-disabled={duplicates.isFetching || undefined}
              data-testid="sync-duplicates-check-button"
            >
              {duplicates.isFetching
                ? t("sync.duplicatesChecking")
                : t("sync.duplicatesCheck")}
            </Button>
          )
        }
        data-testid="setting-sync-duplicates"
      />

      {statusError !== null && (
        <div className="px-card-pad py-4">
          <Alert variant="over" data-testid="sync-status-error">
            <AlertTitle>{t("sync.problemTitle")}</AlertTitle>
            <AlertDescription>{statusError}</AlertDescription>
          </Alert>
        </div>
      )}

      {error !== null && (
        <div className="px-card-pad py-4">
          <Alert variant="over" data-testid="sync-action-error">
            {error}
          </Alert>
        </div>
      )}
    </SettingsSection>
  );
}

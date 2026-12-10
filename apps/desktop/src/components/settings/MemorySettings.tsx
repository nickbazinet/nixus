import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Brain } from "lucide-react";
import {
  Alert,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Switch,
} from "@nixus/shared";
import {
  useAiMemoryStatus,
  useForgetAiMemories,
  useSetAiMemoryEnabled,
} from "@/hooks/useAiMemory";
import { SettingRow, SettingsSection } from "./SettingRow";

/**
 * What the chat assistants remember between conversations: one switch, how many notes they hold,
 * and one way to clear them. There is deliberately no list: the user manages memory by talking to
 * the assistant, and this card only turns it off or empties it.
 *
 * Renders nothing until the status has loaded, so a failed read never leaves a switch that looks
 * like it works.
 */
export function MemorySettings() {
  const { t } = useTranslation();
  const status = useAiMemoryStatus();
  const setEnabled = useSetAiMemoryEnabled();
  const forget = useForgetAiMemories();
  const [confirming, setConfirming] = useState(false);

  if (!status.data) return null;
  const { enabled, count } = status.data;
  const failed = setEnabled.isError || forget.isError;

  const forgetEverything = () => {
    forget.mutate(undefined, { onSuccess: () => setConfirming(false) });
  };

  return (
    <>
      <SettingsSection
        heading={t("settings.memoryTitle")}
        icon={Brain}
        description={t("settings.memoryDescription")}
        data-testid="settings-memory"
      >
        <SettingRow
          title={t("settings.memorySwitchTitle")}
          description={t("settings.memorySwitchDescription")}
          control={
            <Switch
              checked={enabled}
              onCheckedChange={(next) => setEnabled.mutate(next)}
              disabled={setEnabled.isPending}
              aria-label={t("settings.memorySwitchTitle")}
              data-testid="setting-memory-switch"
            />
          }
          data-testid="setting-memory"
        />
        <SettingRow
          title={
            count > 0
              ? t("settings.memoryCount", { count })
              : t("settings.memoryEmpty")
          }
          description={t("settings.memoryStorage")}
          data-testid="setting-memory-count"
        />
        <SettingRow
          title={t("settings.memoryForgetTitle")}
          description={t("settings.memoryForgetDescription")}
          control={
            <Button
              variant="outline"
              onClick={() => setConfirming(true)}
              disabled={count === 0 || forget.isPending}
              data-testid="setting-memory-forget"
            >
              {t("settings.memoryForgetAction")}
            </Button>
          }
        />
        {failed && (
          <Alert variant="over" className="mx-card-pad mb-4" data-testid="settings-memory-error">
            {t("settings.memoryError")}
          </Alert>
        )}
      </SettingsSection>

      <Dialog
        open={confirming}
        onOpenChange={(next) => {
          if (!forget.isPending) setConfirming(next);
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("settings.memoryForgetDialogTitle")}</DialogTitle>
            <DialogDescription>{t("settings.memoryForgetDialogBody")}</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="outline"
              onClick={() => setConfirming(false)}
              disabled={forget.isPending}
            >
              {t("common.cancel")}
            </Button>
            <Button
              variant="destructive"
              onClick={forgetEverything}
              disabled={forget.isPending}
              data-testid="setting-memory-forget-confirm"
            >
              {t("settings.memoryForgetConfirm")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}

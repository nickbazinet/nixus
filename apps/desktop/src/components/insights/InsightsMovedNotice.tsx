import { useTranslation } from "react-i18next";
import { Alert, Button } from "@nixus/shared";
import { Info } from "lucide-react";
import { useInsightsMovedNotice } from "@/lib/insightsMovedNotice";

/** Says plainly what changed and that nothing was lost. Only ever rendered by the locked page. */
export function InsightsMovedNotice() {
  const { t } = useTranslation();
  const { dismissed, dismiss } = useInsightsMovedNotice();

  if (dismissed) return null;

  return (
    <Alert
      variant="info"
      icon={<Info />}
      className="mb-section-gap"
      data-testid="insights-moved-notice"
    >
      <p>{t("insights.locked.movedNotice")}</p>
      <Button
        size="xs"
        variant="ghost"
        className="mt-1 -ml-2 text-ink-dim"
        onClick={dismiss}
        data-testid="insights-moved-dismiss"
      >
        {t("insights.locked.movedDismiss")}
      </Button>
    </Alert>
  );
}

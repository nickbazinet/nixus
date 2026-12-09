import { useTranslation } from "react-i18next";
import type { DynamicToolUIPart } from "ai";
import { format, isValid, parseISO } from "date-fns";
import { fr as frLocale } from "date-fns/locale";
import { CircleCheck, CircleX, Loader2 } from "lucide-react";
import type { TFunction } from "i18next";
import { Tool, ToolContent, ToolHeader } from "@/components/ai-elements/tool";
import type { ToolSummary } from "@/lib/chatStream";

const TOOL_KEYS: Record<string, string> = {
  query_expenses: "queryExpenses",
  query_maintenance_status: "maintenanceStatus",
  query_maintenance_history: "maintenanceHistory",
};

interface ToolLine {
  label: string;
  value: string;
}

function text(value: unknown): string | null {
  return typeof value === "string" && value.trim() !== "" ? value : null;
}

function dayOf(value: unknown, locale: typeof frLocale | undefined): string | null {
  const raw = text(value);
  if (raw === null) return null;
  const date = parseISO(raw);
  if (!isValid(date)) return raw;
  const sameYear = date.getFullYear() === new Date().getFullYear();
  return format(date, sameYear ? "MMM d" : "PP", { locale });
}

/** The filters a tool really ran with, worded for the reader; anything it left unset is absent. */
export function describeToolFilters(
  tool: string,
  applied: Record<string, unknown>,
  t: TFunction,
  locale: typeof frLocale | undefined
): ToolLine[] {
  const lines: ToolLine[] = [];
  const add = (key: string, value: string | null) => {
    if (value !== null) lines.push({ label: t(`chat.tool.field.${key}`), value });
  };

  if (tool === "query_expenses") {
    add("category", text(applied.category_name));
    add("merchant", text(applied.merchant));
    const from = dayOf(applied.date_from, locale);
    const to = dayOf(applied.date_to, locale);
    if (from !== null && to !== null) add("dates", t("chat.tool.dateRange", { from, to }));
    else if (from !== null) add("dates", t("chat.tool.dateFrom", { date: from }));
    else if (to !== null) add("dates", t("chat.tool.dateTo", { date: to }));
    const sort = text(applied.sort);
    add("sort", sort === null ? null : t(`chat.tool.sort.${sort}`, { defaultValue: sort }));
  } else if (tool === "query_maintenance_status") {
    const status = text(applied.status_filter);
    add("status", status === null ? null : t(`chat.tool.status.${status}`, { defaultValue: status }));
  } else if (tool === "query_maintenance_history") {
    add("task", text(applied.task_type_key));
  }

  return lines;
}

/**
 * One visible tool step: what the assistant looked up, with the filters it used and how many rows
 * came back. Closed by default so a long exchange stays readable, open on demand.
 *
 * Only the structured summary reaches here, never the rows themselves, so it is safe to keep on
 * screen for as long as the message is.
 */
export function ToolStep({ part }: { part: DynamicToolUIPart }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.language.startsWith("fr") ? frLocale : undefined;
  const key = TOOL_KEYS[part.toolName] ?? "generic";
  const finished = part.state === "output-available";
  const failed = part.state === "output-error";
  const summary = finished ? (part.output as ToolSummary) : null;

  const filters = summary ? describeToolFilters(part.toolName, summary.applied, t, locale) : [];
  const segments = summary
    ? [
        ...filters.map((line) => line.value),
        t("chat.tool.resultCount", { count: summary.row_count }),
      ]
    : [];

  const title = finished
    ? [t(`chat.tool.${key}.done`), ...segments].join(" · ")
    : failed
      ? t("chat.tool.error")
      : t(`chat.tool.${key}.running`);

  const icon = finished ? (
    <CircleCheck className="size-4 text-good" />
  ) : failed ? (
    <CircleX className="size-4 text-over-ink" />
  ) : (
    <Loader2 className="size-4 animate-spin motion-reduce:animate-none" />
  );

  return (
    <Tool
      data-testid="tool-step"
      data-state={part.state}
      className={failed ? "border-over-ink/40 bg-over-bg" : undefined}
    >
      <ToolHeader icon={icon}>{title}</ToolHeader>
      {summary && (
        <ToolContent>
          <dl className="space-y-1">
            {filters.map((line) => (
              <div key={line.label} className="flex justify-between gap-3">
                <dt>{line.label}</dt>
                <dd className="text-ink">{line.value}</dd>
              </div>
            ))}
            <div className="flex justify-between gap-3">
              <dt>{t("chat.tool.field.results")}</dt>
              <dd className="text-ink">
                {t("chat.tool.resultCount", { count: summary.row_count })}
                {summary.truncated ? ` · ${t("chat.tool.truncated")}` : ""}
              </dd>
            </div>
          </dl>
        </ToolContent>
      )}
    </Tool>
  );
}

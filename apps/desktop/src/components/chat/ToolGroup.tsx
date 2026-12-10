import { useTranslation } from "react-i18next";
import type { DynamicToolUIPart } from "ai";
import { format, isValid, parseISO } from "date-fns";
import { fr as frLocale } from "date-fns/locale";
import { ChevronRight, CircleCheck, CircleX, Loader2 } from "lucide-react";
import type { TFunction } from "i18next";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@nixus/shared";
import { Shimmer } from "@/components/ai-elements/shimmer";
import type { ToolSummary } from "@/lib/chatStream";

const TOOL_KEYS: Record<string, string> = {
  query_expenses: "queryExpenses",
  query_maintenance_status: "maintenanceStatus",
  query_maintenance_history: "maintenanceHistory",
  search_conversations: "searchConversations",
};

interface ToolLine {
  key: string;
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
    if (value !== null) lines.push({ key, label: t(`chat.tool.field.${key}`), value });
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
  } else if (tool === "search_conversations") {
    const query = text(applied.query);
    add("query", query === null ? null : t("chat.tool.queryValue", { query }));
  }

  return lines;
}

const RUNNING_STATES: readonly DynamicToolUIPart["state"][] = ["input-streaming", "input-available"];

function keyOf(part: DynamicToolUIPart): string {
  return TOOL_KEYS[part.toolName] ?? "generic";
}

/**
 * What one lookup says, in one line: the filters it ran with and how many rows came back. The sort
 * order is left out: it is noise next to the category and the dates.
 */
function detailOf(
  part: DynamicToolUIPart,
  t: TFunction,
  locale: typeof frLocale | undefined
): { detail: string; truncated: boolean } {
  const summary = part.state === "output-available" ? (part.output as ToolSummary) : null;
  if (!summary) return { detail: "", truncated: false };
  const filters = describeToolFilters(part.toolName, summary.applied, t, locale).filter(
    (line) => line.key !== "sort"
  );
  return {
    detail: [
      ...filters.map((line) => line.value),
      t("chat.tool.resultCount", { count: summary.row_count }),
    ].join(" · "),
    truncated: summary.truncated,
  };
}

/**
 * Every lookup of one stretch of an answer, as one quiet line that opens into a list. It says what
 * the assistant did without taking the room of what it found: a single muted sentence while the
 * answer is being written, and the detail one click away.
 *
 * Only the structured summary reaches here, never the rows themselves, so it is safe to keep on
 * screen for as long as the message is.
 */
export function ToolGroup({ parts }: { parts: DynamicToolUIPart[] }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.language.startsWith("fr") ? frLocale : undefined;

  const running = parts.filter((part) => RUNNING_STATES.includes(part.state));
  const failed = parts.filter((part) => part.state === "output-error");
  const sameTool = parts.every((part) => part.toolName === parts[0]?.toolName);
  const key = sameTool && parts[0] ? keyOf(parts[0]) : "generic";

  let heading: string;
  if (running.length > 0) {
    heading = t(`chat.tool.${keyOf(running[running.length - 1])}.running`);
  } else if (parts.length === 1) {
    heading = failed.length > 0 ? t("chat.tool.error") : t(`chat.tool.${key}.done`);
  } else {
    heading = [
      t(`chat.tool.${key}.done`),
      t("chat.tool.group.count", { count: parts.length }),
      ...(failed.length > 0 ? [t("chat.tool.group.failed", { count: failed.length })] : []),
    ].join(" · ");
  }

  return (
    <Collapsible data-testid="tool-group" className="text-caption text-ink-faint">
      <CollapsibleTrigger className="group/trigger -ml-0.5 inline-flex max-w-full items-center gap-1 rounded px-0.5 text-left hover:text-ink-dim focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand">
        <ChevronRight
          aria-hidden="true"
          className="size-3.5 shrink-0 transition-transform group-data-[panel-open]/trigger:rotate-90 motion-reduce:transition-none"
        />
        {running.length > 0 ? (
          <Shimmer className="min-w-0 truncate">{heading}</Shimmer>
        ) : (
          <span className="min-w-0 truncate">{heading}</span>
        )}
      </CollapsibleTrigger>
      <CollapsibleContent>
        <ul className="mt-1 ml-1.5 space-y-1 border-l border-line pl-3">
          {parts.map((part) => {
            const isRunning = RUNNING_STATES.includes(part.state);
            const isFailed = part.state === "output-error";
            const { detail, truncated } = detailOf(part, t, locale);
            const line = isFailed
              ? t("chat.tool.error")
              : isRunning
                ? t(`chat.tool.${keyOf(part)}.running`)
                : [!sameTool || parts.length === 1 ? t(`chat.tool.${keyOf(part)}.done`) : null, detail]
                    .filter((segment) => segment)
                    .join(" · ") + (truncated ? ` · ${t("chat.tool.truncated")}` : "");

            return (
              <li
                key={part.toolCallId}
                className={`flex items-start gap-1.5 ${isFailed ? "text-over-ink" : ""}`}
                data-testid="tool-step"
                data-state={part.state}
              >
                <span className="mt-0.5 shrink-0" aria-hidden="true">
                  {isFailed ? (
                    <CircleX className="size-3.5" />
                  ) : isRunning ? (
                    <Loader2 className="size-3.5 animate-spin motion-reduce:animate-none" />
                  ) : (
                    <CircleCheck className="size-3.5 text-good" />
                  )}
                </span>
                <span className="min-w-0">{line}</span>
              </li>
            );
          })}
        </ul>
      </CollapsibleContent>
    </Collapsible>
  );
}

import { useState } from "react";
import { useTranslation } from "react-i18next";
import { BookmarkCheck } from "lucide-react";
import type { DynamicToolUIPart } from "ai";
import { memoryLineKey, memoryOutput } from "@/lib/chatMemory";

interface MemoryNoteProps {
  part: DynamicToolUIPart;
  /** Reverts the change by its call id. Omitted where the line is only shown, not acted on. */
  onUndo?: (callId: string) => Promise<void>;
}

/**
 * What the assistant just remembered, as a small icon that sits with the answer's other actions.
 * What happened, and the Undo, appear only while the icon is hovered or focused, so a save stays
 * out of the way until the user looks for it. The note itself is never shown: the answer already
 * says it.
 */
export function MemoryNote({ part, onUndo }: MemoryNoteProps) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const output = memoryOutput(part);
  if (!output) return null;

  const line = output.undone
    ? t("chat.memory.undone")
    : t(memoryLineKey(output.action, output.scope));

  const undo = async () => {
    if (!onUndo || busy) return;
    setBusy(true);
    setFailed(false);
    try {
      await onUndo(part.toolCallId);
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
    }
  };

  return (
    <span
      className="group/memory inline-flex items-center gap-1.5"
      data-testid="memory-note"
      data-state={output.undone ? "undone" : "saved"}
    >
      <button
        type="button"
        aria-label={line}
        className="inline-flex size-6 items-center justify-center rounded text-ink-faint hover:text-ink-dim focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand"
        data-testid="memory-icon"
      >
        <BookmarkCheck aria-hidden="true" className="size-3.5" />
      </button>
      <span
        className={`items-center gap-2 text-caption text-ink-faint group-hover/memory:inline-flex group-focus-within/memory:inline-flex ${failed ? "inline-flex" : "hidden"}`}
      >
        <span>{line}</span>
        {!output.undone && onUndo && (
          <button
            type="button"
            onClick={() => void undo()}
            disabled={busy}
            className="rounded px-0.5 text-brand-ink underline underline-offset-2 hover:text-ink focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand disabled:opacity-60"
            data-testid="memory-undo"
          >
            {t("chat.memory.undo")}
          </button>
        )}
        {failed && (
          <span className="text-over-ink" role="alert" data-testid="memory-undo-failed">
            {t("chat.memory.undoFailed")}
          </span>
        )}
      </span>
    </span>
  );
}

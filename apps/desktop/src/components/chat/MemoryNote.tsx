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
 * What the assistant just remembered, as one quiet line under its answer. It names what happened
 * and for whom, never the note itself (the answer already says it), and it offers the one thing
 * the user can do about it: Undo.
 */
export function MemoryNote({ part, onUndo }: MemoryNoteProps) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const output = memoryOutput(part);
  if (!output) return null;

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
    <p
      className="flex flex-wrap items-center gap-x-2 text-caption text-ink-faint"
      data-testid="memory-note"
      data-state={output.undone ? "undone" : "saved"}
    >
      <BookmarkCheck aria-hidden="true" className="size-3.5 shrink-0" />
      <span>{output.undone ? t("chat.memory.undone") : t(memoryLineKey(output.action, output.scope))}</span>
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
    </p>
  );
}

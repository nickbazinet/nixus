import type { DynamicToolUIPart } from "ai";

export type MemoryAction = "add" | "update" | "delete";
export type MemoryScope = "shared" | "agent";

/** The name `memory_changed` events and stored lines give the part, so one test says what it is. */
export const MEMORY_TOOL = "memory";

/** What a "Remembered" line knows. Never the note's text: the answer already says it. */
export interface MemoryNoteOutput {
  action: MemoryAction;
  scope: MemoryScope;
  undone: boolean;
}

export type MemoryToolPart = DynamicToolUIPart;

export function isMemoryPart(part: { type: string; toolName?: string }): boolean {
  return part.type === "dynamic-tool" && part.toolName === MEMORY_TOOL;
}

export function memoryPart(
  callId: string,
  action: MemoryAction,
  scope: MemoryScope,
  undone: boolean
): MemoryToolPart {
  return {
    type: "dynamic-tool",
    toolName: MEMORY_TOOL,
    toolCallId: callId,
    state: "output-available",
    input: { action, scope },
    output: { action, scope, undone } satisfies MemoryNoteOutput,
  };
}

export function memoryOutput(part: MemoryToolPart): MemoryNoteOutput | null {
  if (part.state !== "output-available") return null;
  const output = part.output as Partial<MemoryNoteOutput> | null | undefined;
  if (!output || !output.action || !output.scope) return null;
  return { action: output.action, scope: output.scope, undone: output.undone === true };
}

/** The i18n key of the line a change leaves: what happened, and for whom a new note is. */
export function memoryLineKey(action: MemoryAction, scope: MemoryScope): string {
  switch (action) {
    case "add":
      return scope === "shared" ? "chat.memory.addedShared" : "chat.memory.added";
    case "update":
      return "chat.memory.updated";
    case "delete":
      return "chat.memory.deleted";
  }
}

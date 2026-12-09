import {
  chatAttachmentMessageKey,
  hostedAiIsRetryable,
  hostedAiMessageKey,
  isHostedAiError,
  parseAppError,
  type HostedAiErrorCode,
} from "@/lib/appError";

export interface ChatError {
  message: string;
  type?: string;
  /** Present only when `type` is `hosted_ai`; drives the typed alert copy. */
  code?: HostedAiErrorCode;
  /** Present only when `type` is `attachment`; the i18n key for the refusal reason. */
  messageKey?: string;
  /** Whether running the turn again can help. */
  recoverable: boolean;
}

/**
 * The raw `AppError` a failed turn carried. The stream's `error` chunk holds only text, so the
 * backend serializes the error as JSON into it; an error that is not that JSON (a webview-side
 * fault) comes through as plain text.
 */
function rawErrorOf(error: unknown): unknown {
  if (!(error instanceof Error)) return error;
  try {
    return JSON.parse(error.message);
  } catch {
    return error.message;
  }
}

/** Sorts a failed turn into the cases the chat surfaces draw an alert for. */
export function narrowChatError(error: unknown): ChatError {
  const raw = rawErrorOf(error);
  const parsed = parseAppError(raw);

  if (parsed.type === "not_configured") {
    return { message: parsed.message ?? "", type: "not_configured", recoverable: false };
  }

  // The attachment was refused at the real boundary, so nothing was written and no quota unit
  // was spent.
  const attachmentKey = chatAttachmentMessageKey(raw);
  if (attachmentKey) {
    return {
      message: parsed.message ?? "",
      type: "attachment",
      messageKey: attachmentKey,
      recoverable: false,
    };
  }

  if (isHostedAiError(parsed)) {
    return {
      message: parsed.message,
      type: "hosted_ai",
      code: parsed.code,
      recoverable: hostedAiIsRetryable(parsed.code),
    };
  }

  if (parsed.type === "validation" && parsed.message === "Conversation not found") {
    return { message: parsed.message, type: "validation", recoverable: false };
  }

  return { message: parsed.message ?? "", type: "generic", recoverable: true };
}

/** The one sentence a compact surface (the floating bar) shows for a failed turn. */
export function chatErrorMessageKey(error: ChatError): string {
  switch (error.type) {
    case "not_configured":
      return "settings.notConfiguredPrompt";
    case "attachment":
      return error.messageKey ?? "chat.genericError";
    case "hosted_ai":
      return error.code ? hostedAiMessageKey(error.code) : "chat.genericError";
    case "validation":
      return "chat.conversationNotFound";
    default:
      return "chat.genericError";
  }
}

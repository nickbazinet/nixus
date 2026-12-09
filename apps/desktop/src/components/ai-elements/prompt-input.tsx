import { useRef, type ComponentProps, type KeyboardEvent } from "react";
import { ArrowUp, Square } from "lucide-react";
import { Button, InputGroup, InputGroupTextarea } from "@nixus/shared";

/** The composer's pill: the group owns the border, its children own the controls. */
export function PromptInput({ className, ...props }: ComponentProps<typeof InputGroup>) {
  return <InputGroup className={className} {...props} />;
}

/**
 * Enter sends and Shift+Enter breaks the line. A key press that is confirming an IME composition
 * is never a send: it would submit half a word for anyone typing in a composed script.
 */
export function PromptInputTextarea({
  onSubmit,
  onKeyDown,
  className,
  ...props
}: ComponentProps<typeof InputGroupTextarea> & { onSubmit?: () => void }) {
  const composing = useRef(false);

  const handleKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    onKeyDown?.(event);
    if (event.defaultPrevented) return;
    if (event.key !== "Enter" || event.shiftKey) return;
    if (composing.current || event.nativeEvent.isComposing) return;
    event.preventDefault();
    onSubmit?.();
  };

  return (
    <InputGroupTextarea
      rows={1}
      onKeyDown={handleKeyDown}
      onCompositionStart={() => {
        composing.current = true;
      }}
      onCompositionEnd={() => {
        composing.current = false;
      }}
      className={className}
      {...props}
    />
  );
}

/** Send while idle, Stop while a turn is running: one button, so the pill never reflows. */
export function PromptInputSubmit({
  streaming,
  disabled,
  onSend,
  onStop,
  sendLabel,
  stopLabel,
  sendTestId,
  stopTestId,
}: {
  streaming: boolean;
  disabled: boolean;
  onSend: () => void;
  onStop: () => void;
  sendLabel: string;
  stopLabel: string;
  sendTestId: string;
  stopTestId: string;
}) {
  if (streaming) {
    return (
      <Button
        size="icon"
        className="shrink-0"
        onClick={onStop}
        aria-label={stopLabel}
        data-testid={stopTestId}
      >
        <Square aria-hidden="true" className="fill-current" />
      </Button>
    );
  }

  return (
    <Button
      size="icon"
      className="shrink-0"
      onClick={onSend}
      disabled={disabled}
      aria-disabled={disabled || undefined}
      aria-label={sendLabel}
      data-testid={sendTestId}
    >
      <ArrowUp aria-hidden="true" />
    </Button>
  );
}

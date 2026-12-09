import type { ComponentProps } from "react";
import {
  MessageScroller as MessageScrollerPrimitive,
  useMessageScroller,
  useMessageScrollerScrollable,
} from "@shadcn/react/message-scroller";
import { ArrowDown } from "lucide-react";
import { Button } from "@nixus/shared";
import { cn } from "@/lib/utils";

/**
 * The scrolling transcript. It follows a streaming answer only while the reader is at the bottom;
 * scrolling up hands control back to them and the jump button offers the way down again.
 */
export function MessageScroller({
  className,
  ...props
}: ComponentProps<typeof MessageScrollerPrimitive.Root>) {
  return (
    <MessageScrollerPrimitive.Root
      className={cn("relative flex min-h-0 flex-1 flex-col overflow-hidden", className)}
      {...props}
    />
  );
}

export const MessageScrollerProvider = MessageScrollerPrimitive.Provider;

/**
 * The element that scrolls, and the `role="log"` list. Deliberately not a live region: each message
 * announces its own sentences. `aria-label` has no usable default, so every caller names its log.
 */
export function MessageScrollerViewport({
  className,
  ...props
}: ComponentProps<typeof MessageScrollerPrimitive.Viewport> & { "aria-label": string }) {
  return (
    <MessageScrollerPrimitive.Viewport
      role="log"
      className={cn(
        "size-full min-h-0 min-w-0 overflow-y-auto overscroll-contain px-1 py-5 data-pending-scroll:invisible",
        className
      )}
      {...props}
    />
  );
}

/** Layout only: the viewport above is the log, so a second `log` here would announce twice. */
export function MessageScrollerContent({
  className,
  ...props
}: ComponentProps<typeof MessageScrollerPrimitive.Content>) {
  return (
    <MessageScrollerPrimitive.Content
      role="presentation"
      className={cn("flex min-h-full flex-col gap-4", className)}
      {...props}
    />
  );
}

export function MessageScrollerItem({
  className,
  ...props
}: ComponentProps<typeof MessageScrollerPrimitive.Item>) {
  return <MessageScrollerPrimitive.Item className={cn("min-w-0 shrink-0", className)} {...props} />;
}

export function MessageScrollerButton({
  className,
  label,
  ...props
}: Omit<ComponentProps<typeof MessageScrollerPrimitive.Button>, "render" | "children"> & {
  label: string;
}) {
  return (
    <MessageScrollerPrimitive.Button
      className={cn(
        "absolute bottom-3 left-1/2 -translate-x-1/2 transition-[translate,scale,opacity] duration-200 data-[active=false]:pointer-events-none data-[active=false]:translate-y-2 data-[active=false]:scale-95 data-[active=false]:opacity-0",
        className
      )}
      render={<Button variant="outline" size="icon-sm" className="shadow-float" />}
      aria-label={label}
      data-testid="chat-jump-to-latest"
      {...props}
    >
      <ArrowDown aria-hidden="true" />
    </MessageScrollerPrimitive.Button>
  );
}

export { useMessageScroller, useMessageScrollerScrollable };

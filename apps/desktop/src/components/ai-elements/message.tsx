import { memo, type ComponentProps } from "react";
import remarkGfm from "remark-gfm";
import { Streamdown } from "streamdown";
import { Button, IconChip } from "@nixus/shared";
import { Sparkles } from "lucide-react";
import { cn } from "@/lib/utils";
import { markdownComponents } from "./markdown-components";

/** One row of the transcript: the assistant on the left behind its spark, the user on the right. */
export function Message({
  from,
  className,
  children,
  ...props
}: ComponentProps<"div"> & { from: "user" | "assistant" }) {
  const isUser = from === "user";
  return (
    <div
      className={cn("flex gap-3", isUser ? "justify-end" : "justify-start", className)}
      data-testid={`chat-message-${from}`}
      {...props}
    >
      {!isUser && <IconChip icon={Sparkles} size="sm" className="mt-0.5" />}
      {children}
    </div>
  );
}

/**
 * The bubble. `bare` drops the chrome for a message whose content brings its own (an action
 * card): a card nested in a bubble is two borders saying the same thing.
 */
export function MessageContent({
  from,
  bare,
  className,
  ...props
}: ComponentProps<"div"> & { from: "user" | "assistant"; bare?: boolean }) {
  return (
    <div
      className={cn(
        "flex min-w-0 max-w-[80%] flex-col gap-2 text-body text-ink",
        from === "user" && "rounded-2xl bg-brand-soft px-4 py-2.5",
        from === "assistant" && !bare && "rounded-2xl border border-line bg-card px-4 py-3",
        className
      )}
      {...props}
    />
  );
}

// remark-gfm defaults singleTilde to true, which renders "~$430" (approximately $430) as
// struck-through — the assistant would appear to cross out dollar figures.
const remarkPlugins = [[remarkGfm, { singleTilde: false }]] as ComponentProps<
  typeof Streamdown
>["remarkPlugins"];

/**
 * An answer's markdown, rendered while it streams. No mermaid, math or code-highlighting plugin is
 * enabled, and the controls and link-confirmation chrome Streamdown adds by default are off: the
 * answer looks the same whether it is still arriving or finished.
 */
export const MessageResponse = memo(
  ({ className, ...props }: ComponentProps<typeof Streamdown>) => (
    <Streamdown
      className={cn("money space-y-0 [&>*:first-child]:mt-0 [&>*:last-child]:mb-0", className)}
      components={markdownComponents}
      remarkPlugins={remarkPlugins}
      controls={false}
      linkSafety={{ enabled: false }}
      {...props}
    />
  ),
  (prev, next) => prev.children === next.children && prev.isAnimating === next.isAnimating
);
MessageResponse.displayName = "MessageResponse";

export function MessageActions({ className, ...props }: ComponentProps<"div">) {
  return <div className={cn("flex items-center gap-1", className)} {...props} />;
}

export function MessageAction({
  label,
  children,
  ...props
}: Omit<ComponentProps<typeof Button>, "aria-label"> & { label: string }) {
  return (
    <Button
      variant="ghost"
      size="icon-xs"
      className="text-ink-dim"
      aria-label={label}
      title={label}
      {...props}
    >
      {children}
    </Button>
  );
}

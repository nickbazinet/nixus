import type { ComponentProps, ReactNode } from "react";
import { ChevronDown } from "lucide-react";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@nixus/shared";
import { cn } from "@/lib/utils";

/** The frame of one visible tool step: a collapsible line, closed unless the user opens it. */
export function Tool({ className, ...props }: ComponentProps<typeof Collapsible>) {
  return (
    <Collapsible
      className={cn("rounded-xl border border-line bg-track/50", className)}
      {...props}
    />
  );
}

export function ToolHeader({
  icon,
  children,
  className,
  ...props
}: ComponentProps<typeof CollapsibleTrigger> & { icon: ReactNode }) {
  return (
    <CollapsibleTrigger
      className={cn(
        "group/trigger flex w-full min-w-0 items-center gap-2 px-3 py-2 text-left text-caption text-ink-dim",
        className
      )}
      {...props}
    >
      <span className="shrink-0" aria-hidden="true">
        {icon}
      </span>
      <span className="min-w-0 flex-1 truncate">{children}</span>
      <ChevronDown
        aria-hidden="true"
        className="size-3.5 shrink-0 transition-transform group-data-[panel-open]/trigger:rotate-180"
      />
    </CollapsibleTrigger>
  );
}

export function ToolContent({ className, ...props }: ComponentProps<typeof CollapsibleContent>) {
  return (
    <CollapsibleContent
      className={cn("border-t border-line px-3 py-2 text-caption text-ink-dim", className)}
      {...props}
    />
  );
}

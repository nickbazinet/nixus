import type { ComponentProps } from "react";
import { focusRing } from "@nixus/shared";
import { cn } from "@/lib/utils";

/** A starter question the user can send with one click. */
export function Suggestion({
  suggestion,
  onClick,
  className,
  children,
  ...props
}: Omit<ComponentProps<"button">, "onClick"> & {
  suggestion: string;
  onClick?: (suggestion: string) => void;
}) {
  return (
    <button
      type="button"
      onClick={() => onClick?.(suggestion)}
      className={cn(
        "min-h-target-min rounded-full border border-line-strong bg-card px-3.5 py-1.5 text-caption text-ink transition-colors hover:border-brand/40 hover:bg-hover",
        focusRing,
        className
      )}
      {...props}
    >
      {children ?? suggestion}
    </button>
  );
}

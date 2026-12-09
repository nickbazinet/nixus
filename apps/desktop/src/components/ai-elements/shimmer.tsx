import { cn } from "@/lib/utils";

/**
 * Text with a highlight sweeping across it: the "still working" voice for a state that has no
 * content yet. Under reduced motion it stays a plain dim line, which says the same thing.
 */
export function Shimmer({ children, className }: { children: string; className?: string }) {
  return (
    <span
      className={cn(
        "inline-block animate-shimmer bg-[length:250%_100%] bg-clip-text text-transparent motion-reduce:animate-none motion-reduce:bg-none motion-reduce:text-ink-dim",
        className
      )}
      style={{
        backgroundImage:
          "linear-gradient(90deg, var(--ink-dim) 35%, var(--ink) 50%, var(--ink-dim) 65%)",
      }}
    >
      {children}
    </span>
  );
}

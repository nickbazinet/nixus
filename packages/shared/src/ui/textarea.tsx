import * as React from "react"

import { cn } from "../lib/cn"
import { focusRing } from "./focus"

function Textarea({ className, ...props }: React.ComponentProps<"textarea">) {
  return (
    <textarea
      data-slot="textarea"
      className={cn(
        "field-sizing-content min-h-9 w-full min-w-0 resize-none rounded-sm border border-line-strong bg-card px-3 py-1.5 text-body text-ink transition-colors placeholder:text-ink-faint disabled:pointer-events-none disabled:cursor-not-allowed disabled:border-line disabled:text-ink-disabled aria-disabled:cursor-not-allowed aria-disabled:border-line aria-disabled:text-ink-disabled aria-invalid:border-over",
        focusRing,
        className
      )}
      {...props}
    />
  )
}

export { Textarea }

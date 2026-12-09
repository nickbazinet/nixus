import * as React from "react"

import { cn } from "../lib/cn"
import { Textarea } from "./textarea"

// The group owns the border and the focus treatment, so the field inside it draws neither: a
// field with its own ring inside a bordered pill would show two outlines for one control.
function InputGroup({ className, ...props }: React.ComponentProps<"div">) {
  return (
    <div
      role="group"
      data-slot="input-group"
      className={cn(
        "flex w-full min-w-0 items-end gap-2 rounded-3xl border border-line bg-card py-2 pr-2 pl-4 transition-colors focus-within:border-brand/40",
        className
      )}
      {...props}
    />
  )
}

function InputGroupAddon({
  className,
  align = "start",
  ...props
}: React.ComponentProps<"div"> & { align?: "start" | "end" }) {
  return (
    <div
      data-slot="input-group-addon"
      data-align={align}
      className={cn(
        "flex min-h-9 shrink-0 items-center gap-1 text-ink-dim",
        align === "end" && "ml-auto",
        className
      )}
      {...props}
    />
  )
}

function InputGroupTextarea({
  className,
  ...props
}: React.ComponentProps<typeof Textarea>) {
  return (
    <Textarea
      data-slot="input-group-control"
      className={cn(
        "max-h-40 min-h-9 flex-1 border-0 bg-transparent px-0 py-1.5 focus-visible:outline-0",
        className
      )}
      {...props}
    />
  )
}

export { InputGroup, InputGroupAddon, InputGroupTextarea }

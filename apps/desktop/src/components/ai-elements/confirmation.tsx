import type { ComponentProps, ReactNode } from "react";
import type { DynamicToolUIPart } from "ai";
import { Button } from "@nixus/shared";
import { cn } from "@/lib/utils";

/**
 * The states a confirmation moves through, as the AI SDK names them for a tool part. A proposal
 * waits in `approval-requested`, is `approval-responded` while the answer is being recorded, and
 * ends `output-available` (confirmed), `output-denied` (cancelled) or `output-error` (failed).
 */
export type ConfirmationState = DynamicToolUIPart["state"];

const REQUESTING: readonly ConfirmationState[] = ["approval-requested", "approval-responded"];

/** The frame of one proposal. Its parts show or hide with the state, so the card is one thing. */
export function Confirmation({
  state,
  className,
  ...props
}: ComponentProps<"div"> & { state: ConfirmationState }) {
  return (
    <div
      className={cn("rounded-xl border border-line bg-card", className)}
      data-state={state}
      {...props}
    />
  );
}

export function ConfirmationTitle({ className, ...props }: ComponentProps<"h4">) {
  return <h4 className={cn("font-display text-h2 text-ink", className)} {...props} />;
}

/** Shown only while the proposal still waits for an answer. */
export function ConfirmationRequest({
  state,
  children,
}: {
  state: ConfirmationState;
  children: ReactNode;
}) {
  return REQUESTING.includes(state) ? <>{children}</> : null;
}

export function ConfirmationAccepted({
  state,
  children,
}: {
  state: ConfirmationState;
  children: ReactNode;
}) {
  return state === "output-available" ? <>{children}</> : null;
}

export function ConfirmationRejected({
  state,
  children,
}: {
  state: ConfirmationState;
  children: ReactNode;
}) {
  return state === "output-denied" || state === "output-error" ? <>{children}</> : null;
}

export function ConfirmationActions({ className, ...props }: ComponentProps<"div">) {
  return <div className={cn("mt-4 flex gap-2", className)} {...props} />;
}

export function ConfirmationAction(props: ComponentProps<typeof Button>) {
  return <Button size="sm" {...props} />;
}

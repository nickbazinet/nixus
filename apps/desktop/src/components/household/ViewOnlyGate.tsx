import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Lock } from "lucide-react";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@nixus/shared";
import { useHouseholdViewOnly } from "@/hooks/useHousehold";
import { cn } from "@/lib/utils";

/**
 * HD-9 / FR-41 on screen: one wrapper that turns a write affordance into a view-only one.
 *
 * DISABLED AND NOT HIDDEN, which is mockup `17-grace-lapsed`'s decision: a page whose controls
 * vanish for a week stops making sense, and the member has to be able to see what they will get
 * back when they renew. The lock and the tooltip are the reason, and the reason is the whole
 * point — a control that silently does nothing is worse than one that is absent.
 *
 * WHY A WRAPPER rather than a prop on every button: the affordances are spread over a dozen
 * surfaces written before households existed, and threading a `disabled` through each of them
 * would be a dozen chances to miss one. A wrapper lets the gate be applied at the SEAMS every
 * surface already goes through — the page header's actions, the inline editors, a row's overflow
 * menu — so one place decides and the surfaces keep their own code.
 *
 * `inert` is what actually stops the interaction: it removes the subtree from the tab order and
 * from hit-testing, so a nested button, an anchor, a menu trigger and a `role="button"` span are
 * all neutralised without this wrapper knowing which it holds. `aria-disabled` on the group is
 * what a screen reader reads, and the lock beside it carries the same information visually with
 * the tooltip spelling it out (UX-DR25: never colour or an icon alone — the tooltip is text, and
 * the title attribute keeps it readable where the popup cannot open).
 *
 * The wrapper is a NO-OP everywhere else, which is why it is safe at a shared seam: a personal
 * ledger, an active household member and a household that is not the open dataset all render
 * exactly their children, with no extra element in the tree.
 */
export function ViewOnlyGate({
  children,
  className,
  /** `inline-flex` suits a value inside a row; the default suits a cluster of buttons. */
  inline = false,
  testId = "view-only-gate",
}: {
  readonly children: ReactNode;
  readonly className?: string;
  readonly inline?: boolean;
  readonly testId?: string;
}) {
  const { t } = useTranslation();
  const viewOnly = useHouseholdViewOnly();

  if (!viewOnly) return <>{children}</>;

  const reason = t("household.viewOnlyTooltip");

  return (
    <TooltipProvider delay={0}>
      <Tooltip>
        <TooltipTrigger
          render={
            <span
              className={cn(
                inline ? "inline-flex" : "flex",
                "items-center gap-1.5",
                className
              )}
              aria-disabled="true"
              title={reason}
              data-testid={testId}
            />
          }
        >
          <Lock
            className={inline ? "size-3.5 shrink-0" : "size-4 shrink-0"}
            aria-hidden="true"
          />
          {/* Opacity rather than a disabled style per control: the children are whatever the
           * surface renders, and they keep their own shapes so the page still reads normally. */}
          <span inert className="flex items-center gap-3 opacity-50">
            {children}
          </span>
        </TooltipTrigger>
        <TooltipContent side="bottom">{reason}</TooltipContent>
      </Tooltip>
    </TooltipProvider>
  );
}

import { useTranslation } from "react-i18next";
import { Search } from "lucide-react";
import { focusRing } from "@nixus/shared";
import { ProfileMenu } from "@/components/auth/ProfileMenu";
import { HouseholdSwitcher } from "@/components/household/HouseholdSwitcher";
import { useInHouseholdView } from "@/hooks/useHousehold";
import { cn } from "@/lib/utils";

// The handler in __root.tsx accepts Cmd or Ctrl; show the one that matches the platform.
const IS_MAC = /Mac|iPhone|iPad/i.test(navigator.userAgent);
const SEARCH_SHORTCUT = IS_MAC ? "⌘K" : "Ctrl+K";

interface TopBarProps {
  onSearchClick?: () => void;
}

export function TopBar({ onSearchClick }: TopBarProps) {
  const { t } = useTranslation();
  // The search field asks a different question in each scope, so it says which one it is asking
  // (UX-DR3): the household's ledger, or everything on this computer.
  const { inHousehold } = useInHouseholdView();
  const placeholderKey = inHousehold
    ? "household.searchPlaceholder"
    : "topbar.searchPlaceholder";

  return (
    <header className="shrink-0 bg-chrome">
      <div className="mx-auto flex h-[76px] w-full max-w-[1280px] items-center gap-4 px-page-x">
        {/* The search field and the right-hand cluster are flex SIBLINGS, not a centred field with
         * an absolutely pinned cluster over it: pinned, the switcher sat on top of the field's
         * right edge at every window width narrow enough for the two to meet. The field is the one
         * that gives way (`min-w-0 flex-1`, capped at its own 560px) and the cluster keeps its
         * size, because a truncated household name is a worse answer than a shorter search box. */}
        <div className="flex min-w-0 flex-1 justify-center">
          <button
            type="button"
            onClick={onSearchClick}
            className={cn(
              "flex h-11 w-full max-w-[560px] min-w-0 min-h-target-min cursor-pointer items-center gap-3 rounded-full border border-line bg-card pr-2 pl-4 transition-colors hover:border-line-strong",
              focusRing
            )}
            aria-label={t("topbar.searchAriaLabel")}
            data-testid="topbar-search-trigger"
          >
            <Search
              className="icon-gradient size-[18px] shrink-0"
              strokeWidth={2}
              aria-hidden="true"
            />
            <span className="min-w-0 flex-1 truncate text-left text-body text-ink-dim">
              {t(placeholderKey)}
            </span>
            {/* Read as content, not a badge, so it sits at the 13px caption floor rather than micro. */}
            <kbd className="shrink-0 rounded-sm border border-line bg-page px-2 py-0.5 font-sans text-caption font-bold text-ink">
              {SEARCH_SHORTCUT}
            </kbd>
          </button>
        </div>

        {/* The switcher sits left of the account menu, as both mockups put it. There is no second
         * household face here any more: the account menu IS the member's own picture, and a
         * monogram of the household's initials beside it only repeated the name the switcher
         * already says. */}
        <div className="flex shrink-0 items-center gap-3">
          <HouseholdSwitcher />
          <ProfileMenu />
        </div>
      </div>
    </header>
  );
}

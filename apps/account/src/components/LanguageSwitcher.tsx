import { useRouterState } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { cn } from "@nixus/shared";

import type { Locale } from "@/lib/i18n";
import { switchLocalePath } from "@/lib/locale-switch";

const OPTIONS = [
  { locale: "en", short: "EN", nameKey: "language.nameEn" },
  { locale: "fr", short: "FR", nameKey: "language.nameFr" },
] as const satisfies ReadonlyArray<{ locale: Locale; short: string; nameKey: string }>;

/**
 * EN ⇄ FR, as the same two-option segmented control the marketing site has.
 *
 * Plain `<a href>`: each language is its own server-rendered document, so only a
 * full navigation fetches the other one. The query string is deliberately not
 * carried over: `?plan=` is request-supplied and must never be echoed into a page.
 */
export function LanguageSwitcher({
  locale,
  className,
}: {
  readonly locale: Locale;
  readonly className?: string;
}) {
  const { t } = useTranslation();
  const pathname = useRouterState({ select: (state) => state.location.pathname });

  return (
    <nav
      aria-label={t("language.label")}
      className={cn(
        "flex items-center gap-0.5 rounded-full border border-line bg-white p-0.5",
        className,
      )}
    >
      {OPTIONS.map((option) => {
        const active = option.locale === locale;
        const name = t(option.nameKey);
        return (
          <a
            key={option.locale}
            href={switchLocalePath(pathname, option.locale)}
            hrefLang={option.locale}
            aria-current={active ? "true" : undefined}
            aria-label={active ? name : t("language.switchTo", { language: name })}
            className={cn(
              "grid min-h-9 min-w-10 place-items-center rounded-full px-2 text-xs font-bold tracking-wide transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50",
              active
                ? "bg-brand-soft text-brand-ink"
                : "text-ink-dim hover:bg-hover hover:text-ink",
            )}
          >
            {option.short}
          </a>
        );
      })}
    </nav>
  );
}

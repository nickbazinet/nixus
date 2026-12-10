import { useState } from "react";
import { useRouterState } from "@tanstack/react-router";
import { Menu, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@nixus/shared";

import type { AccountView } from "@/actions/gate";
import { BrandWordmark } from "./BrandWordmark";
import { LanguageSwitcher } from "./LanguageSwitcher";
import { headerIdentity, type HeaderIdentity } from "@/lib/identity";
import type { Locale } from "@/lib/i18n";
import {
  marketingFeaturesUrl,
  marketingFoundingUsersUrl,
  marketingMissionUrl,
  marketingPricingUrl,
  marketingPrivacyUrl,
} from "@/lib/marketing";
import { destinationPath, profileDestination } from "@/server/destinations";

const FOCUS_CLASS = "outline-none focus-visible:ring-3 focus-visible:ring-ring/50";

const NAV_LINK_CLASS = `whitespace-nowrap rounded-full px-2.5 py-2 text-[0.9rem] text-[#3d3d58] transition-colors hover:bg-white hover:text-ink ${FOCUS_CLASS}`;

const MENU_LINK_CLASS = `flex min-h-12 w-full items-center rounded-xl px-3 text-left text-lg text-[#3d3d58] ${FOCUS_CLASS}`;

// French labels are longer, so the full bar needs more room before it stops
// wrapping or overflowing; below the threshold the menu button takes over. The
// signed-in pill and the sign-out control are wider than the marketing site's
// "Log in" and "Get started", hence the thresholds sit a little above theirs.
const BAR_CLASS = {
  en: {
    bar: "hidden items-center gap-1 min-[1100px]:flex",
    menu: "flex items-center gap-2 min-[1100px]:hidden",
    panel: "min-[1100px]:hidden",
  },
  fr: {
    bar: "hidden items-center gap-1 min-[1220px]:flex",
    menu: "flex items-center gap-2 min-[1220px]:hidden",
    panel: "min-[1220px]:hidden",
  },
} as const satisfies Record<Locale, { bar: string; menu: string; panel: string }>;

function Avatar({ identity }: { readonly identity: HeaderIdentity }) {
  return identity.avatarSrc === null ? (
    <span
      aria-hidden="true"
      className="inline-flex size-7 shrink-0 items-center justify-center rounded-full bg-logo-gradient text-xs font-bold text-white"
    >
      {identity.initials}
    </span>
  ) : (
    <img
      src={identity.avatarSrc}
      alt=""
      width={28}
      height={28}
      className="size-7 shrink-0 rounded-full object-cover"
    />
  );
}

/**
 * The account app's header: the marketing site's header, link for link, with the
 * signed-in account's pill and "Log out" where nixusapp.com has "Log in" and
 * "Get started".
 *
 * Every page this shell renders is behind a session, so the sign-out control is
 * unconditional. The pill reads the account page's loader data when it is the
 * current route; on any other page (the Stripe-return page) it is simply absent.
 */
export function SiteHeader({ locale }: { readonly locale: Locale }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const account = useRouterState({
    select: (state) => {
      for (const match of state.matches) {
        const data = match.loaderData as { account?: AccountView } | undefined;
        if (data?.account) return data.account;
      }
      return null;
    },
  });
  const identity = account === null ? null : headerIdentity(account);
  const accountHref = `${destinationPath(profileDestination(locale))}#personal`;

  const nav = [
    { href: marketingFeaturesUrl(locale), label: t("header.features") },
    { href: marketingPricingUrl(locale), label: t("header.pricing") },
    { href: marketingMissionUrl(locale), label: t("header.mission") },
    { href: marketingPrivacyUrl(locale), label: t("header.privacy") },
    { href: marketingFoundingUsersUrl(locale), label: t("header.foundingUsers") },
  ];

  return (
    <header
      role="banner"
      className="sticky top-0 z-50 border-b border-transparent bg-page/85 backdrop-blur-md supports-[backdrop-filter]:bg-page/75"
    >
      <div className="mx-auto flex h-[4.5rem] w-full max-w-6xl items-center justify-between gap-6 px-[clamp(1.25rem,0.5rem+3vw,2rem)]">
        <BrandWordmark locale={locale} />

        <nav aria-label={t("header.navAria")} className={BAR_CLASS[locale].bar}>
          {nav.map((item) => (
            <a key={item.href} href={item.href} className={NAV_LINK_CLASS}>
              {item.label}
            </a>
          ))}
          <LanguageSwitcher locale={locale} className="ml-3" />
          {identity === null ? null : (
            <a
              href={accountHref}
              data-testid="header-account"
              className={`ml-1 inline-flex max-w-40 items-center gap-2 rounded-full bg-brand-soft p-1 pr-3.5 text-sm font-semibold text-brand-ink hover:brightness-[0.98] ${FOCUS_CLASS}`}
            >
              <Avatar identity={identity} />
              <span className="truncate">{identity.name}</span>
            </a>
          )}
          {/* A form POST, so the browser sends `Origin` and the route can verify
              it. A link would be a GET, which no state change may be. */}
          <form method="post" action="/auth/signout" className="ml-1">
            <button
              type="submit"
              data-testid="sign-out"
              className={cn(NAV_LINK_CLASS, "cursor-pointer")}
            >
              {t("profile.signOut")}
            </button>
          </form>
        </nav>

        <div className={BAR_CLASS[locale].menu}>
          <LanguageSwitcher locale={locale} />
          <button
            type="button"
            className={`mkt-tap grid size-11 place-items-center rounded-full text-ink hover:bg-white ${FOCUS_CLASS}`}
            aria-expanded={open}
            aria-controls="mobile-nav"
            aria-label={open ? t("header.closeMenu") : t("header.openMenu")}
            onClick={() => setOpen((v) => !v)}
          >
            {open ? <X className="size-6" /> : <Menu className="size-6" />}
          </button>
        </div>
      </div>

      {open ? (
        <nav
          id="mobile-nav"
          aria-label={t("header.navAria")}
          onClick={(event) => {
            if ((event.target as HTMLElement).closest("a")) setOpen(false);
          }}
          className={cn(
            "border-t border-line bg-page px-5 pb-6 pt-3 shadow-[0_20px_30px_-20px_rgba(20,20,43,0.25)]",
            BAR_CLASS[locale].panel,
          )}
        >
          <ul role="list" className="flex flex-col">
            {nav.map((item) => (
              <li key={item.href}>
                <a href={item.href} className={MENU_LINK_CLASS}>
                  {item.label}
                </a>
              </li>
            ))}
            {identity === null ? null : (
              <li>
                <a href={accountHref} className={cn(MENU_LINK_CLASS, "gap-3 font-semibold")}>
                  <Avatar identity={identity} />
                  <span className="truncate">{identity.name}</span>
                </a>
              </li>
            )}
            <li>
              <form method="post" action="/auth/signout">
                <button type="submit" className={cn(MENU_LINK_CLASS, "cursor-pointer")}>
                  {t("profile.signOut")}
                </button>
              </form>
            </li>
          </ul>
        </nav>
      ) : null}
    </header>
  );
}

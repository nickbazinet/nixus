import { useTranslation } from "react-i18next";

import {
  FACEBOOK_URL,
  GITHUB_URL,
  INSTAGRAM_URL,
  marketingDownloadUrl,
  marketingFeaturesUrl,
  marketingFoundingUsersUrl,
  marketingMissionUrl,
  marketingPricingUrl,
  marketingPrivacyPolicyUrl,
  marketingPrivacyUrl,
  marketingTermsUrl,
} from "@/lib/marketing";
import type { Locale } from "@/lib/i18n";

const LINK_CLASS =
  "mkt-tap inline-flex items-center rounded-sm text-[0.95rem] text-white/70 outline-none transition-colors hover:text-white focus-visible:ring-3 focus-visible:ring-white/50";

type FooterLink = {
  readonly label: string;
  readonly href: string;
  readonly external?: boolean;
  readonly testId?: string;
};

/**
 * The marketing site's footer, same columns and same copy as nixusapp.com
 * (`apps/web/src/components/SiteFooter.tsx`), without the language switcher —
 * this app's locale follows the URL the visitor arrived on.
 *
 * Every link is absolute: this is a separate origin from the marketing site.
 */
export function SiteFooter({ locale }: { readonly locale: Locale }) {
  const { t } = useTranslation();

  const columns: ReadonlyArray<{ heading: string; links: readonly FooterLink[] }> = [
    {
      heading: t("footer.columnProduct"),
      links: [
        { label: t("footer.linkFeatures"), href: marketingFeaturesUrl(locale) },
        { label: t("footer.linkPricing"), href: marketingPricingUrl(locale) },
        { label: t("footer.linkDownload"), href: marketingDownloadUrl(locale) },
      ],
    },
    {
      heading: t("footer.columnCompany"),
      links: [
        { label: t("footer.linkMission"), href: marketingMissionUrl(locale) },
        { label: t("footer.linkFoundingUsers"), href: marketingFoundingUsersUrl(locale) },
        { label: t("footer.linkGithub"), href: GITHUB_URL, external: true },
      ],
    },
    {
      heading: t("footer.columnFollow"),
      links: [
        { label: t("footer.linkInstagram"), href: INSTAGRAM_URL, external: true },
        { label: t("footer.linkFacebook"), href: FACEBOOK_URL, external: true },
      ],
    },
    {
      heading: t("footer.columnLegal"),
      links: [
        {
          label: t("footer.linkPrivacy"),
          href: marketingPrivacyUrl(locale),
          testId: "footer-privacy",
        },
        { label: t("footer.linkPrivacyPolicy"), href: marketingPrivacyPolicyUrl(locale) },
        { label: t("footer.linkTerms"), href: marketingTermsUrl(locale), testId: "footer-terms" },
      ],
    },
  ];

  return (
    <footer role="contentinfo" className="mt-16 bg-[#0E0E22] text-white">
      <div className="mx-auto grid w-full max-w-6xl gap-12 px-[clamp(1.25rem,0.5rem+3vw,2rem)] py-16 md:grid-cols-[minmax(0,1.2fr)_minmax(0,2fr)] md:gap-8">
        <div>
          <p className="font-display text-xl font-bold">Nixus</p>
          <p className="mt-4 max-w-[17rem] text-[0.95rem] leading-relaxed text-white/70">
            {t("footer.tagline")}
          </p>
        </div>
        <nav
          aria-label={t("footer.navAria")}
          className="grid grid-cols-2 gap-10 sm:grid-cols-4 sm:gap-6"
        >
          {columns.map((column) => (
            <div key={column.heading}>
              <h2 className="font-display text-base font-bold text-white">{column.heading}</h2>
              <ul role="list" className="mt-4 space-y-0 lg:space-y-3">
                {column.links.map((link) => (
                  <li key={link.href} className="flex">
                    <a
                      href={link.href}
                      data-testid={link.testId}
                      className={LINK_CLASS}
                      {...(link.external ? { rel: "noopener noreferrer" } : {})}
                    >
                      {link.label}
                    </a>
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </nav>
      </div>
    </footer>
  );
}

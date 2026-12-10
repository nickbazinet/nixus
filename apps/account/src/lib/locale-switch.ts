import type { Locale } from "./i18n";

const FR_ROUTE_PREFIX = /^\/fr(?=\/|$)/;

/**
 * The same page in the other language, for the header's language switcher.
 *
 * `/` is English and anything under `/fr` is French, so switching is adding or
 * removing that prefix. A path already in the target language is returned as is.
 */
export function switchLocalePath(pathname: string, target: Locale): string {
  const bare = pathname.replace(FR_ROUTE_PREFIX, "");
  if (target === "en") return bare === "" ? "/" : bare;
  return bare === "" || bare === "/" ? "/fr" : `/fr${bare}`;
}

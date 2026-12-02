/**
 * Dates on the household surfaces: an invitation's expiry, a creation day, a joining day.
 *
 * Month-and-day in the app's locale and never a raw RFC 3339 string: every one of these is read
 * as "when do I have to act", and the year is noise for a seven-day window. An unparseable value
 * answers the empty string so a surface renders a row with no date rather than "Invalid Date".
 */
export function formatHouseholdDate(value: string, locale: string): string {
  const parsed = new Date(value);
  if (Number.isNaN(parsed.getTime())) return "";

  return new Intl.DateTimeFormat(locale, {
    month: "short",
    day: "numeric",
  }).format(parsed);
}

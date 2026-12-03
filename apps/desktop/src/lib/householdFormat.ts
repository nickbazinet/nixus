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

/** The longest a profile label may be (`datasets::MAX_DATASET_LABEL_CHARS`). */
const MAX_PROFILE_LABEL_CHARS = 80;

/**
 * The name the private copy of a household will carry — a mirror of `lifecycle::copy_label`.
 *
 * Mirrored rather than fetched so the leave dialog can state the exact profile name the conversion
 * is about to create (mockup `19-leave`'s first fact) without a round trip, and the truncation
 * rule is the Rust one: when the join does not fit, the NAME gives way and the date survives,
 * because the date is what makes the copy identifiable a year later.
 */
export function householdCopyLabel(householdName: string, date: string): string {
  const suffix = ` — copy, ${date}`;
  const proposed = `${householdName.trim()}${suffix}`;
  if ([...proposed].length <= MAX_PROFILE_LABEL_CHARS) return proposed;

  const room = MAX_PROFILE_LABEL_CHARS - [...suffix].length;
  const trimmed = [...householdName.trim()].slice(0, room).join("").trimEnd();

  return `${trimmed}${suffix}`;
}

/**
 * Today as `YYYY-MM-DD` in the member's own time zone, which is the day `lifecycle::today_local`
 * names the copy after. Never UTC: a member leaving at 20:00 in Montreal would otherwise be shown
 * tomorrow's date.
 */
export function localIsoDate(now: Date = new Date()): string {
  const month = `${now.getMonth() + 1}`.padStart(2, "0");
  const day = `${now.getDate()}`.padStart(2, "0");

  return `${now.getFullYear()}-${month}-${day}`;
}

/**
 * FR-14's cue, as a string: "Updated 2 hours ago by Émilie", or "by you".
 *
 * WHY the timestamp is parsed as UTC explicitly. `sync_field_state.updated_at` is SQLite's
 * `datetime('now')`, which is `YYYY-MM-DD HH:MM:SS` in UTC with no offset marker — and
 * `new Date("2026-12-02 14:03:00")` reads that as LOCAL time. At an hour's granularity that is not
 * a rounding difference: a change made ten minutes ago would read as "5 hours ago" in Montréal.
 *
 * WHY relative and not a clock time. The cue answers "is this current?", and a member reading
 * their partner's edit cares how long ago it was, not at what minute.
 */
export function relativeChangeAge(
  changedAt: string,
  locale: string,
  now: number = Date.now()
): string | null {
  const parsed = parseSqliteUtc(changedAt);
  if (parsed === null) return null;

  const relative = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  const seconds = Math.max(0, Math.floor((now - parsed) / 1000));

  if (seconds < 60) return relative.format(0, "minute");
  if (seconds < 3600) return relative.format(-Math.floor(seconds / 60), "minute");
  if (seconds < 86_400) return relative.format(-Math.floor(seconds / 3600), "hour");
  const days = Math.floor(seconds / 86_400);
  if (days < 14) return relative.format(-days, "day");
  if (days < 60) return relative.format(-Math.round(days / 7), "week");

  return relative.format(-Math.round(days / 30), "month");
}

/**
 * `null` for anything that is not a timestamp this app wrote, so a surface renders the row with no
 * cue rather than "Invalid Date".
 */
function parseSqliteUtc(value: string): number | null {
  const trimmed = value.trim();
  if (trimmed === "") return null;

  // Already carries an offset or a zone: trust it. Otherwise it is SQLite's UTC form.
  const normalized = /[zZ]$|[+-]\d{2}:?\d{2}$/.test(trimmed)
    ? trimmed.replace(" ", "T")
    : `${trimmed.replace(" ", "T")}Z`;

  const parsed = Date.parse(normalized);

  return Number.isNaN(parsed) ? null : parsed;
}

/**
 * Short label for the server zone a fixed-time schedule runs in. With a run time it names
 * that instant's offset (PST/PDT); without one it uses the generic name (PT).
 */
export function scheduleTimeZoneLabel(
  timeZone: string | undefined,
  runAt?: string | null,
  locale = "en-US",
): string | undefined {
  if (timeZone === undefined) return undefined;
  if (timeZone === "Etc/UTC" || timeZone === "UTC" || timeZone === "GMT") return "UTC";
  try {
    return new Intl.DateTimeFormat(locale, {
      timeZone,
      timeZoneName: runAt ? "short" : "shortGeneric",
    })
      .formatToParts(runAt ? utcEpochMillis(runAt) : undefined)
      .find((part) => part.type === "timeZoneName")?.value;
  } catch {
    return undefined;
  }
}

// What effect's DateTime.makeUnsafe did here before the move: a string without a zone is read as UTC, and an
// invalid one throws (the caller turns that into no label).
function utcEpochMillis(value: string): number {
  const hasZone = /Z|GMT|[+-]\d{2}$|[+-]\d{2}:?\d{2}$|\]$/.test(value) || /z$|gmt$/i.test(value);
  const millis = new Date(hasZone ? value : `${value}Z`).getTime();
  if (Number.isNaN(millis)) throw new RangeError("Invalid date");
  return millis;
}

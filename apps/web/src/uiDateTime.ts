import type { TimestampFormat } from "@goat2/contracts/settings";
import { getClientSettings } from "./hooks/useSettings";
import type { WebLocale } from "./i18n/index.ts";
import { resolveHour12, uiTimeLocale } from "./timestampFormat.ts";

/** Pass both UI locale and time format so memoized labels update when either changes. */
export function uiDateTimeFormat(
  options: Intl.DateTimeFormatOptions,
  locale?: WebLocale,
  timestampFormat: TimestampFormat = getClientSettings().timestampFormat,
): Intl.DateTimeFormat {
  const showsTime = options.hour !== undefined || options.timeStyle !== undefined;
  return new Intl.DateTimeFormat(uiTimeLocale(locale), {
    ...options,
    ...(showsTime ? { hour12: resolveHour12(timestampFormat) } : {}),
  });
}

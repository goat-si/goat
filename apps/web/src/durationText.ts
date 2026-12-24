import { webT, type WebLocale, type WebTranslationKey } from "./i18n/index.ts";

const UNIT_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  ms: "time.unit.ms",
  s: "time.unit.s",
  m: "time.unit.m",
  h: "time.unit.h",
  d: "time.unit.d",
};
const DURATION_PART = /(\d+(?:\.\d+)?) ?(ms|[smhd])(?![A-Za-z])/gu;

/**
 * A compact duration ("12m 0s", "4.9s", "350 ms") with its units in the interface language. The clients share the
 * functions that round and split a duration, so this renames only the units; English comes back unchanged.
 */
export function localizeDurationText(text: string, locale?: WebLocale): string {
  if (webT("time.unit.m", { count: "" }, locale) === "m") return text;
  return text.replace(DURATION_PART, (part, count: string, unit: string) => {
    const key = UNIT_KEYS[unit];
    return key === undefined ? part : webT(key, { count }, locale);
  });
}

import { webT, type WebLocale, type WebTranslationKey } from "./i18n/index.ts";

const UNIT_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  ms: "time.unit.ms",
  s: "time.unit.s",
  m: "time.unit.m",
  h: "time.unit.h",
  d: "time.unit.d",
};
const DURATION_PART = /(\d+(?:\.\d+)?) ?(ms|[smhd])(?![A-Za-z])/gu;

/** Localize only the units so rounding and splitting stay consistent across clients. */
export function localizeDurationText(text: string, locale?: WebLocale): string {
  if (webT("time.unit.m", { count: "" }, locale) === "m") return text;
  return text.replace(DURATION_PART, (part, count: string, unit: string) => {
    const key = UNIT_KEYS[unit];
    return key === undefined ? part : webT(key, { count }, locale);
  });
}

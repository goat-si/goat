import { webT, type WebLocale, type WebTranslationKey } from "./i18n/index.ts";

/** The names the engines give a usage window (crates/goat2-engine-*, usage*.rs) and @goat2/shared CURSOR_USAGE_WINDOWS. */
const WINDOW_KEYS: ReadonlyMap<string, WebTranslationKey> = new Map([
  ["Session", "providers.usageWindow.session"],
  ["5-hour", "providers.usageWindow.fiveHour"],
  ["5h", "providers.usageWindow.fiveHour"],
  ["Weekly", "providers.usageWindow.weekly"],
  ["Monthly", "providers.usageWindow.monthly"],
  ["Monthly spend", "providers.usageWindow.monthlySpend"],
  ["Monthly credit limit", "providers.usageWindow.monthlyCredits"],
  ["Overall", "providers.usageWindow.overall"],
  ["Cursor Models", "providers.usageWindow.cursorModels"],
  ["Other Models", "providers.usageWindow.otherModels"],
]);

/**
 * A usage window's label in the interface language. The host sends finished English, also joined with a model or plan name
 * ("Gemini Models · Weekly"), so each known part is translated and every other part stays as the host sent it.
 */
export function localizeUsageWindowLabel(label: string, locale: WebLocale): string {
  if (locale === "en") return label;
  return label.split(" · ").map((part) => {
    const key = WINDOW_KEYS.get(part);
    return key === undefined ? part : webT(key, undefined, locale);
  }).join(" · ");
}

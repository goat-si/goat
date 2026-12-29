import { webT, type WebLocale, type WebTranslationKey } from "./i18n/index.ts";

const WINDOW_KEYS: ReadonlyMap<string, WebTranslationKey> = new Map([
  ["Session", "providers.usageWindow.session"],
  ["5-hour", "providers.usageWindow.fiveHour"],
  ["5h", "providers.usageWindow.fiveHour"],
  ["Weekly", "providers.usageWindow.weekly"],
  ["Monthly", "providers.usageWindow.monthly"],
  ["Monthly spend", "providers.usageWindow.monthlySpend"],
  ["Monthly credit limit", "providers.usageWindow.monthlyCredits"],
  ["Overall", "providers.usageWindow.overall"],
  ["Other Models", "providers.usageWindow.otherModels"],
]);

/** The host mixes English window labels with model and plan names, so translate only recognized parts. */
export function localizeUsageWindowLabel(label: string, locale: WebLocale): string {
  if (locale === "en") return label;
  return label.split(" · ").map((part) => {
    const key = WINDOW_KEYS.get(part);
    return key === undefined ? part : webT(key, undefined, locale);
  }).join(" · ");
}

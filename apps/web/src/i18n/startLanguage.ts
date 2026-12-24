// The language of the first frame. The lifted texts (runtime.ts) and GOAT 2's catalog (index.ts) of a language other than
// English are chunks of their own, so main.tsx waits for both, as it does for the start route's chunk: the first frame a
// person sees is already in their language. English is in the bundle and waits for nothing.
import { resolveLocale } from "@goat2/client/locales";
import { getClientSettings } from "../hooks/useSettings";
import { startWebLanguage } from "../i18n.tsx";
import { loadWebLocale, normalizeWebLocale } from "./index.ts";
import { DEFAULT_LOCALE, SUPPORTED_LOCALES } from "./locales";
import { whenLocaleReady } from "./runtime";

/** Loads the language the first frame shows; null when that is English. A failed load leaves English and retries later. */
export function preloadStartLanguage(): Promise<void> | null {
  const locale = resolveLocale(getClientSettings().language, navigator.languages, SUPPORTED_LOCALES, DEFAULT_LOCALE);
  if (locale === DEFAULT_LOCALE) return null;
  startWebLanguage();
  return Promise.all([whenLocaleReady(), loadWebLocale(normalizeWebLocale(locale))]).then(() => undefined);
}

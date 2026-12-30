// Entry modules emit fixed English messages to avoid loading lazy catalogs at startup.
// Other locales load fixedMessageReader to translate them on display.
import { englishReaders } from "../i18n/englishReaders.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { getWebLocale, type WebLocale } from "../i18n/index.ts";
import { registerSettingsTextLocalizer } from "./settingsTextLocalizer.ts";

/** One of the fixed messages, or a known host message, in the interface language. Other text comes back as it is. */
export function localizeFixedMessage(message: string, locale: WebLocale = getWebLocale()): string {
  const readers = locale === "en" ? null : englishReaders();
  return readers === null ? localizeHostError(message, locale) : readers.fixedMessage(message, locale);
}

registerSettingsTextLocalizer(localizeFixedMessage);

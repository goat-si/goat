// The fixed English messages of modules that load with the entry (scopedHostSettings.ts, keybindingsStore.ts,
// remoteMcpClient.ts, media-gen/api.ts, ...) and of the theme importers, in the interface language. Those modules keep
// English, because no lazy catalog group loads with the entry, and the lazy screens translate it where they show it, as
// i18n/hostErrors.ts does. The list of messages (fixedMessageReader.ts) loads with another language.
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

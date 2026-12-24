// Bridge from the host settings feed, which loads with the entry, to the settings translations, which load with the
// settings screens (fixedMessages.ts registers them). Until then a message stays as the feed wrote it.
import type { WebLocale } from "../i18n/index.ts";

export type SettingsTextLocalizer = (message: string, locale?: WebLocale) => string;

let registered: SettingsTextLocalizer | null = null;

export function registerSettingsTextLocalizer(localizer: SettingsTextLocalizer | null): void {
  registered = localizer;
}

export function localizeSettingsText(message: string, locale?: WebLocale): string {
  return registered?.(message, locale) ?? message;
}

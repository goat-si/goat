// Seam (lane P5-U): replaces v1 apps/web/src/i18n/I18nProvider.tsx @916b5ccc1b2 for the lifted calendar (ui/calendar.tsx),
// which only reads the formatting locale. useFormattingLocale is v1's (I18nProvider.tsx:8-10) over GOAT 2's fixed
// English runtime seam; GOAT 2 mounts no GTProvider switcher, so v1's I18nProvider component is not carried.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useSyncExternalStore } from "react";

import { getI18nSnapshot, subscribeI18n } from "./runtime";

export function useFormattingLocale(): string | undefined {
  return useSyncExternalStore(subscribeI18n, getI18nSnapshot).locale;
}

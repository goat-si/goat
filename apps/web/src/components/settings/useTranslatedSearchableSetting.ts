// Seam for v1 apps/web/src/components/settings/useTranslatedSearchableSetting.ts (goat 916b5ccc1b2): as v1, the row title
// comes back in the active language (registry titles are msg() strings; plain ones pass through unchanged).
import { useMessages } from "gt-react";

import { searchableSetting, type SettingsSearchItemId } from "./settingsSearch";

/** Row anchor props with the registry title in the active language. */
export function useTranslatedSearchableSetting() {
  const m = useMessages();
  return (id: SettingsSearchItemId) => {
    const setting = searchableSetting(id);
    return { ...setting, title: m(setting.title) };
  };
}

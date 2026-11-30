// Seam for v1 apps/web/src/components/settings/useAvailableSettingsSearchItems.ts (goat 916b5ccc1b2):
// Lists all live GOAT 2 settings pages for CommandPalette settings search (G20).
import type { SettingsScopeSearch } from '../../../components/settings/settingsScope';
import { LIVE_SETTINGS_SEARCH_ITEMS } from './settingsSearch';
export function useAvailableSettingsSearchItems(_scopeSearch: SettingsScopeSearch = {}) {
  return LIVE_SETTINGS_SEARCH_ITEMS;
}

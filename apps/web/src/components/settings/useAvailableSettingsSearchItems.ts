import type { SettingsScopeSearch } from './settingsScope';
import { LIVE_SETTINGS_SEARCH_ITEMS } from './settingsSearch';
export function useAvailableSettingsSearchItems(_scopeSearch: SettingsScopeSearch = {}) {
  return LIVE_SETTINGS_SEARCH_ITEMS;
}

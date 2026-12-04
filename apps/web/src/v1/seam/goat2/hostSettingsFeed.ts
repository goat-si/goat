// Shared HostClient.watchSettings + machine-scoped remote settings feed state machine for GOAT 2 settings hooks
// (generalSettingsHost.ts, storageSettingsHost.ts, WorktreeSettingsSection.tsx, skillsMcpHost.ts).
export {
  initialStatusForClient,
  useScopedHostSettingsFeed as useHostSettingsFeed,
  type HostSettingsUpdatePatch,
  type ScopedHostSettingsFeedState as HostSettingsFeedState,
  type ScopedHostSettingsSaveOutcome,
  type ScopedSettingsFeedStatus as HostSettingsFeedStatus,
  type UseScopedHostSettingsFeedOptions as UseHostSettingsFeedOptions,
} from "../../../settings/scopedHostSettings.ts";

// Settings route surfaces: lifted v1 settings primitives, worktree cleanup preview, fleet update
// action, and device pairing QR code. Only Settings pages import this seam, keeping settingsLayout,
// settingsScope, settingsNavIcons, worktreeCleanup, and qr-code out of the first-frame bots and
// threads route bundles (surfaces.ts).
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import type * as Api from "./surfaces.types.ts";
export type { GeneralClientSettings, ProviderUpdatesActionProps } from "./surfaces.types.ts";
import { ProviderUpdatesAction as ProviderUpdatesActionComp } from "./components/ProviderUpdatesAction.tsx";
import { QRCodeSvg } from "./components/ui/qr-code";
import {
  DEFAULT_GENERAL_CLIENT_SETTINGS as GENERAL_CLIENT_DEFAULTS,
  isValidBrowserSearchUrlTemplate as isValidBrowserSearchUrlTemplateFn,
  scrollToSettingsTarget as scrollToSettingsTargetFn,
  updateGeneralClientSettings as updateGeneralClientSettingsFn,
  useGeneralClientSettings as useGeneralClientSettingsFn,
  useV1DiffHideTestFiles as useV1DiffHideTestFilesFn,
  V1SettingResetButton as SettingsResetButtonComp,
  V1SettingsButton as SettingsButtonComp,
  V1SettingsInput as SettingsInputComp,
  V1SettingsRow as SettingsRowComp,
  V1SettingsSection as SettingsSectionComp,
  V1SettingsSelect as SettingsSelectComp,
  V1SettingsSwitch as SettingsSwitchComp,
} from "./generalSettingsBridge.tsx";
import { useClientSettings } from "./hooks/useSettings.ts";

export { Goat2WorktreeCleanupPreviewPanel as V1WorktreeCleanupPreviewPanel } from "./worktreeCleanup.tsx";
export const ProviderUpdatesAction: typeof Api.ProviderUpdatesAction = ProviderUpdatesActionComp;
export const V1QRCodeSvg: typeof Api.V1QRCodeSvg = QRCodeSvg;
export const DEFAULT_GENERAL_CLIENT_SETTINGS: typeof Api.DEFAULT_GENERAL_CLIENT_SETTINGS = {
  ...GENERAL_CLIENT_DEFAULTS,
  projectsSidebarEnabled: DEFAULT_CLIENT_SETTINGS.projectsSidebarEnabled,
};
export const useGeneralClientSettings: typeof Api.useGeneralClientSettings = () => {
  const settings = useGeneralClientSettingsFn();
  const projectsSidebarEnabled = useClientSettings((value) => value.projectsSidebarEnabled);
  return { ...settings, projectsSidebarEnabled };
};
export const updateGeneralClientSettings: typeof Api.updateGeneralClientSettings = updateGeneralClientSettingsFn;
export const useV1DiffHideTestFiles: typeof Api.useV1DiffHideTestFiles = useV1DiffHideTestFilesFn;
export const isValidBrowserSearchUrlTemplate: typeof Api.isValidBrowserSearchUrlTemplate = isValidBrowserSearchUrlTemplateFn;
export const scrollToSettingsTarget: typeof Api.scrollToSettingsTarget = scrollToSettingsTargetFn;
export const V1SettingsSection: typeof Api.V1SettingsSection = SettingsSectionComp;
export const V1SettingsRow: typeof Api.V1SettingsRow = SettingsRowComp;
export const V1SettingResetButton: typeof Api.V1SettingResetButton = SettingsResetButtonComp;
export const V1SettingsSwitch: typeof Api.V1SettingsSwitch = SettingsSwitchComp;
export const V1SettingsSelect: typeof Api.V1SettingsSelect = SettingsSelectComp;
export const V1SettingsInput: typeof Api.V1SettingsInput = SettingsInputComp;
export const V1SettingsButton: typeof Api.V1SettingsButton = SettingsButtonComp;

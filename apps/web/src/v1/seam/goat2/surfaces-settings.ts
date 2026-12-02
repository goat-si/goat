// @v1/surfaces/settings: lazy subpath for lifted v1 settings screens and form primitives, typed against
// surfaces-settings.types.ts and checked by tsconfig.v1.json.
import type * as Api from "./surfaces-settings.types.ts";
import { toastManager } from "../../components/ui/toast";
import { projectGroupTitleNeedsUpdate } from "../../components/settings/ProjectSettingsPanel.logic";
import { QRCodeSvg } from "../../components/ui/qr-code";
import { AppearanceSettingsScreen as AppearanceScreen } from "./AppearanceSettingsScreen";
import { DeveloperSettingsScreen as DeveloperScreen } from "./DeveloperSettingsScreen";
import { ShortcutsSettingsScreen as ShortcutsScreen } from "./ShortcutsSettingsScreen";
import { GeneralSettingsScreen as GeneralScreen } from "./GeneralSettingsScreen";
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
import { SkillsMcpSettingsScreen as SkillsMcpScreen } from "./SkillsMcpSettingsScreen";
import { StorageSettingsScreen as StorageScreen } from "./StorageSettingsScreen";
import { NotificationSettingsScreen as NotificationScreen } from "./NotificationSettingsScreen.tsx";
import { AboutSettingsScreen as AboutScreen } from "./AboutSettingsScreen.tsx";
import { Goat2WorktreeCleanupPreviewPanel as WorktreeCleanupPreviewPanel } from "./worktreeCleanup";
import { V1WorktreeSettingsSection as WorktreeSettingsSection } from "./WorktreeSettingsSection";
import { V1DiskUsageSection as DiskUsageSection } from "./DiskUsageSection";
import { V1WorktreeTableSection as WorktreeTableSection } from "./WorktreeTableSection";

export const projectTitleNeedsUpdate: typeof Api.projectTitleNeedsUpdate = (title, custom, next, edited) =>
  projectGroupTitleNeedsUpdate([{ title, hasCustomTitle: custom }], next, edited);
export const projectSettingsToast: typeof Api.projectSettingsToast = (type, title, description) => {
  toastManager.add({ type, title, ...(description ? { description } : {}) });
};
export const AppearanceSettingsScreen: typeof Api.AppearanceSettingsScreen = AppearanceScreen;
export const DeveloperSettingsScreen: typeof Api.DeveloperSettingsScreen = DeveloperScreen;
export const ShortcutsSettingsScreen: typeof Api.ShortcutsSettingsScreen = ShortcutsScreen;
export const DEFAULT_GENERAL_CLIENT_SETTINGS: typeof Api.DEFAULT_GENERAL_CLIENT_SETTINGS = GENERAL_CLIENT_DEFAULTS;
export const useGeneralClientSettings: typeof Api.useGeneralClientSettings = useGeneralClientSettingsFn;
export const updateGeneralClientSettings: typeof Api.updateGeneralClientSettings = updateGeneralClientSettingsFn;
export const useV1DiffHideTestFiles: typeof Api.useV1DiffHideTestFiles = useV1DiffHideTestFilesFn;
export const isValidBrowserSearchUrlTemplate: typeof Api.isValidBrowserSearchUrlTemplate =
  isValidBrowserSearchUrlTemplateFn;
export const scrollToSettingsTarget: typeof Api.scrollToSettingsTarget = scrollToSettingsTargetFn;
export const V1SettingsSection: typeof Api.V1SettingsSection = SettingsSectionComp;
export const V1SettingsRow: typeof Api.V1SettingsRow = SettingsRowComp;
export const V1SettingResetButton: typeof Api.V1SettingResetButton = SettingsResetButtonComp;
export const V1SettingsSwitch: typeof Api.V1SettingsSwitch = SettingsSwitchComp;
export const V1SettingsSelect: typeof Api.V1SettingsSelect = SettingsSelectComp;
export const V1SettingsInput: typeof Api.V1SettingsInput = SettingsInputComp;
export const V1SettingsButton: typeof Api.V1SettingsButton = SettingsButtonComp;
export const GeneralSettingsScreen: typeof Api.GeneralSettingsScreen = GeneralScreen;
export const SkillsMcpSettingsScreen: typeof Api.SkillsMcpSettingsScreen = SkillsMcpScreen;
export const StorageSettingsScreen: typeof Api.StorageSettingsScreen = StorageScreen;
export const NotificationSettingsScreen: typeof Api.NotificationSettingsScreen = NotificationScreen;
export const AboutSettingsScreen: typeof Api.AboutSettingsScreen = AboutScreen;
export const V1WorktreeCleanupPreviewPanel: typeof Api.V1WorktreeCleanupPreviewPanel = WorktreeCleanupPreviewPanel;
export const V1WorktreeSettingsSection: typeof Api.V1WorktreeSettingsSection = WorktreeSettingsSection;
export const V1DiskUsageSection: typeof Api.V1DiskUsageSection = DiskUsageSection;
export const V1WorktreeTableSection: typeof Api.V1WorktreeTableSection = WorktreeTableSection;
export const V1QRCodeSvg: typeof Api.V1QRCodeSvg = QRCodeSvg;

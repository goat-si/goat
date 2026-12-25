// Type-only re-export barrel for preload.cts (stripped completely by stripTypeScriptTypes).
export type { DesktopRendererDeepLink } from "./app/deepLinks.ts";
export type { StageModeTilingPreset, StageModeTilingState } from "./window/stageModeTiling.ts";
export type { PowerSaveBlockMode } from "./app/DesktopPowerGuard.ts";
export type {
  AvailableEditorsSnapshot,
  OpenInEditorInput,
} from "./shell/externalLauncher.ts";
export type {
  DesktopPreviewAnnotationCapturedEvent,
  DesktopPreviewAnnotationStartOptions,
  DesktopPreviewAnnotationThemeMode,
  DesktopPreviewBridge,
  DesktopPreviewClearDataInput,
  DesktopPreviewDownloadRecord,
  DesktopPreviewFindInput,
  DesktopPreviewFindResult,
  DesktopPreviewOpenLinkEvent,
  DesktopPreviewPermissionRequest,
  DesktopPreviewPermissionResponseDecision,
  DesktopPreviewPermissionSettledEvent,
  DesktopPreviewPickStateEvent,
  DesktopPreviewPromptRequest,
  DesktopPreviewPromptResponse,
  DesktopPreviewPromptSettledEvent,
  DesktopPreviewRecordingInputEvent,
  DesktopPreviewRecordingPrivateEvent,
  DesktopPreviewTabState,
} from "./preview/previewContracts.ts";
export type { UpdateActionResult } from "./updates/DesktopUpdates.ts";
export type { ReadySnooze } from "./updates/readySnooze.ts";
export type { DesktopUpdateChannel } from "./updates/updateChannels.ts";
export type {
  ConfirmUpdateWorkspaceResult,
  DesktopUpdateInstallRequest,
  DesktopUpdateState,
  RestartHostResult,
} from "./updates/updateMachine.ts";
export type {
  DesktopSnapShotEvent,
  DesktopSnapShotSettingsPatch,
  DesktopSnapShotState,
  MacSnapShotIpcResult,
  MacSnapShotOptions,
} from "./snapShot/index.ts";
export type { DesktopPasskeyStateSnapshot } from "./passkeys/types.ts";
export type {
  ThreadPopoutOpenResult,
  ThreadPopoutRef,
  ThreadPopoutRequest,
} from "./window/threadPopoutWindow.ts";
export type {
  StealthClipboardWriteRequest,
  StealthClipboardWriteResult,
} from "./voice/stealthPasteboard.ts";
export type {
  DesktopLoginItemErrorCode,
  DesktopLoginItemState,
  DesktopLoginItemSystemState,
  DesktopLoginItemUnsupportedReason,
} from "./settings/loginItemSettings.ts";

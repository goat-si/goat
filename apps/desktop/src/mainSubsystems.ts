// SB-02 (P4-A2): everything main.ts builds after Electron is ready, loaded from its own chunk so the boot chunk
// (dist/main.js) stays small. main.ts starts import("./mainSubsystems.ts") at its first line and awaits it in whenReady
// before installSubsystems(), the tray, the menu and the first window. Add a module here only when main.ts first needs
// it after ready; what must run before ready (scheme privileges, single-instance lock, app name and paths) stays in main.ts.
export { syncCliShimsAtStartup } from "./cliShim.ts";
export { installDesktopSystemWake } from "./app/DesktopSystemWake.ts";
export { installDesktopTray } from "./tray/DesktopTray.ts";
export { createCuaSafetyBridge } from "./cua/cuaSafetyBridge.ts";
export { withAutoStage } from "./cua/autoStage.ts";
export { DesktopShellEnvironment } from "./shell/DesktopShellEnvironment.ts";
export {
  createExternalLauncher,
  expandHomePath,
  isEditorId,
  validateAbsoluteLocalPath,
  validateTargetPath,
} from "./shell/externalLauncher.ts";
export { classifyMacTccQuitEvent } from "./macTccQuitFilter.ts";
export {
  closeLocalPermissionGuide,
  closePermissionGuide,
  isPermissionGuideOpen,
  ownGuideBundle,
  resolveLocalGuideTarget,
  resolveTrustedGuideTarget,
  showPermissionGuide,
} from "./permissions/showPermissionGuide.ts";
export { packagedGuideAvailable } from "./permissions/guideController.ts";
export { closePermissionGuideIpc, openPermissionGuide, openSystemSettings } from "./permissions/systemSettings.ts";
export { handleDesktopLoginItemGet, handleDesktopLoginItemSet } from "./settings/loginItemIpc.ts";
export { handleChromiumSandboxStatus } from "./app/chromiumSandbox.ts";
export { chromiumSandbox, createChromiumSandboxPageGate } from "./app/chromiumSandboxRuntime.ts";
export { requestComputerUsePermissionPrompt } from "./permissions/requestPermissionPrompt.ts";
export { installAppWindowContextMenu, installGuestContextMenu } from "./window/guestContextMenu.ts";
// The application menu is built after the first window, and a window's DevTools shortcut with the window.
export { attachDevToolsCloseShortcut, configureApplicationMenu } from "./window/DesktopApplicationMenu.ts";
export { idleReclaimEnabled } from "./window/idleMemoryReclaim.ts";
export { createIdleMemoryReclaim } from "./window/idleMemoryReclaimWindow.ts";
export { createBrowserPermissionDockBridge, installBrowserPermissions } from "./preview/BrowserPermissions.ts";
export { createBrowserPromptBridge } from "./preview/BrowserPromptBridge.ts";
export { applyGlobalBrowserUserAgent, installBrowserClientHints } from "./preview/BrowserClientHints.ts";
export { createBrowserSessionManager } from "./preview/BrowserSession.ts";
export { installAppWindowPermissions } from "./security/appWindowPermissionsPolicy.ts";
export { createAuthFlowActivationTracker, evaluateAuthCallbackGate } from "./app/oauthCallbackGate.ts";
export { isVerifiedOAuthStartUrl } from "./app/oauthStartUrl.ts";
export { createDocViewerIsolation, installDocViewerIpc } from "./security/docViewerIsolation.ts";
export {
  AGENT_DOWNLOADS_DIR_NAME,
  createBrowserDownloadManager,
  resolveAgentDownloadsDir,
} from "./preview/Downloads.ts";
export { installPreviewEventForwarding, installPreviewIpc } from "./preview/ipc.ts";
export { createLocalPreviewProtocol } from "./preview/LocalPreviewProtocol.ts";
export { createPreviewManager } from "./preview/Manager.ts";
export { connectRelayWebSocket, createScreenRelay } from "./screen/ScreenRelay.ts";
export { createDesktopUpdaterBackend } from "./updates/desktopUpdateBackend.ts";
export { createUpdateQuitLimit } from "./updates/updateQuitLimit.ts";
export { openWindowDate, readUpdateWindow } from "./updates/updateWindow.ts";
export { createUpdateFetch } from "./updates/updateFetch.ts";
export { createHostRunningWorkAdapter } from "./updates/HostRunningWorkPort.ts";
export { checkForUpdatesFromMenu } from "./updates/menuUpdateCheck.ts";
export {
  installMacSnapShotIpc,
  normalizeScreenRecordingAccessStatus,
  readMacActiveWindowContext,
} from "./snapShot/index.ts";
export { installDesktopPasskeyIpc } from "./passkeys/DesktopPasskeyIpc.ts";
export { MacPasskeyExecutor } from "./passkeys/MacPasskeyExecutor.ts";
export { PasskeyBridgeServer } from "./passkeys/PasskeyBridgeServer.ts";
// Served only through the installed tray and by renderer IPC (no window exists before install): kept out of the boot chunk.
export { handleTrayStopComputerUse, resolveHostEmergencyStopTarget, stopComputerUseOnHost } from "./tray/stopComputerUse.ts";
export { parseTrayMenuPayload } from "./tray/trayMenuPayload.ts";
export { executeFileDrag, FALLBACK_DRAG_ICON_DATA_URL } from "./shell/fileDrag.ts";
// P15: thread popout windows open only on a renderer's request.
export { attachMainWindowNavigation, isAllowedDesktopSubframeUrl } from "./window/subframeNavigationPolicy.ts";
export { installThreadPopouts } from "./window/threadPopouts.ts";
export { parsePopoutDock, parseThreadPopoutRef, parseThreadPopoutRequest, threadOpenKey } from "./window/threadPopoutWindow.ts";
export { createStageModeTilingController, parseStageModeTilingRequest } from "./window/stageModeTiling.ts";
export { createAgentTabHost } from "./window/agentTabHost.ts";
export { isRetryableDevelopmentRendererLoadFailure } from "./window/rendererLoadPolicy.ts";
export {
  buildEarlyDesktopSubsystems,
  buildLateDesktopSubsystems,
  type DesktopSubsystemInstallDeps,
} from "./mainSubsystemInstall.ts";
export { createMainMessagePortRpc } from "./rpc/mainMessagePortRpc.ts";
export { createMainIdleHeapReclaim, mainIdleHeapReclaimEnabled } from "./runtime/idleHeapReclaim.ts";
export { createLowMemoryWatchdog, lowMemoryWatchdogEnabled } from "./runtime/lowMemoryWatchdog.ts";
export {
  classifyCrashText,
  classifyProcessExit,
  crashCategoryOf,
  createDesktopCrashRecorder,
} from "./runtime/crashClassifier.ts";
export { createDesktopMemtrace, desktopMemtraceEnabled } from "./runtime/memtrace.ts";

/** Native UI copy. English stays available before the renderer sends its selected catalog. */
export const DESKTOP_TEXT_EN = {
  file: "File", edit: "Edit", view: "View", speech: "Speech",
  about: "About {name}", hide: "Hide {name}", quitNamed: "Quit {name}",
  checkUpdates: "Check for Updates…", startHost: "Start Host", restartHost: "Restart GOAT Host…",
  closeDevTools: "Close Developer Tools", closeWindow: "Close Window", reload: "Reload",
  forceReload: "Force Reload", toggleDevTools: "Toggle Developer Tools", actualSize: "Actual Size",
  zoomIn: "Zoom In", zoomOut: "Zoom Out", noSuggestions: "No suggestions", copyLink: "Copy Link",
  copyEmail: "Copy Email Address", copyImage: "Copy Image",
  trayUntitledThread: "Untitled thread", trayUntitledBot: "Untitled bot", trayMainBot: "Main bot",
  trayPinned: "Pinned", trayStopComputerUseOne: "Stop all computer use ({count})", trayStopComputerUseOther: "Stop all computer use ({count})", trayNeedsYouOne: "Needs you {count}", trayNeedsYouOther: "Needs you {count}",
  trayBots: "Bots", trayRecentThreads: "Recent threads", trayMore: "More", trayOpen: "Open",
  trayNewThread: "New Thread", trayQuit: "Quit", trayRunningOne: "{name} · {count} running", trayRunningOther: "{name} · {count} running",
  quitCountOne: "{count} thread running on this Mac will stop", quitCountOther: "{count} threads running on this Mac will stop",
  quitDetail: "Keep GOAT 2 running in the background to let them finish, or quit and stop them.",
  quitUnknown: "Work running on this Mac may stop",
  quitUnknownDetail: "GOAT 2 could not check whether threads are running. Keep it running in the background, or quit and stop it.",
  quitKeep: "Keep Running in Background", quitStop: "Quit and Stop", cancel: "Cancel",
  updateUnavailable: "Updates unavailable", updateUnavailableMessage: "Automatic updates are not available right now.",
  updateChecking: "Checking for updates", updateAlreadyChecking: "{name} is already checking for updates.",
  updateUpToDate: "You're up to date!", updateNewest: "{name} {version} is currently the newest version available.",
  updateAvailable: "Update available", updateAvailableVersion: "{name} {version} is available.",
  updateAvailableGeneric: "A new version of {name} is available.", updateRunningVersion: "You're running {name} {version}.",
  updateDownloading: "Update downloading", updateDownloadingVersion: "{name} {version} is already downloading.",
  updateDownloadingGeneric: "A new version of {name} is already downloading.", updateReady: "Update ready",
  updateReadyVersion: "{name} {version} is ready to install.", updateReadyGeneric: "A new version of {name} is ready to install.",
  updateRestartWarning: "{name} will restart to install it. Any running tasks will be interrupted.",
  updateInstallFailed: "Update installation failed", updateInstallFailedMessage: "Could not install the update.",
  updateTryLater: "Please try again later.", updateCheckFailed: "Update check failed",
  updateCheckFailedMessage: "Could not check for updates.", updateUnknownError: "An unknown error occurred. Please try again later.",
  ok: "OK", download: "Download", later: "Later", restart: "Restart",
  hostCannotRestart: "GOAT can't restart this host",
  hostCannotRestartDetail: "GOAT 2 attached to a host that was already running, and {reason} Only a host this app started, with no run in flight, is restarted from here. Stop it with: goat2-host stop --data-dir '{path}' (or where it was started), and GOAT starts its own.",
  hostRestartQueued: "The host restarts after the current runs finish",
  hostKeepWaiting: "Keep Waiting",
  hostCancelRestart: "Cancel Restart",
  hostBusyOne: "{count} thread is running on this host",
  hostBusyOther: "{count} threads are running on this host",
  hostRestartBusyDetail: "Restarting now would end that work. GOAT can restart the host as soon as the current runs finish.",
  hostRestartAfter: "Restart After They Finish",
  hostRestartPrompt: "Restart the host?",
  hostRestartDetail: "Work that is running ends, as when the app quits.",
  hostRestartButton: "Restart Host",
  installUpdatePrompt: "Install desktop update?",
  installUpdateDetail: "Work is still running on this machine. Restarting now will stop it, or GOAT can install automatically once running work finishes.",
  restartNow: "Restart now",
  installAfterWork: "Install when work finishes",
  backgroundFailure: "GOAT 2 could not keep running in the background",
  backgroundFailureDetail: "Nothing was stopped. Quit again to stop the work, or keep the app open.",
  residencyNotice: "GOAT is still running in the menu bar · Change in Settings",
  residencyQuitOne: "1 run will stop",
  residencyQuitOther: "{count} runs will stop",
  residencyQuitUnknown: "Active runs may stop",
  residencyKeep: "Keep running in background",
  residencyQuit: "Quit",
  shortcutString: "Shortcut must be a string.",
  shortcutControls: "Shortcut must not contain control characters.",
  shortcutEmpty: "Shortcut cannot be empty.",
  shortcutMaximum: "Shortcut must be at most {count} characters.",
  shortcutEmptySegment: "Shortcut contains an empty key segment.",
  shortcutDuplicate: "Duplicate modifier in shortcut: {modifier}.",
  shortcutUnsupported: "Unsupported shortcut key: {key}.",
  shortcutEscape: "Escape is reserved for stopping Computer Use and cannot be used as a SnapShot shortcut.",
  shortcutSingleKey: "Shortcut must contain exactly one non-modifier key.",
  shortcutMissingKey: "Shortcut must include a key in addition to modifiers.",
  shortcutMissingModifier: "Shortcut must include at least one modifier key.",
  shortcutTypingConflict: "Shortcut \"{shortcut}\" conflicts with normal typing. Add Command, Control, or Alt.",
  shortcutSystemCommand: "Shortcut \"{shortcut}\" is reserved for standard system or app commands.",
  shortcutReserved: "Shortcut \"{shortcut}\" is reserved by the operating system.",
  shortcutLogout: "Shortcut \"{shortcut}\" is reserved by macOS for logging out.",
  shortcutLock: "Shortcut \"{shortcut}\" is reserved by macOS for locking the screen.",
  shortcutScreenshot: "Shortcut \"{shortcut}\" conflicts with macOS built-in screenshot shortcuts.",
  snapshotPatchObject: "SnapShot settings patch must be an object.",
  snapshotUnexpectedSetting: "Unexpected SnapShot setting: {key}.",
  snapshotEnabledBoolean: "enabled must be a boolean.",
  snapshotAccessibilityBoolean: "includeAccessibility must be a boolean.",
  snapshotSoundBoolean: "playSound must be a boolean.",
  snapshotModeInvalid: "defaultMode must be interactive or window.",
  updateArtifactSwap: "Update aborted: detected unexpected bundle or artifact swap before installation.",
  updateBackgroundError: "Desktop updater background operation reported an error. {error}",
  updateRestoreFailed: "Could not restore pending update: {error}",
  updateRefreshFailed: "Could not refresh update: {error}",
  updateConfirmFailed: "Could not confirm the downloaded update. Retry the download.",
  permissionCameraMicrophone: "{origin} wants to use your camera and microphone",
  permissionMicrophone: "{origin} wants to use your microphone",
  permissionCamera: "{origin} wants to use your camera",
  permissionBlockedCameraMicrophone: "macOS blocked GOAT from using your camera and microphone",
  permissionBlockedMicrophone: "macOS blocked GOAT from using your microphone",
  permissionBlockedCamera: "macOS blocked GOAT from using your camera",
  permissionBlockedDetail: "Allow GOAT in System Settings › Privacy & Security, then restart GOAT.",
  permissionOpenExternal: "Open this {protocol} link?",
  permissionExternalDetail: "A page in the browser wants to open another application:\n\n{url}",
  permissionLocation: "{origin} wants to know your location",
  permissionClipboard: "{origin} wants to see text and images copied to the clipboard",
  allow: "Allow",
  block: "Block",
  passkeyOversize: "Passkey bridge request exceeded maximum allowed frame size",
  passkeyMalformed: "Malformed JSON request",
  passkeyObject: "Expected JSON object request",
  passkeyProtocol: "Unsupported passkey bridge protocol version",
  passkeyUnauthorized: "Invalid or missing passkey bridge bearer token",
  passkeyRequestId: "Missing requestId",
  passkeyBusy: "Another interactive passkey ceremony is already awaiting user presence",
  hudTitle: "GOAT Computer Use",
  hudControls: "Computer Use Controls",
  hudTarget: "Computer Use",
  hudActive: "Active",
  hudElapsed: "Elapsed time",
  hudPauseAria: "Pause computer use",
  hudResumeAria: "Resume computer use",
  hudPause: "Pause",
  hudResume: "Resume",
  hudTakeOverAria: "Take over target",
  hudTakeOver: "Take over",
  hudStopAria: "Stop computer use",
  hudStop: "Stop",
  permissionAccessibility: "Accessibility",
  permissionScreenRecording: "Screen Recording",
  permissionSetup: "Set up {permission}",
  permissionDrag: "Drag {name} into the list, then turn it on",
  permissionUnanswered: "{name} is not answering. See GOAT for why.",
  permissionClose: "Close permission helper",
  permissionDragAria: "Drag {name} to System Settings, or click to reveal in Finder",
  permissionReveal: "Click to show in Finder",
  trayStopFailed: "Could not stop computer use",
  trayStopFailedDetail: "Could not reach the GOAT host ({reason}). Opening GOAT to retry.",
  rectObject: "rect must be an object with x, y, width, and height",
  rectUnknown: "unexpected rect field: {key}",
  rectDimensions: "rect requires finite x, y and positive width, height rounding to >= 1",
  snapshotOptionsObject: "snapshot options must be an object",
  snapshotOptionUnknown: "unexpected snapshot option: {key}",
  snapshotModeOption: "mode must be one of interactive, window, display, or rect",
  snapshotDisplayIndex: "displayIndex must be a positive safe integer",
  snapshotWindowId: "windowId must be a positive safe integer",
  snapshotShadow: "includeShadow must be a boolean",
  snapshotContext: "includeContext must be a boolean",
  snapshotTimeout: "timeoutMs must be a positive finite number up to {count}",
  snapshotRectRequired: "rect mode requires a valid rect",
  snapshotRendererMode: "renderer snapshot IPC only permits interactive selection or interactive window picker mode",
  snapshotCaptureBusy: "another screen capture is already in progress",
  certTrust: "Trust and Remember",
  certUntrusted: "{host} has an untrusted certificate",
  certIssuedTo: "Issued to: {name}",
  certIssuedBy: "Issued by: {name}",
  certValid: "Valid: {start} – {end}",
  certFingerprint: "Fingerprint: {fingerprint}",
  certWarning: "Trust it only if you know this certificate belongs to the site. Clearing this browser profile's cookies forgets it.",
  certSaveFailed: "Could not trust the certificate for {host}",
  certSaveFailedDetail: "GOAT could not save this approval, so the page stays blocked. Check that the disk is not full and its data folder is writable, then try again.",
  certAuthority: "No trusted authority issued this certificate.",
  certName: "This certificate is not for this address.",
  certDate: "This certificate has expired or is not valid yet.",
  updateCheckReason: "Could not check for updates: {reason}",
  updateAccessDenied: "The installer was denied access. Check the permissions on the app and its folder, or ask an administrator before retrying.",
  updateReadOnly: "The installer encountered a read-only file system. Check that the installation location is writable before retrying.",
  updateDownloadStopped: "Download stopped: {reason}.",
  updateDownloadFailed: "Download failed: {reason}",
  updateChannelMismatch: "Update offer does not match the selected channel.",
  updateFeedNoOffer: "Update feed did not report an available or unavailable update.",
  updateChannelBusy: "Cannot change the desktop update channel while an update {action} action is in progress.",
  hudWaiting: "Waiting for you",
  hudPaused: "Paused",
  hudThinking: "Thinking",
  hudControllingTab: "Controlling tab",
  hudControllingApp: "Controlling app",
  hudBrowser: "Browser",
  hudOperatingTab: "Operating browser tab",
  hudScreenCell: "Running screen cell",
  hudWaitingApproval: "Waiting for approval",
  hudTakeoverComplete: "You took over",
  hudAppActiveOne: "{count} app active",
  hudAppActiveOther: "{count} apps active",
  shortcutAlreadyRegistered: "Shortcut is already registered by another feature or application.",
  shortcutRegistrationUnavailable: "Could not register shortcut. It may be in use by another application.",
  shortcutRegistrationFailed: "Failed to register shortcut: {error}",
  passkeyMissingPayload: "Missing bridge payload",
  passkeyPayloadVersion: "Unsupported passkey payload version",
  passkeyOperationUnknown: "Unknown passkey bridge operation",
  passkeyCeremonyMissing: "Missing passkey ceremony request",
  passkeyChallengeInvalid: "Invalid challenge",
  passkeyTimeoutInvalid: "Invalid timeoutMs",
  passkeyCredentialIdsInvalid: "Invalid allowCredentialIdsB64url",
  passkeyRegistrationInvalid: "Invalid registration fields",
  passkeyCancelled: "Passkey operation cancelled by user",
  passkeyDisconnected: "Passkey client disconnected",
  passkeyRequestInvalid: "Invalid passkey bridge request",
  passkeyTimedOut: "Passkey ceremony timed out",
  passkeyResponseInvalid: "Native executor returned an invalid response",
  passkeyFailed: "Passkey ceremony failed",
  permissionIconMissing: "The packaged GOAT icon is missing.",
  hostStarting: "host starting",
  hostRestarting: "host restarting",
  hostWaiting: "waiting for this machine's host",
  hostStuck: "old host will not exit",
  hostStopped: "host stopped",
  hostNotRunning: "host not running",
  hostQuitting: "quitting",
  hostQueuedSuffix: "host restarts after the current runs finish",
  hostUpdateNeeded: "host update needed: Restart GOAT Host…",
  hostReasonStopping: "the host is already stopping or restarting.",
  hostReasonNotAttached: "this app is not attached to a host it could replace.",
  hostReasonChanged: "the host changed meanwhile.",
  hostReasonCancelled: "cancelled.",
  hostReasonDetached: "the host refused: it is detached or already stopping.",
  hostReasonStopRefused: "the host did not accept the stop.",
  hostReasonRecord: "its host.json cannot be read, so nothing proves who started it.",
  hostReasonService: "it runs on its own as this machine's background host.",
  hostReasonNoOwner: "it was started without an app owner record (by hand, or by an earlier GOAT 2 build).",
  hostReasonOtherOwner: "another GOAT 2 app started it.",
  hostReasonNoToken: "its host.json gives no token.",
  hostReasonNoGroup: "its process group cannot be proven on this platform.",
  hostReasonProcess: "the process its host.json names is not running as recorded.",
  hostReasonLog: "the data dir's owner log names another server start.",
  hostReasonHealth: "the server on its port does not report the start its records name.",
  hostReasonWorkUnknown: "it did not say whether work is running.",
  hostBlockedNoToken: "host pid {pid} answers but its host.json has no token",
  hostBlockedLegacy: "an older goat2-host (pid {pid}) serves this data dir; quit it to continue",
  hostBlockedHolder: "goat2-host pid {pid} holds this data dir but does not answer as its host.json",
  hostBlockedOther: "another goat2-host holds this data dir",
  updateInstallTranslocated: "GOAT can't update itself while it runs from where it was downloaded. Move GOAT to Applications and reopen it. Servers this app connects to, including this Mac's SSH runtime, still update on their own.",
  updateInstallReadOnly: "GOAT can't update itself from a read-only disk. Move GOAT to Applications and reopen it. Servers this app connects to, including this Mac's SSH runtime, still update on their own.",
  updateInstallNeedsAdmin: "Your account can't write to GOAT or its folder, so installing updates needs an administrator. Servers this app connects to, including this Mac's SSH runtime, still update on their own.",
} as const;
export type DesktopTextId = keyof typeof DESKTOP_TEXT_EN;
export type DesktopTextVars = Readonly<Record<string, string | number>>;
export type DesktopTranslator = (id: DesktopTextId, vars?: DesktopTextVars) => string;
const locales = new Set(["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]);
let current: Partial<Record<DesktopTextId, string>> = {};
let currentLocale = "en";
export type DesktopUiStringsSnapshot = Readonly<Partial<Record<DesktopTextId, string>>>;
const listeners = new Set<(previous: DesktopUiStringsSnapshot) => void>();
export function subscribeDesktopUiStrings(listener: (previous: DesktopUiStringsSnapshot) => void): () => void { listeners.add(listener); return () => listeners.delete(listener); }

/** Reject untrusted renderer data, unknown ids, oversized values and malformed placeholders. */
export function setDesktopUiStrings(value: unknown): boolean {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const data = value as Record<string, unknown>;
  if (typeof data.locale !== "string" || !locales.has(data.locale) || !data.strings || typeof data.strings !== "object" || Array.isArray(data.strings)) return false;
  const next: Partial<Record<DesktopTextId, string>> = {};
  for (const [id, translated] of Object.entries(data.strings)) {
    if (!Object.hasOwn(DESKTOP_TEXT_EN, id) || typeof translated !== "string" || translated.length === 0 || translated.length > 4096) return false;
    const source = DESKTOP_TEXT_EN[id as DesktopTextId];
    const placeholders = (text: string) => [...text.matchAll(/\{([A-Za-z0-9_]+)\}/g)].map((m) => m[1]).sort().join("\0");
    if (placeholders(translated) !== placeholders(source)) return false;
    next[id as DesktopTextId] = translated;
  }
  const previous = current;
  current = next;
  currentLocale = data.locale;
  for (const listener of listeners) listener(previous);
  return true;
}
export function getDesktopLocale(): string { return currentLocale; }
export function desktopText(id: DesktopTextId, vars?: DesktopTextVars): string {
  return (current[id] ?? DESKTOP_TEXT_EN[id]).replace(/\{([A-Za-z0-9_]+)\}/g, (match, key: string) => vars?.[key] === undefined ? match : String(vars[key]));
}

export function localizeHostBlocked(reason: string): string {
  let match = /^host pid (\d+) answers but its host\.json has no token$/.exec(reason);
  if (match) return desktopText("hostBlockedNoToken", { pid: match[1] ?? "" });
  match = /^an older goat2-host \(pid (\d+)\) serves this data dir; quit it to continue$/.exec(reason);
  if (match) return desktopText("hostBlockedLegacy", { pid: match[1] ?? "" });
  match = /^goat2-host pid (\d+) holds this data dir but does not answer as its host\.json$/.exec(reason);
  if (match) return desktopText("hostBlockedHolder", { pid: match[1] ?? "" });
  if (reason === DESKTOP_TEXT_EN.hostBlockedOther) return desktopText("hostBlockedOther");
  return reason;
}

/** Reformat a retained message from its previous template without losing its dynamic diagnostic. */
export function relocalizeDesktopText(value: string, ids: readonly DesktopTextId[], previous: DesktopUiStringsSnapshot): string {
  for (const id of ids) {
    const template = previous[id] ?? DESKTOP_TEXT_EN[id];
    const vars: string[] = [];
    let pattern = "^";
    let cursor = 0;
    for (const match of template.matchAll(/\{([A-Za-z0-9_]+)\}/g)) {
      const index = match.index ?? 0;
      pattern += template.slice(cursor, index).replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      pattern += "([\\s\\S]*?)";
      vars.push(match[1] ?? "");
      cursor = index + match[0].length;
    }
    pattern += template.slice(cursor).replace(/[.*+?^${}()|[\]\\]/g, "\\$&") + "$";
    const found = new RegExp(pattern).exec(value);
    if (!found) continue;
    const values: Record<string, string> = {};
    for (let i = 0; i < vars.length; i += 1) values[vars[i] ?? ""] = found[i + 1] ?? "";
    return desktopText(id, values);
  }
  return value;
}

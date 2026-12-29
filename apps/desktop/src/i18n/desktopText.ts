// The English fallback names this computer the way its platform does (macOS "Mac", Windows "PC", Linux "computer";
// apps/web/src/i18n/machine.ts).
// The web app imports this module for its ids, where there is no process: it then reads as macOS.
const HOST_PLATFORM = typeof process === "undefined" ? "darwin" : process.platform;
const THIS_MACHINE_EN = HOST_PLATFORM === "darwin" ? "this Mac" : HOST_PLATFORM === "win32" ? "this PC" : "this computer";

/** Native UI copy. English stays available before the renderer sends its selected catalog. */
export const DESKTOP_TEXT_EN = {
  file: "File", edit: "Edit", view: "View", speech: "Speech",
  about: "About {name}", hide: "Hide {name}", quitNamed: "Quit {name}",
  // The labels of the menu roles: Electron names a role in English in every language.
  "role.services": "Services", "role.hideOthers": "Hide Others", "role.unhide": "Show All", "role.undo": "Undo",
  "role.redo": "Redo", "role.cut": "Cut", "role.copy": "Copy", "role.paste": "Paste",
  "role.delete": "Delete", "role.selectAll": "Select All", "role.startSpeaking": "Start Speaking", "role.stopSpeaking": "Stop Speaking",
  "role.togglefullscreen": "Toggle Full Screen", "role.minimize": "Minimize", "role.zoom": "Zoom", "role.front": "Bring All to Front",
  checkUpdates: "Check for Updates…", settings: "Settings…", keyboardShortcuts: "Keyboard Shortcuts", resetAppearance: "Reset Appearance to Default", startHost: "Start Host", restartHost: "Restart GOAT Host…",
  closeDevTools: "Close Developer Tools", closeWindow: "Close Window", reload: "Reload",
  forceReload: "Force Reload", toggleDevTools: "Toggle Developer Tools", actualSize: "Actual Size",
  zoomIn: "Zoom In", zoomOut: "Zoom Out", noSuggestions: "No suggestions", copyLink: "Copy Link",
  copyEmail: "Copy Email Address", copyImage: "Copy Image",
  trayUntitledThread: "Untitled thread", trayUntitledBot: "Untitled bot", trayMainBot: "Main bot", trayMainBotOn: "Main bot · {machine}",
  trayPinned: "Pinned", trayStopComputerUseOne: "Stop all computer use ({count})", trayStopComputerUseOther: "Stop all computer use ({count})", trayNeedsYouOne: "Needs you {count}", trayNeedsYouOther: "Needs you {count}",
  trayBots: "Bots", trayRunningThreads: "Running threads", trayRecentThreads: "Recent threads", trayMore: "More", trayOpen: "Open",
  trayNewThread: "New Thread", trayQuit: "Quit", trayRunningOne: "{name} · {count} running", trayRunningOther: "{name} · {count} running",
  quitCountOne: `{count} thread running on ${THIS_MACHINE_EN} will stop`, quitCountOther: `{count} threads running on ${THIS_MACHINE_EN} will stop`,
  quitDetail: "Keep GOAT 2 running in the background to let them finish, or quit and stop them.",
  quitUnknown: `Work running on ${THIS_MACHINE_EN} may stop`,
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
  installUpdateDetail: "Work is still running on this machine. Stop it to update the app and host core now, or update both once it finishes.",
  updateStopWorkAndRestart: "Stop Work and Update Now",
  installAfterWork: "Update When Work Finishes",
  updateAppOnly: "Update App Only",
  updateAppOnlyDetail: "Updating only the app keeps the work running, but the host core stays on its current version.",
  backgroundFailure: "GOAT 2 could not keep running in the background",
  backgroundFailureDetail: "Nothing was stopped. Quit again to stop the work, or keep the app open.",
  "sandbox.question": "Open web pages without sandbox protection?",
  "sandbox.questionDetail": "GOAT is running without Chromium's sandbox, so a malicious web page could reach your files and other apps. Settings › Security & System shows how to turn it on. GOAT asks this once.",
  "sandbox.openPages": "Open Web Pages",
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
  updateDraftNotReady: "A window still has an unsaved draft or attachment, or could not confirm it was ready. Finish editing and retry the update.",
  updateHostReleaseFailed: "The running host could not be retained. GOAT will stay open. Retry after your work is saved.",
  updateHostStopFailed: "The host core was not stopped: {reason} Nothing changed. Wait for the work to finish, or update only the app.",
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
  trayEscapeUnavailableWayland: "Global stop shortcut unavailable on Wayland — use tray Stop",
  trayStopHint: "Use tray Stop to halt computer use",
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
  beforeUnloadTitle: "Leave site?",
  beforeUnloadDetail: "Changes you made may not be saved.",
  beforeUnloadLeave: "Leave",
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
  hostReasonOlder: "the bundled host is older, on a different release channel, or has no comparable version.",
  hostReasonWorkUnknown: "it did not say whether work is running.",
  hostBlockedNoToken: "host pid {pid} answers but its host.json has no token",
  hostBlockedLegacy: "an older goat2-host (pid {pid}) serves this data dir; quit it to continue",
  hostBlockedHolder: "goat2-host pid {pid} holds this data dir but does not answer as its host.json",
  hostBlockedOther: "another goat2-host holds this data dir",
  updateInstallTranslocated: "GOAT can't update itself while it runs from where it was downloaded. Move GOAT to Applications and reopen it. Servers this app connects to, including this Mac's SSH runtime, still update on their own.",
  updateInstallReadOnly: "GOAT can't update itself from a read-only disk. Move GOAT to Applications and reopen it. Servers this app connects to, including this Mac's SSH runtime, still update on their own.",
  updateInstallReadOnlyVolume: "GOAT can't update itself on a read-only volume. Move GOAT to Applications or another writable location and reopen it.",
  updateInstallNeedsAdmin: `Your account can't write to GOAT or its folder, so installing updates needs an administrator. Servers this app connects to, including ${THIS_MACHINE_EN}'s SSH runtime, still update on their own.`,
  updateInstallWindowsCustomFolder: "GOAT is installed in a folder you chose, and its updates can only replace its default folder, so it can't update itself. Uninstall it, then run the latest installer. Servers this app connects to still update on their own.",
  updateInstallLinuxFlatpak: "GOAT is installed through Flatpak, so automatic updates are managed by Flatpak. Run flatpak update to upgrade GOAT.",
  updateInstallLinuxSnap: "GOAT is installed through Snap, so automatic updates are managed by Snap. Run snap refresh to upgrade GOAT.",
  updateInstallLinuxNix: "GOAT is running from a read-only Nix store path, so it can't update itself in place. Upgrade GOAT through your Nix configuration.",
  updateInstallLinuxReadOnly: "GOAT is installed in a read-only or system-managed directory, so it can't update itself in place. Update GOAT with your system package manager or move it to a writable user folder.",
  updateUrlMalformed: "Update URL is malformed.",
  updateDiagnostic01: "Update URL must not contain embedded credentials.",
  updateDiagnostic02: "Update URL must use HTTPS (got {v1}).",
  updateDiagnostic03: "Update artifact filename is unsafe.",
  updateDiagnostic04: "Update artifact filename contains disallowed characters.",
  updateDiagnostic05: "Update manifest fileName must be a string.",
  updateDiagnostic06: "Resolved update path escapes cache directory.",
  updateDiagnostic07: "Update manifest platforms field must be an object.",
  updateDiagnostic08: "No update artifact available for {v1}-{v2}.",
  updateDiagnostic09: "Update manifest must be a JSON object.",
  updateDiagnostic10: "Update manifest contains an invalid version.",
  updateDiagnostic11: "Update manifest is missing a valid artifact URL.",
  updateDiagnostic12: "Update manifest must include a valid 64-character hex sha256 checksum.",
  updateDiagnostic13: "Update manifest must include a valid sha256 or sha512 checksum.",
  updateDiagnostic14: "Update manifest must include a valid positive integer size.",
  updateDiagnostic15: "Update channel name is invalid.",
  updateDiagnostic16: "Refusing to configure installUpdate without code-signature verification (verifyDownloadedArtifact or trustedPublicKeysPem).",
  updateDiagnostic17: "Update server returned HTTP {v1} without a Location header.",
  updateDiagnostic18: "Update server exceeded maximum redirect limit.",
  updateDiagnostic19: "An update check is already in progress.",
  updateDiagnostic20: "Cannot check for updates while a download is in progress.",
  updateDiagnostic21: "Update feed URL is not configured.",
  updateDiagnostic22: "Update server responded with HTTP {v1}.",
  updateDiagnostic23: "Update manifest is not valid JSON.",
  updateDiagnostic24: "Update manifest contains an invalid semver version.",
  updateDiagnostic25: "An update download is already in progress.",
  updateDiagnostic26: "Cannot download an update while an update check is in progress.",
  updateDiagnostic27: "No update offer available to download.",
  updateDiagnostic28: "Update artifact exceeds maximum allowed download size.",
  updateDiagnostic29: "Update download failed with HTTP {v1}.",
  updateDiagnostic30: "Update server returned an invalid Content-Range header for resumed download.",
  updateDiagnostic31: "Resumed update artifact content-length mismatch.",
  updateDiagnostic32: "Update artifact content-length mismatch (expected {v1}, got {v2}).",
  updateDiagnostic33: "Update artifact exceeded maximum allowed download size.",
  updateDiagnostic34: "Short write while saving downloaded update artifact.",
  updateDiagnostic35: "Downloaded update size mismatch (expected {v1}, got {v2}).",
  updateDiagnostic36: "Downloaded update SHA-256 checksum mismatch.",
  updateDiagnostic37: "Downloaded update SHA-512 checksum mismatch.",
  updateDiagnostic38: "Downloaded update is missing a required cryptographic signature.",
  updateDiagnostic39: "Downloaded update cryptographic signature verification failed.",
  updateDiagnostic40: "An update installation is already in progress.",
  updateDiagnostic41: "No downloaded update is ready to install.",
  updateDiagnostic42: "Downloaded update file is missing.",
  updateDiagnostic43: "Detected unexpected bundle or update artifact swap before installation.",
  updateDiagnostic44: "Refusing to install downloaded update without code-signature verification.",
  updateDiagnostic45: "No verified native update installer is configured.",
  updateSha512Invalid: "Update manifest sha512 checksum is invalid.",
  updateFeedSerialInvalid: "Update manifest serial must be a positive integer.",
  updateFeedSerialRollback: "Update manifest serial is older than the last verified feed (rollback refused).",
  updateDiagnostic47: "Update manifest sha512 must be a 128-character hex string or base64-encoded 64-byte digest.",
  updateDiagnostic48: "Update manifest signature must be a non-empty string.",
  updateDiagnostic49: "Update manifest signature is malformed.",
  updateDiagnostic50: "Update artifact exceeds maximum in-memory size for Ed25519 verification.",
  updateDiagnostic51: "Invalid pending desktop update record.",
  updateDiagnostic52: "Invalid desktop update channel: {v1}",
  updateDiagnostic53: "Invalid desktop update install policy: {v1}",
  updateDiagnostic54: "Invalid desktop update channel.",
  updateDiagnostic55: "Cannot change the desktop update channel in a Dev build.",
  updateDiagnostic56: "Cannot change the desktop update channel in a Nightly build.",
  updateDiagnostic57: "Cannot switch a release or nightly build to the dev update channel.",
  updateDiagnostic58: "Invalid desktop update install policy.",
  updateDiagnostic59: "Invalid Ed25519 release public key: key algorithm must be Ed25519.",
  updateDiagnostic60: "Invalid Ed25519 release public key: key is empty.",
  updateDiagnostic61: "Invalid Ed25519 release public key: key exceeds maximum allowed size.",
  updateDiagnostic62: "Invalid Ed25519 release public key: malformed PEM block.",
  updateDiagnostic63: "Invalid Ed25519 release public key: unexpected content outside PEM block.",
  updateDiagnostic64: "Invalid Ed25519 release public key: failed to parse SPKI PEM.",
  updateDiagnostic65: "Invalid Ed25519 release public key: only Ed25519 SPKI public keys are accepted.",
  updateDiagnostic66: "Invalid Ed25519 release public key.",
  updateDiagnostic67: "{v1} could not be inspected.",
  updateDiagnostic68: "{v1} must be a regular non-symlink file.",
  updateDiagnostic69: "{v1} is empty.",
  updateDiagnostic70: "{v1} exceeds maximum allowed size.",
  updateDiagnostic71: "{v1} is empty or exceeds maximum allowed size.",
  updateDiagnostic72: "Downloaded update artifact escapes the updater cache directory.",
  updateDiagnostic73: "Downloaded update artifact is missing.",
  updateDiagnostic74: "Downloaded update artifact must be a non-empty regular file.",
  updateDiagnostic75: "Downloaded update artifact real path escapes the updater cache directory.",
  updateDiagnostic76: "Refusing to launch unsupported desktop update artifact type for {v1}.",
  updateDiagnostic77: "Failed to open verified desktop update installer: {v1}",
  updateWindowsLeftover: "A folder from an earlier update is in the way: {path}. Move it somewhere else, then install the update again.",
  updateWindowsNotStarted: "GOAT could not start the update: {reason}. Your installed version was not changed.",
  windowMenu: "Window",
  keepOnTop: "Keep on Top",
  updateArtifactUrlInvalid: "Update manifest artifact URL is invalid.",
  updateRolloutInvalid: "Update manifest rollout window is invalid.",
  updateNoTrustedKeys: "No trusted public keys are configured to verify the update signature.",
  updateBundledKeyMissing: "Bundled Ed25519 release public key is missing in this packaged build.",
  updateBundledKeyInvalid: "Bundled release public key file is invalid.",
  updateTrustedKeyMissing: "Trusted release public key file is missing.",
  updateTrustedKeyInvalid: "Trusted release public key file is invalid.",
  updateTrustedKeyNotConfigured: "Trusted Ed25519 release public key is not configured (set GOAT2_RELEASE_PUBLIC_KEY_PATH or GOAT2_RELEASE_PUBLIC_KEY).",
  updateBundledKeyLabel: "Bundled release public key file",
  updateTrustedKeyLabel: "Trusted release public key file",
  updateProxyUnreachable: "Could not reach the update server through your proxy. Check your proxy settings, then try again.",
  updateProxyVariableUnreachable: "Could not reach the update server through your proxy, which {variable} sets. Correct {variable}, then restart GOAT.",
  updateDeltaRefused: "The update was stopped because its patch information failed a security check ({v1}).",
  updateServerTimeout: "the update server did not answer within 2 minutes.",
  updateRedactedUrl: "[redacted URL]",
  updateRedactedCredential: "[redacted credential]",
  updateRedactedHeader: "[redacted header]",
  updateTruncatedCause: "[truncated cause]",
  updateNestedCause: "{error}; caused by {cause}",
  help: "Help", showLogs: "Show Logs", showCrashReports: "Show Crash Reports", copyDiagnostics: "Copy Diagnostics",
  diagnosticsCopied: "Diagnostics copied",
  diagnosticsCopiedDetail: "Paste them into your report. Tokens, keys and pairing links are removed.",
  copyDetails: "Copy Details",
  dataDirUnwritable: "GOAT can't write to its data folder",
  dataDirUnwritableHelp: "Fix the folder's permissions, or start GOAT with GOAT2_DATA_DIR set to a folder you can write to. GOAT quits now.",
  dataDirFull: "The disk with GOAT's data folder is full",
  dataDirFullHelp: "Free up space on this disk, then open GOAT again. GOAT quits now.",
  dataDirFailed: "GOAT can't use its data folder",
  dataDirFailedHelp: "Check that the folder exists and GOAT can write to it, then open GOAT again. GOAT quits now.",
  dataDirRefusedHelp: "The folder's path contains a credential file name or an invisible character. Start GOAT with GOAT2_DATA_DIR set to another folder. GOAT quits now.",
  startupFailed: "GOAT couldn't start",
  startupFailedHelp: "Part of the app failed to load. Reinstalling GOAT usually fixes this. GOAT quits now.",
} as const;
export type DesktopTextId = keyof typeof DESKTOP_TEXT_EN;
export type DesktopTextVars = Readonly<Record<string, string | number>>;
export type DesktopTranslator = (id: DesktopTextId, vars?: DesktopTextVars) => string;
const maxDesktopTextEntries = Object.keys(DESKTOP_TEXT_EN).length;
const locales = new Set(["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]);
let current: Partial<Record<DesktopTextId, string>> = {};
let currentCount = 0;
let currentLocale = "en";
let uiStringsRevision = 0;
let cachedPluralLocale = "";
let cachedPluralRules: Intl.PluralRules | null = null;
const sourcePlaceholderCache = new Map<DesktopTextId, string>();
const extractPlaceholders = (text: string): string => [...text.matchAll(/\{([A-Za-z0-9_]+)\}/g)].map((m) => m[1]).sort().join("\0");
const sourcePlaceholdersFor = (id: DesktopTextId): string => {
  let cached = sourcePlaceholderCache.get(id);
  if (cached === undefined) {
    cached = extractPlaceholders(DESKTOP_TEXT_EN[id]);
    sourcePlaceholderCache.set(id, cached);
  }
  return cached;
};
export type DesktopUiStringsSnapshot = Readonly<Partial<Record<DesktopTextId, string>>>;
const listeners = new Set<(previous: DesktopUiStringsSnapshot) => void>();
export function subscribeDesktopUiStrings(listener: (previous: DesktopUiStringsSnapshot) => void): () => void { listeners.add(listener); return () => listeners.delete(listener); }
export function desktopUiStringsVersion(): number { return uiStringsRevision; }

/** Reject untrusted renderer data, unknown ids, oversized values and malformed placeholders. */
export function setDesktopUiStrings(value: unknown): boolean {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const data = value as Record<string, unknown>;
  if (typeof data.locale !== "string" || !locales.has(data.locale) || !data.strings || typeof data.strings !== "object" || Array.isArray(data.strings)) return false;
  const next: Partial<Record<DesktopTextId, string>> = {};
  const strings = data.strings as Record<string, unknown>;
  let count = 0;
  let ownedCount = 0;
  let total = 0;
  let identical = data.locale === currentLocale;
  for (const id in strings) {
    if (++count > maxDesktopTextEntries) return false;
    if (!Object.hasOwn(strings, id)) continue;
    if (!Object.hasOwn(DESKTOP_TEXT_EN, id)) return false;
    const translated = strings[id];
    if (typeof translated !== "string" || translated.length === 0 || translated.length > 4096) return false;
    total += id.length + translated.length;
    if (total > 262144) return false;
    const key = id as DesktopTextId;
    if (extractPlaceholders(translated) !== sourcePlaceholdersFor(key)) return false;
    next[key] = translated;
    ownedCount += 1;
    if (identical && current[key] !== translated) identical = false;
  }
  if (identical && ownedCount === currentCount) return true;
  const previous = current;
  current = next;
  currentCount = ownedCount;
  currentLocale = data.locale;
  uiStringsRevision += 1;
  for (const listener of listeners) listener(previous);
  return true;
}
export function getDesktopLocale(): string { return currentLocale; }

/** Languages with more than two forms use count-neutral Other translations. */
export function desktopPluralId(base: "quitCount" | "hostBusy" | "trayNeedsYou" | "trayRunning" | "trayStopComputerUse" | "hudAppActive", count: number): DesktopTextId {
  if (cachedPluralRules === null || cachedPluralLocale !== currentLocale) {
    cachedPluralLocale = currentLocale;
    cachedPluralRules = new Intl.PluralRules(currentLocale);
  }
  const form = cachedPluralRules.select(count);
  const one = `${base}One` as DesktopTextId;
  return form === "one" && (count === 1 || DESKTOP_TEXT_EN[one].includes("{count}")) ? one : `${base}Other` as DesktopTextId;
}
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
    const pattern = ["^"];
    let cursor = 0;
    for (const match of template.matchAll(/\{([A-Za-z0-9_]+)\}/g)) {
      const index = match.index ?? 0;
      pattern.push(template.slice(cursor, index).replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
      pattern.push("([\\s\\S]*?)");
      vars.push(match[1] ?? "");
      cursor = index + match[0].length;
    }
    pattern.push(template.slice(cursor).replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "$");
    const found = new RegExp(pattern.join("")).exec(value);
    if (!found) continue;
    const values: Record<string, string> = {};
    for (let i = 0; i < vars.length; i += 1) values[vars[i] ?? ""] = found[i + 1] ?? "";
    return desktopText(id, values);
  }
  return value;
}

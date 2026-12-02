// Settings › SnapShots: macOS screen snapshot permissions, global shortcut, capture defaults, and test capture (S4-08).
import { useState, type FormEvent } from "react";
import type {
  DesktopScreenRecordingAccessStatus,
  DesktopSnapShotCaptureMode,
  DesktopSnapShotSettings,
} from "../env.d.ts";
import {
  captureDesktopSnapShot,
  dismissSnapShotFeedback,
  formatSnapShotShortcutLabel,
  getDesktopSnapShotPlatformInfo,
  openSnapShotPermissionSettings,
  refreshSnapShotState,
  updateDesktopSnapShotSettings,
  useSnapShotUiState,
} from "../desktop/snapShot.ts";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { SETTINGS_SNAP_SHOT_PATH } from "./SettingsMode.tsx";
import {
  CARD_STYLE,
  CardHeader,
  INPUT_STYLE,
  MONO_TEXT,
  PAGE_COLUMN,
  PAGE_SHELL,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SELECT_STYLE,
  SUBTLE_BOX_STYLE,
  SettingRow,
  StatusPill,
  disabledStyle,
  type PillTone,
} from "./projects/styles.tsx";

export { SETTINGS_SNAP_SHOT_PATH };

export const SNAPSHOT_SHORTCUT_PRESETS: ReadonlyArray<string> = [
  "CommandOrControl+Shift+2",
  "CommandOrControl+Shift+6",
  "CommandOrControl+Alt+2",
  "CommandOrControl+Alt+S",
];

const DEFAULT_SNAPSHOT_SETTINGS: DesktopSnapShotSettings = {
  enabled: false,
  shortcut: "CommandOrControl+Shift+2",
  includeAccessibility: true,
  defaultMode: "interactive",
  playSound: true,
};

const MODIFIER_ALIASES: ReadonlyMap<string, string> = new Map([
  ["commandorcontrol", "CommandOrControl"],
  ["cmdorctrl", "CommandOrControl"],
  ["command", "Command"],
  ["cmd", "Command"],
  ["control", "Control"],
  ["ctrl", "Control"],
  ["alt", "Alt"],
  ["option", "Alt"],
  ["shift", "Shift"],
  ["super", "Super"],
  ["meta", "Super"],
]);
const RESERVED_SINGLE_KEYS = new Set(["esc", "escape"]);
const RESERVED_PRIMARY_KEYS = new Set(["C", "V", "X", "A", "Z", "Q", "W", "S", "F", "N", "T", "P", "O", "R", ","]);
const RESERVED_COMMAND_SYSTEM_KEYS = new Set(["H", "M", "`", "Space", "Tab"]);
const RESERVED_MAC_SCREENSHOT_KEYS = new Set(["3", "4", "5"]);

export function validateSnapShotShortcut(raw: string): string | null {
  const trimmed = raw.trim();
  const parts = trimmed.split("+").map((part) => part.trim()).filter((part) => part.length > 0);
  if (parts.length === 0) return "Enter a shortcut such as CommandOrControl+Shift+2.";

  const modifiers = new Set<string>();
  const keys: string[] = [];
  for (const part of parts) {
    const lower = part.toLowerCase();
    if (RESERVED_SINGLE_KEYS.has(lower)) {
      return "Escape is reserved for stopping Computer Use and cancelling snapshots. Choose a modifier + key such as CommandOrControl+Shift+2.";
    }
    const mod = MODIFIER_ALIASES.get(lower);
    if (mod !== undefined) {
      if (modifiers.has(mod)) return `Duplicate modifier in shortcut: ${mod}.`;
      modifiers.add(mod);
    } else {
      const normalizedKey =
        lower === "space"
          ? "Space"
          : lower === "tab"
            ? "Tab"
            : part.length === 1
              ? part.toUpperCase()
              : part;
      keys.push(normalizedKey);
    }
  }
  if (modifiers.size === 0) {
    return "Include at least one modifier key (CommandOrControl, Shift, Alt, or Control).";
  }
  if (keys.length !== 1) {
    return "Include exactly one main key after the modifier keys (for example, CommandOrControl+Shift+2).";
  }
  const mainKey = keys[0] ?? "";
  if (modifiers.size === 1) {
    const [onlyMod] = modifiers;
    if (onlyMod === "Shift" && (/^[A-Z0-9]$/u.test(mainKey) || /^[-=[\]\\;',./`]$/u.test(mainKey))) {
      return `"${trimmed}" conflicts with normal typing. Add Command, Control, or Alt.`;
    }
    if (
      (onlyMod === "CommandOrControl" || onlyMod === "Command" || onlyMod === "Control" || onlyMod === "Super") &&
      RESERVED_PRIMARY_KEYS.has(mainKey)
    ) {
      return `"${trimmed}" conflicts with a standard system or app shortcut. Choose another combination.`;
    }
    if (
      (onlyMod === "CommandOrControl" || onlyMod === "Command" || onlyMod === "Super") &&
      RESERVED_COMMAND_SYSTEM_KEYS.has(mainKey)
    ) {
      return `"${trimmed}" is reserved by the operating system. Choose another combination.`;
    }
    if ((onlyMod === "Control" && mainKey === "Space") || (onlyMod === "Alt" && mainKey === "Tab") || (onlyMod === "Super" && mainKey === "L")) {
      return `"${trimmed}" is reserved by the operating system. Choose another combination.`;
    }
  }
  const hasCommandLike = modifiers.has("CommandOrControl") || modifiers.has("Command") || modifiers.has("Super");
  if (modifiers.size === 2 && hasCommandLike && modifiers.has("Shift") && mainKey === "Q") {
    return `"${trimmed}" is reserved by macOS for logging out.`;
  }
  if (modifiers.size === 2 && hasCommandLike && modifiers.has("Control") && mainKey === "Q") {
    return `"${trimmed}" is reserved by macOS for locking the screen.`;
  }
  if (
    hasCommandLike &&
    modifiers.has("Shift") &&
    !modifiers.has("Alt") &&
    (modifiers.size === 2 || (modifiers.size === 3 && modifiers.has("Control"))) &&
    RESERVED_MAC_SCREENSHOT_KEYS.has(mainKey)
  ) {
    return `"${trimmed}" conflicts with macOS built-in screenshot shortcuts.`;
  }
  return null;
}

function formatByteSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function screenRecordingBadge(
  status: DesktopScreenRecordingAccessStatus,
): { readonly label: string; readonly tone: PillTone } {
  switch (status) {
    case "granted": return { label: "Granted", tone: "ready" };
    case "denied": return { label: "Denied", tone: "danger" };
    case "restricted": return { label: "Restricted", tone: "danger" };
    case "not-determined": return { label: "Not granted", tone: "warn" };
    default: return { label: "Unknown", tone: "muted" };
  }
}

function isCaptureMode(value: string): value is DesktopSnapShotCaptureMode {
  return value === "interactive" || value === "window";
}

function ToggleSwitch({
  checked,
  disabled,
  label,
  testAttr,
  onToggle,
}: {
  readonly checked: boolean;
  readonly disabled?: boolean;
  readonly label: string;
  readonly testAttr: "enabled" | "accessibility" | "sound";
  readonly onToggle: () => void;
}) {
  const dataProps =
    testAttr === "enabled"
      ? { "data-snapshot-enabled-toggle": "" }
      : testAttr === "accessibility"
        ? { "data-snapshot-accessibility-toggle": "" }
        : { "data-snapshot-sound-toggle": "" };

  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      {...dataProps}
      onClick={onToggle}
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: 8,
        backgroundColor: "transparent",
        border: "none",
        cursor: disabled ? "default" : "pointer",
        padding: 0,
        ...disabledStyle(disabled),
      }}
    >
      <span style={text(12, checked ? INK : MUTED)}>{checked ? "On" : "Off"}</span>
      <span
        aria-hidden="true"
        style={{
          position: "relative",
          display: "inline-flex",
          alignItems: "center",
          width: 34,
          height: 20,
          borderRadius: 999,
          backgroundColor: checked ? "var(--goat2-ink, #1A1A1A)" : "var(--goat2-border-strong, #DADADA)",
          transition: "background-color 140ms ease",
        }}
      >
        <span
          style={{
            position: "absolute",
            left: checked ? 16 : 2,
            width: 16,
            height: 16,
            borderRadius: 999,
            backgroundColor: "var(--goat2-surface, #FFFFFF)",
            transition: "left 140ms ease",
          }}
        />
      </span>
    </button>
  );
}

export function SnapShotSettingsMain() {
  const ui = useSnapShotUiState();
  const platformInfo = getDesktopSnapShotPlatformInfo();
  const [shortcutDraft, setShortcutDraft] = useState<string | null>(null);
  const [shortcutValidationError, setShortcutValidationError] = useState<string | null>(null);
  const [savingSettings, setSavingSettings] = useState(false);
  const [openingPane, setOpeningPane] = useState<"screen-recording" | "accessibility" | null>(null);

  const settings = ui.state?.settings ?? DEFAULT_SNAPSHOT_SETTINGS;
  const screenRecordingStatus: DesktopScreenRecordingAccessStatus =
    ui.state?.screenRecordingStatus ?? ui.accessStatus ?? "unknown";
  const accessibilityGranted = ui.state?.accessibilityGranted ?? false;
  const isBusy = savingSettings || (ui.loadingState && ui.state === null);
  const isCapturing = ui.status === "capturing" || (ui.state?.capturing ?? false);

  const platformBadge: { readonly label: string; readonly tone: PillTone } = (() => {
    if (!platformInfo.isDesktop) return { label: "Desktop required", tone: "muted" };
    if (!platformInfo.isMac) return { label: "macOS only", tone: "muted" };
    if (!platformInfo.supported) return { label: "Unavailable", tone: "muted" };
    if (ui.loadingState && ui.state === null) return { label: "Checking...", tone: "info" };
    if (!settings.enabled) return { label: "Disabled", tone: "muted" };
    if (screenRecordingStatus !== "granted") return { label: "Permission needed", tone: "warn" };
    return { label: "Ready", tone: "ready" };
  })();

  const applySettingsPatch = async (patch: Parameters<typeof updateDesktopSnapShotSettings>[0]) => {
    setSavingSettings(true);
    try {
      return await updateDesktopSnapShotSettings(patch);
    } finally {
      setSavingSettings(false);
    }
  };

  const handleOpenPane = async (pane: "screen-recording" | "accessibility") => {
    setOpeningPane(pane);
    try {
      await openSnapShotPermissionSettings(pane);
    } finally {
      setOpeningPane(null);
    }
  };

  const handleApplyShortcut = async (candidate: string) => {
    const validationError = validateSnapShotShortcut(candidate);
    if (validationError) {
      setShortcutValidationError(validationError);
      return;
    }
    setShortcutValidationError(null);
    const result = await applySettingsPatch({ shortcut: candidate.trim() });
    if (!result.ok) {
      setShortcutValidationError(result.message);
      return;
    }
    setShortcutDraft(null);
  };

  const handleShortcutFormSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    void handleApplyShortcut(shortcutDraft ?? settings.shortcut);
  };

  const effectiveShortcutError = shortcutValidationError ?? ui.state?.shortcutError ?? null;
  const screenRecordingPill = screenRecordingBadge(screenRecordingStatus);
  const shortcutInputValue = shortcutDraft ?? settings.shortcut;
  const shortcutStatusPill: { readonly label: string; readonly tone: PillTone } = !settings.enabled
    ? { label: "Disabled", tone: "muted" }
    : ui.state?.shortcutRegistered
      ? { label: "Registered", tone: "ready" }
      : { label: "Not registered", tone: "warn" };

  return (
    <div data-settings-page="snap-shot" style={PAGE_SHELL}>
      <div style={PAGE_COLUMN}>
        <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <h1 style={{ ...text(20, INK, 600), margin: 0 }}>SnapShots</h1>
          <p style={{ ...text(13, MUTED), margin: 0 }}>
            Capture screen regions or windows with optional active-window context and attach them straight to your thread.
          </p>
        </header>

        <section aria-label="SnapShots Status and Permissions" data-snapshot-status-card="" style={CARD_STYLE}>
          <CardHeader
            title="Status & Permissions"
            description="macOS Screen Recording access is required to capture screenshots; Accessibility adds active window context."
            action={
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <span data-snapshot-status-badge="">
                  <StatusPill label={platformBadge.label} tone={platformBadge.tone} dot />
                </span>
                {platformInfo.isDesktop && (
                  <button
                    type="button"
                    data-snapshot-refresh=""
                    disabled={ui.loadingState}
                    onClick={() => void refreshSnapShotState()}
                    style={{ ...SECONDARY_BUTTON, ...disabledStyle(ui.loadingState) }}
                  >
                    {ui.loadingState ? "Refreshing..." : "Refresh status"}
                  </button>
                )}
              </div>
            }
          />

          {!platformInfo.supported ? (
            <div role="status" data-snapshot-unsupported-notice="" style={SUBTLE_BOX_STYLE}>
              <span style={text(12, INK)}>
                {platformInfo.unsupportedReason ??
                  "Screen SnapShots are currently supported on macOS. You can still paste or attach screenshots directly."}
              </span>
            </div>
          ) : (
            <>
              <SettingRow first label="Screen Recording" description="Required by macOS to capture regions and windows.">
                <span data-snapshot-screen-recording-status="">
                  <StatusPill label={screenRecordingPill.label} tone={screenRecordingPill.tone} dot />
                </span>
                <button
                  type="button"
                  data-snapshot-open-screen-recording=""
                  disabled={openingPane === "screen-recording"}
                  onClick={() => void handleOpenPane("screen-recording")}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(openingPane === "screen-recording") }}
                >
                  Open Screen Recording Settings
                </button>
              </SettingRow>

              <SettingRow
                label="Accessibility"
                description="Optional. Allows SnapShots to read the active window title and UI context."
              >
                <span data-snapshot-accessibility-status="">
                  <StatusPill
                    label={accessibilityGranted ? "Granted" : "Not granted"}
                    tone={accessibilityGranted ? "ready" : "muted"}
                    dot
                  />
                </span>
                <button
                  type="button"
                  data-snapshot-open-accessibility=""
                  disabled={openingPane === "accessibility"}
                  onClick={() => void handleOpenPane("accessibility")}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(openingPane === "accessibility") }}
                >
                  Open Accessibility Settings
                </button>
              </SettingRow>
            </>
          )}
        </section>

        {platformInfo.supported && (
          <section aria-label="Capture and Global Shortcut" data-snapshot-config-card="" style={CARD_STYLE}>
            <CardHeader
              title="Capture & Global Shortcut"
              description="Configure the global hotkey, default capture mode, and optional window context."
            />

            <SettingRow
              first
              label="Enable SnapShots"
              description="Register the global shortcut and allow screen snapshots from any app."
            >
              <ToggleSwitch
                checked={settings.enabled}
                disabled={isBusy}
                label="Enable SnapShots"
                testAttr="enabled"
                onToggle={() => void applySettingsPatch({ enabled: !settings.enabled })}
              />
            </SettingRow>

            <SettingRow
              label="Global shortcut"
              description={`Active shortcut: ${formatSnapShotShortcutLabel(settings.shortcut, platformInfo.isMac)} (${settings.shortcut})`}
            >
              <span data-snapshot-shortcut-status="">
                <StatusPill label={shortcutStatusPill.label} tone={shortcutStatusPill.tone} dot />
              </span>
            </SettingRow>

            <div style={SUBTLE_BOX_STYLE}>
              <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
                <span style={text(12, MUTED)}>Presets:</span>
                {SNAPSHOT_SHORTCUT_PRESETS.map((preset) => {
                  const active = settings.shortcut === preset;
                  return (
                    <button
                      key={preset}
                      type="button"
                      data-snapshot-shortcut-preset={preset}
                      aria-pressed={active}
                      disabled={isBusy}
                      onClick={() => {
                        setShortcutDraft(null);
                        void handleApplyShortcut(preset);
                      }}
                      style={{ ...(active ? PRIMARY_BUTTON : SECONDARY_BUTTON), ...disabledStyle(isBusy) }}
                    >
                      {formatSnapShotShortcutLabel(preset, platformInfo.isMac)}
                    </button>
                  );
                })}
              </div>

              <form
                onSubmit={handleShortcutFormSubmit}
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 8,
                  flexWrap: "wrap",
                  borderTop: `1px solid ${LINE}`,
                  paddingTop: 8,
                }}
              >
                <input
                  type="text"
                  data-snapshot-shortcut-input=""
                  aria-label="Custom global shortcut"
                  placeholder="CommandOrControl+Shift+2"
                  value={shortcutInputValue}
                  disabled={isBusy}
                  onChange={(event) => {
                    setShortcutDraft(event.target.value);
                    if (shortcutValidationError) setShortcutValidationError(null);
                  }}
                  style={{ ...INPUT_STYLE, ...MONO_TEXT, flex: "1 1 220px", minWidth: 180 }}
                />
                <button
                  type="submit"
                  data-snapshot-shortcut-apply=""
                  disabled={isBusy}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(isBusy) }}
                >
                  Apply
                </button>
              </form>

              {effectiveShortcutError && (
                <div role="alert" data-snapshot-shortcut-error="" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), paddingTop: 2 }}>
                  {effectiveShortcutError}
                </div>
              )}
            </div>

            <SettingRow
              label="Default capture mode"
              description="Choose whether snapshots open the region/window crosshair or go straight to window picking."
            >
              <select
                data-snapshot-mode-select=""
                aria-label="Default capture mode"
                value={settings.defaultMode}
                disabled={isBusy}
                onChange={(event) => {
                  const value = event.target.value;
                  if (isCaptureMode(value)) void applySettingsPatch({ defaultMode: value });
                }}
                style={{ ...SELECT_STYLE, ...disabledStyle(isBusy) }}
              >
                <option value="interactive">Interactive region / window</option>
                <option value="window">Interactive window picker</option>
              </select>
            </SettingRow>

            <SettingRow
              label="Include active window & accessibility context"
              description="When triggered via the global shortcut from another app, attach that app's name, window title, and best-effort macOS Accessibility text."
            >
              <ToggleSwitch
                checked={settings.includeAccessibility}
                disabled={isBusy}
                label="Include active window and accessibility context"
                testAttr="accessibility"
                onToggle={() => void applySettingsPatch({ includeAccessibility: !settings.includeAccessibility })}
              />
            </SettingRow>

            <SettingRow
              label="Play capture feedback sound"
              description="Play a subtle confirmation sound when a screen snapshot completes."
            >
              <ToggleSwitch
                checked={settings.playSound}
                disabled={isBusy}
                label="Play capture feedback sound"
                testAttr="sound"
                onToggle={() => void applySettingsPatch({ playSound: !settings.playSound })}
              />
            </SettingRow>
          </section>
        )}

        {platformInfo.supported && (
          <section aria-label="Test Capture" data-snapshot-test-card="" style={CARD_STYLE}>
            <CardHeader
              title="Test Capture"
              description="Take a test snapshot to confirm Screen Recording permissions and active-window metadata."
              action={
                <button
                  type="button"
                  data-snapshot-test-capture=""
                  disabled={isCapturing}
                  onClick={() =>
                    void captureDesktopSnapShot({
                      mode: settings.defaultMode,
                      includeContext: false,
                    })
                  }
                  style={{ ...PRIMARY_BUTTON, ...disabledStyle(isCapturing) }}
                >
                  {isCapturing ? "Capturing..." : "Take test snapshot"}
                </button>
              }
            />

            {ui.feedbackMessage && (
              <div
                role={ui.status === "error" ? "alert" : "status"}
                data-snapshot-feedback=""
                style={{
                  ...SUBTLE_BOX_STYLE,
                  ...(ui.status === "error" ? { borderColor: "var(--goat2-danger-border, #F2C9C9)" } : {}),
                }}
              >
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                  <span style={text(12, ui.status === "error" ? "var(--goat2-danger, #D83A3A)" : INK)}>
                    {ui.feedbackMessage}
                  </span>
                  <button
                    type="button"
                    aria-label="Dismiss snapshot status"
                    data-snapshot-dismiss-feedback=""
                    onClick={dismissSnapShotFeedback}
                    style={SECONDARY_BUTTON}
                  >
                    Dismiss
                  </button>
                </div>

                {ui.errorCode === "SCREEN_RECORDING_PERMISSION_DENIED" && (
                  <div>
                    <button
                      type="button"
                      data-snapshot-error-open-settings=""
                      onClick={() => void handleOpenPane("screen-recording")}
                      style={SECONDARY_BUTTON}
                    >
                      Open Screen Recording Settings
                    </button>
                  </div>
                )}
              </div>
            )}

            {ui.lastCapture && (
              <div data-snapshot-last-capture="" style={SUBTLE_BOX_STYLE}>
                <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 10 }}>
                  <span style={{ ...text(12, INK, 500), ...MONO_TEXT }}>{ui.lastCapture.filename}</span>
                  <StatusPill label={formatByteSize(ui.lastCapture.byteLength)} tone="info" />
                  <StatusPill label={ui.lastCapture.mode} tone="muted" />
                </div>
                {ui.lastCapture.context && (
                  <div style={{ display: "flex", flexDirection: "column", gap: 3, borderTop: `1px solid ${LINE}`, paddingTop: 8 }}>
                    {ui.lastCapture.context.appName && (
                      <span style={text(12, INK)}>
                        <span style={text(12, FAINT)}>App: </span>
                        {ui.lastCapture.context.appName}
                      </span>
                    )}
                    {ui.lastCapture.context.windowTitle && (
                      <span style={text(12, INK)}>
                        <span style={text(12, FAINT)}>Window: </span>
                        {ui.lastCapture.context.windowTitle}
                      </span>
                    )}
                    {ui.lastCapture.context.accessibilitySummary && (
                      <span style={text(12, MUTED)}>
                        <span style={text(12, FAINT)}>Context: </span>
                        {ui.lastCapture.context.accessibilitySummary}
                      </span>
                    )}
                  </div>
                )}
              </div>
            )}
          </section>
        )}
      </div>
    </div>
  );
}

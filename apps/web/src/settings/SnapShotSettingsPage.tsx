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
import { getWebLocale, useWebLocale, useWebT, webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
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
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";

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
  if (parts.length === 0) return webT("settings.snapshots.shortcut.empty");

  const modifiers = new Set<string>();
  const keys: string[] = [];
  for (const part of parts) {
    const lower = part.toLowerCase();
    if (RESERVED_SINGLE_KEYS.has(lower)) {
      return webT("settings.snapshots.shortcut.escapeReserved");
    }
    const mod = MODIFIER_ALIASES.get(lower);
    if (mod !== undefined) {
      if (modifiers.has(mod)) return webT("settings.snapshots.shortcut.duplicateModifier", { modifier: mod });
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
    return webT("settings.snapshots.shortcut.needModifier");
  }
  if (keys.length !== 1) {
    return webT("settings.snapshots.shortcut.needOneKey");
  }
  const mainKey = keys[0] ?? "";
  if (modifiers.size === 1) {
    const [onlyMod] = modifiers;
    if (onlyMod === "Shift" && (/^[A-Z0-9]$/u.test(mainKey) || /^[-=[\]\\;',./`]$/u.test(mainKey))) {
      return webT("settings.snapshots.shortcut.typingConflict", { shortcut: trimmed });
    }
    if (
      (onlyMod === "CommandOrControl" || onlyMod === "Command" || onlyMod === "Control" || onlyMod === "Super") &&
      RESERVED_PRIMARY_KEYS.has(mainKey)
    ) {
      return webT("settings.snapshots.shortcut.appConflict", { shortcut: trimmed });
    }
    if (
      (onlyMod === "CommandOrControl" || onlyMod === "Command" || onlyMod === "Super") &&
      RESERVED_COMMAND_SYSTEM_KEYS.has(mainKey)
    ) {
      return webT("settings.snapshots.shortcut.osReserved", { shortcut: trimmed });
    }
    if ((onlyMod === "Control" && mainKey === "Space") || (onlyMod === "Alt" && mainKey === "Tab") || (onlyMod === "Super" && mainKey === "L")) {
      return webT("settings.snapshots.shortcut.osReserved", { shortcut: trimmed });
    }
  }
  const hasCommandLike = modifiers.has("CommandOrControl") || modifiers.has("Command") || modifiers.has("Super");
  if (modifiers.size === 2 && hasCommandLike && modifiers.has("Shift") && mainKey === "Q") {
    return webT("settings.snapshots.shortcut.logoutReserved", { shortcut: trimmed });
  }
  if (modifiers.size === 2 && hasCommandLike && modifiers.has("Control") && mainKey === "Q") {
    return webT("settings.snapshots.shortcut.lockReserved", { shortcut: trimmed });
  }
  if (
    hasCommandLike &&
    modifiers.has("Shift") &&
    !modifiers.has("Alt") &&
    (modifiers.size === 2 || (modifiers.size === 3 && modifiers.has("Control"))) &&
    RESERVED_MAC_SCREENSHOT_KEYS.has(mainKey)
  ) {
    return webT("settings.snapshots.shortcut.screenshotConflict", { shortcut: trimmed });
  }
  return null;
}

function formatByteSize(bytes: number, locale: WebLocale = getWebLocale()): string {
  // No grouping, fixed decimals: English stays "1.5 KB" / "1234.56 MB"; other languages get their decimal mark.
  const number = (value: number, digits: number) =>
    new Intl.NumberFormat(locale, { minimumFractionDigits: digits, maximumFractionDigits: digits, useGrouping: false }).format(value);
  if (bytes < 1024) return webT("settings.snapshots.size.bytes", { value: number(bytes, 0) }, locale);
  if (bytes < 1024 * 1024) return webT("settings.snapshots.size.kilobytes", { value: number(bytes / 1024, 1) }, locale);
  return webT("settings.snapshots.size.megabytes", { value: number(bytes / (1024 * 1024), 2) }, locale);
}

function screenRecordingBadge(
  status: DesktopScreenRecordingAccessStatus,
): { readonly labelKey: WebTranslationKey; readonly tone: PillTone } {
  switch (status) {
    case "granted": return { labelKey: "settings.snapshots.access.granted", tone: "ready" };
    case "denied": return { labelKey: "settings.snapshots.access.denied", tone: "danger" };
    case "restricted": return { labelKey: "settings.snapshots.access.restricted", tone: "danger" };
    case "not-determined": return { labelKey: "settings.snapshots.access.notGranted", tone: "warn" };
    default: return { labelKey: "settings.snapshots.access.unknown", tone: "muted" };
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
  const t = useWebT();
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
      <span style={text(12, checked ? INK : MUTED)}>{checked ? t("settings.snapshots.toggle.on") : t("settings.snapshots.toggle.off")}</span>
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

export function SnapShotSettingsMain({ embedded = false }: { readonly embedded?: boolean | undefined } = {}) {
  const imeForm = useImeSafeFormProps();
  const locale = useWebLocale();
  const t = useWebT();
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

  const platformBadge: { readonly labelKey: WebTranslationKey; readonly tone: PillTone } = (() => {
    if (!platformInfo.isDesktop) return { labelKey: "settings.snapshots.badge.desktopRequired", tone: "muted" };
    if (!platformInfo.isMac) return { labelKey: "settings.snapshots.badge.macOnly", tone: "muted" };
    if (!platformInfo.supported) return { labelKey: "settings.snapshots.badge.unavailable", tone: "muted" };
    if (ui.loadingState && ui.state === null) return { labelKey: "settings.snapshots.badge.checking", tone: "info" };
    if (!settings.enabled) return { labelKey: "settings.snapshots.badge.disabled", tone: "muted" };
    if (screenRecordingStatus !== "granted") return { labelKey: "settings.snapshots.badge.permissionNeeded", tone: "warn" };
    return { labelKey: "settings.snapshots.badge.ready", tone: "ready" };
  })();

  const applySettingsPatch = async (patch: Parameters<typeof updateDesktopSnapShotSettings>[0]) => {
    setSavingSettings(true);
    return await (async () => updateDesktopSnapShotSettings(patch))().finally(() => setSavingSettings(false));
  };

  const handleOpenPane = async (pane: "screen-recording" | "accessibility") => {
    setOpeningPane(pane);
    await (async () => openSnapShotPermissionSettings(pane))().finally(() => setOpeningPane(null));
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
  const shortcutStatusPill: { readonly labelKey: WebTranslationKey; readonly tone: PillTone } = !settings.enabled
    ? { labelKey: "settings.snapshots.badge.disabled", tone: "muted" }
    : ui.state?.shortcutRegistered
      ? { labelKey: "settings.snapshots.shortcutStatus.registered", tone: "ready" }
      : { labelKey: "settings.snapshots.shortcutStatus.notRegistered", tone: "warn" };

  return (
    <div
      data-settings-page="snap-shot"
      style={embedded ? { ...PAGE_SHELL, overflow: "visible", flex: "none" } : PAGE_SHELL}
    >
      <div style={embedded ? { ...PAGE_COLUMN, padding: "8px min(28px, 5vw) 48px" } : PAGE_COLUMN}>
        <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          {embedded ? (
            <h2 style={{ ...text(18, INK, 600), margin: 0 }}>{t("settings.snapshots.title")}</h2>
          ) : (
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{t("settings.snapshots.title")}</h1>
          )}
          <p style={{ ...text(13, MUTED), margin: 0 }}>
            {t("settings.snapshots.description")}
          </p>
        </header>

        <section aria-label={t("settings.snapshots.status.aria")} data-snapshot-status-card="" style={CARD_STYLE}>
          <CardHeader
            title={t("settings.snapshots.status.title")}
            description={t("settings.snapshots.status.description")}
            action={
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <span data-snapshot-status-badge="">
                  <StatusPill label={t(platformBadge.labelKey)} tone={platformBadge.tone} dot />
                </span>
                {platformInfo.isDesktop && (
                  <button
                    type="button"
                    data-snapshot-refresh=""
                    disabled={ui.loadingState}
                    onClick={() => void refreshSnapShotState()}
                    style={{ ...SECONDARY_BUTTON, ...disabledStyle(ui.loadingState) }}
                  >
                    {ui.loadingState ? t("settings.snapshots.status.refreshing") : t("settings.snapshots.status.refresh")}
                  </button>
                )}
              </div>
            }
          />

          {!platformInfo.supported ? (
            <div role="status" data-snapshot-unsupported-notice="" style={SUBTLE_BOX_STYLE}>
              <span style={text(12, INK)}>
                {platformInfo.unsupportedReason ??
                  t("settings.snapshots.unsupported")}
              </span>
            </div>
          ) : (
            <>
              <SettingRow first label={t("settings.snapshots.screenRecording.label")} description={t("settings.snapshots.screenRecording.description")}>
                <span data-snapshot-screen-recording-status="">
                  <StatusPill label={t(screenRecordingPill.labelKey)} tone={screenRecordingPill.tone} dot />
                </span>
                <button
                  type="button"
                  data-snapshot-open-screen-recording=""
                  disabled={openingPane === "screen-recording"}
                  onClick={() => void handleOpenPane("screen-recording")}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(openingPane === "screen-recording") }}
                >
                  {t("settings.snapshots.screenRecording.open")}
                </button>
              </SettingRow>

              <SettingRow
                label={t("settings.snapshots.accessibility.label")}
                description={t("settings.snapshots.accessibility.description")}
              >
                <span data-snapshot-accessibility-status="">
                  <StatusPill
                    label={accessibilityGranted ? t("settings.snapshots.access.granted") : t("settings.snapshots.access.notGranted")}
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
                  {t("settings.snapshots.accessibility.open")}
                </button>
              </SettingRow>
            </>
          )}
        </section>

        {platformInfo.supported && (
          <section aria-label={t("settings.snapshots.config.aria")} data-snapshot-config-card="" style={CARD_STYLE}>
            <CardHeader
              title={t("settings.snapshots.config.title")}
              description={t("settings.snapshots.config.description")}
            />

            <SettingRow
              first
              label={t("settings.snapshots.enable.label")}
              description={t("settings.snapshots.enable.description")}
            >
              <ToggleSwitch
                checked={settings.enabled}
                disabled={isBusy}
                label={t("settings.snapshots.enable.label")}
                testAttr="enabled"
                onToggle={() => void applySettingsPatch({ enabled: !settings.enabled })}
              />
            </SettingRow>

            <SettingRow
              label={t("settings.snapshots.shortcut.label")}
              description={t("settings.snapshots.shortcut.active", {
                label: formatSnapShotShortcutLabel(settings.shortcut, platformInfo.isMac),
                shortcut: settings.shortcut,
              })}
            >
              <span data-snapshot-shortcut-status="">
                <StatusPill label={t(shortcutStatusPill.labelKey)} tone={shortcutStatusPill.tone} dot />
              </span>
            </SettingRow>

            <div style={SUBTLE_BOX_STYLE}>
              <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
                <span style={text(12, MUTED)}>{t("settings.snapshots.shortcut.presets")}</span>
                <div role="group" aria-label={t("settings.snapshots.shortcut.presets")} className="goat2-segmented" style={{ flexWrap: "wrap" }}>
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
                      className="goat2-segment"
                    >
                      {formatSnapShotShortcutLabel(preset, platformInfo.isMac)}
                    </button>
                  );
                })}
                </div>
              </div>

              <form {...imeForm}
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
                  aria-label={t("settings.snapshots.shortcut.inputAria")}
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
                  {t("settings.snapshots.shortcut.apply")}
                </button>
              </form>

              {effectiveShortcutError && (
                <div role="alert" data-snapshot-shortcut-error="" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), paddingTop: 2 }}>
                  {effectiveShortcutError}
                </div>
              )}
            </div>

            <SettingRow
              label={t("settings.snapshots.mode.label")}
              description={t("settings.snapshots.mode.description")}
            >
              <select
                data-snapshot-mode-select=""
                aria-label={t("settings.snapshots.mode.label")}
                value={settings.defaultMode}
                disabled={isBusy}
                onChange={(event) => {
                  const value = event.target.value;
                  if (isCaptureMode(value)) void applySettingsPatch({ defaultMode: value });
                }}
                style={{ ...SELECT_STYLE, ...disabledStyle(isBusy) }}
              >
                <option value="interactive">{t("settings.snapshots.mode.interactive")}</option>
                <option value="window">{t("settings.snapshots.mode.window")}</option>
              </select>
            </SettingRow>

            <SettingRow
              label={t("settings.snapshots.context.label")}
              description={t("settings.snapshots.context.description")}
            >
              <ToggleSwitch
                checked={settings.includeAccessibility}
                disabled={isBusy}
                label={t("settings.snapshots.context.toggleAria")}
                testAttr="accessibility"
                onToggle={() => void applySettingsPatch({ includeAccessibility: !settings.includeAccessibility })}
              />
            </SettingRow>

            <SettingRow
              label={t("settings.snapshots.sound.label")}
              description={t("settings.snapshots.sound.description")}
            >
              <ToggleSwitch
                checked={settings.playSound}
                disabled={isBusy}
                label={t("settings.snapshots.sound.label")}
                testAttr="sound"
                onToggle={() => void applySettingsPatch({ playSound: !settings.playSound })}
              />
            </SettingRow>
          </section>
        )}

        {platformInfo.supported && (
          <section aria-label={t("settings.snapshots.test.aria")} data-snapshot-test-card="" style={CARD_STYLE}>
            <CardHeader
              title={t("settings.snapshots.test.title")}
              description={t("settings.snapshots.test.description")}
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
                  {isCapturing ? t("settings.snapshots.test.capturing") : t("settings.snapshots.test.take")}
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
                    aria-label={t("settings.snapshots.feedback.dismissAria")}
                    data-snapshot-dismiss-feedback=""
                    onClick={dismissSnapShotFeedback}
                    style={SECONDARY_BUTTON}
                  >
                    {t("settings.snapshots.feedback.dismiss")}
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
                      {t("settings.snapshots.screenRecording.open")}
                    </button>
                  </div>
                )}
              </div>
            )}

            {ui.lastCapture && (
              <div data-snapshot-last-capture="" style={SUBTLE_BOX_STYLE}>
                <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 10 }}>
                  <span style={{ ...text(12, INK, 500), ...MONO_TEXT }}>{ui.lastCapture.filename}</span>
                  <StatusPill label={formatByteSize(ui.lastCapture.byteLength, locale)} tone="info" />
                  <StatusPill
                    label={
                      ui.lastCapture.mode === "window"
                        ? t("settings.snapshots.mode.window")
                        : ui.lastCapture.mode === "interactive"
                          ? t("settings.snapshots.mode.interactive")
                          : ui.lastCapture.mode
                    }
                    tone="muted"
                  />
                </div>
                {ui.lastCapture.context && (
                  <div style={{ display: "flex", flexDirection: "column", gap: 3, borderTop: `1px solid ${LINE}`, paddingTop: 8 }}>
                    {ui.lastCapture.context.appName && (
                      <span style={text(12, INK)}>
                        <span style={text(12, FAINT)}>{t("settings.snapshots.lastCapture.app")}</span>
                        {ui.lastCapture.context.appName}
                      </span>
                    )}
                    {ui.lastCapture.context.windowTitle && (
                      <span style={text(12, INK)}>
                        <span style={text(12, FAINT)}>{t("settings.snapshots.lastCapture.window")}</span>
                        {ui.lastCapture.context.windowTitle}
                      </span>
                    )}
                    {ui.lastCapture.context.accessibilitySummary && (
                      <span style={text(12, MUTED)}>
                        <span style={text(12, FAINT)}>{t("settings.snapshots.lastCapture.context")}</span>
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

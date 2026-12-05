// Settings › Voice: live host speech capability & installed model status + local dictation preferences.
import { useState, useSyncExternalStore } from "react";
import { hostHttpBase } from "../host/hostHttpBase.ts";
import { useWebLocale, useWebT, webT as translate, type WebLocale } from "../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { SETTINGS_VOICE_PATH } from "./SettingsMode.tsx";
import {
  CARD_STYLE,
  CardHeader,
  MONO_TEXT,
  PAGE_COLUMN,
  PAGE_SHELL,
  SECONDARY_BUTTON,
  SELECT_STYLE,
  SUBTLE_BOX_STYLE,
  SettingRow,
  StatusPill,
  disabledStyle,
} from "./projects/styles.tsx";

export { SETTINGS_VOICE_PATH };

export type VoiceInputLanguage = "auto" | "en" | "ko" | "ja" | "zh";

export interface VoicePreferences {
  readonly language: VoiceInputLanguage;
  readonly pushToTalkEnabled: boolean;
  readonly transcribeAfterStop: boolean;
}

export interface InstalledSpeechModelInfo {
  readonly filename: string;
  readonly sizeBytes: number;
}

export interface SpeechAcceleratorSnapshot {
  readonly gpuAvailable: boolean;
  readonly activeBackend:
    | { readonly kind: "cpu" }
    | { readonly kind: "gpu"; readonly device: string };
  readonly fallbackActive: boolean;
  readonly fallbackReason?: string;
  readonly recentCrashCount: number;
}

export interface SpeechCapabilityStatusPayload {
  readonly backendAttached: boolean;
  readonly state: "ready" | "unavailable";
  readonly reason?: string;
  readonly accelerator: SpeechAcceleratorSnapshot;
  readonly activeSessions: number;
  readonly modelsDir?: string;
  readonly models: ReadonlyArray<InstalledSpeechModelInfo>;
}

export type SpeechStatusStoreState =
  | { readonly phase: "idle" }
  | { readonly phase: "loading"; readonly previous: SpeechCapabilityStatusPayload | null }
  | { readonly phase: "offline" }
  | { readonly phase: "loaded"; readonly status: SpeechCapabilityStatusPayload }
  | { readonly phase: "error"; readonly message: string; readonly previous: SpeechCapabilityStatusPayload | null };

const VOICE_PREFS_STORAGE_KEY = "goat2:voice-preferences:v1";

const DEFAULT_VOICE_PREFERENCES: VoicePreferences = {
  language: "auto",
  pushToTalkEnabled: false,
  transcribeAfterStop: true,
};

function isVoiceInputLanguage(value: unknown): value is VoiceInputLanguage {
  return value === "auto" || value === "en" || value === "ko" || value === "ja" || value === "zh";
}

export function readVoicePreferences(): VoicePreferences {
  if (typeof window === "undefined") return DEFAULT_VOICE_PREFERENCES;
  try {
    const raw = window.localStorage.getItem(VOICE_PREFS_STORAGE_KEY);
    if (!raw) return DEFAULT_VOICE_PREFERENCES;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      return DEFAULT_VOICE_PREFERENCES;
    }
    const record = parsed as Record<string, unknown>;
    return {
      language: isVoiceInputLanguage(record["language"]) ? record["language"] : "auto",
      pushToTalkEnabled:
        typeof record["pushToTalkEnabled"] === "boolean"
          ? record["pushToTalkEnabled"]
          : DEFAULT_VOICE_PREFERENCES.pushToTalkEnabled,
      transcribeAfterStop:
        typeof record["transcribeAfterStop"] === "boolean"
          ? record["transcribeAfterStop"]
          : DEFAULT_VOICE_PREFERENCES.transcribeAfterStop,
    };
  } catch {
    return DEFAULT_VOICE_PREFERENCES;
  }
}

export function writeVoicePreferences(prefs: VoicePreferences): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(VOICE_PREFS_STORAGE_KEY, JSON.stringify(prefs));
  } catch {
    // Ignore storage quota or private-mode errors.
  }
}

function resolveHostToken(): string | null {
  if (typeof window === "undefined") return null;
  const fromPreload = window.goat2Host?.token;
  if (typeof fromPreload === "string" && fromPreload.length > 0) {
    return fromPreload;
  }
  const fromQuery = new URLSearchParams(window.location.search).get("token");
  return fromQuery && fromQuery.length > 0 ? fromQuery : null;
}

function isSpeechStatusPayload(value: unknown): value is SpeechCapabilityStatusPayload {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const r = value as Record<string, unknown>;
  if (typeof r["backendAttached"] !== "boolean") return false;
  if (r["state"] !== "ready" && r["state"] !== "unavailable") return false;
  if (typeof r["activeSessions"] !== "number") return false;
  if (r["modelsDir"] !== undefined && typeof r["modelsDir"] !== "string") return false;
  if (!Array.isArray(r["models"])) return false;
  if (typeof r["accelerator"] !== "object" || r["accelerator"] === null) return false;
  return true;
}

export async function fetchSpeechStatus(
  fetchImpl: typeof fetch = fetch,
): Promise<{ readonly kind: "offline" } | { readonly kind: "ok"; readonly status: SpeechCapabilityStatusPayload }> {
  const base = hostHttpBase();
  if (!base) {
    return { kind: "offline" };
  }
  const token = resolveHostToken();
  const headers: Record<string, string> = { Accept: "application/json" };
  if (token) {
    headers["Authorization"] = `Bearer ${token}`;
  }
  const response = await fetchImpl(`${base}/api/speech/status`, {
    method: "GET",
    headers,
  });
  if (!response.ok) {
    throw new Error(translate("settings.voice.statusRequestFailed", { status: response.status }));
  }
  const json: unknown = await response.json();
  if (!isSpeechStatusPayload(json)) {
    throw new Error(translate("settings.voice.statusInvalidPayload"));
  }
  return { kind: "ok", status: json };
}

let statusSnapshot: SpeechStatusStoreState = { phase: "idle" };
let inFlightRefresh: Promise<void> | null = null;
const statusListeners = new Set<() => void>();

function notifyStatusListeners(): void {
  for (const listener of statusListeners) {
    listener();
  }
}

export function refreshSpeechStatus(fetchImpl: typeof fetch = fetch): Promise<void> {
  if (inFlightRefresh !== null) return inFlightRefresh;
  const previous =
    statusSnapshot.phase === "loaded"
      ? statusSnapshot.status
      : statusSnapshot.phase === "loading" || statusSnapshot.phase === "error"
        ? statusSnapshot.previous
        : null;
  statusSnapshot = { phase: "loading", previous };
  notifyStatusListeners();

  inFlightRefresh = fetchSpeechStatus(fetchImpl)
    .then((result) => {
      statusSnapshot =
        result.kind === "offline"
          ? { phase: "offline" }
          : { phase: "loaded", status: result.status };
    })
    .catch((err: unknown) => {
      statusSnapshot = {
        phase: "error",
        message: err instanceof Error ? err.message : String(err),
        previous,
      };
    })
    .finally(() => {
      inFlightRefresh = null;
      notifyStatusListeners();
    });

  return inFlightRefresh;
}

export function resetSpeechStatusForTest(): void {
  statusSnapshot = { phase: "idle" };
  inFlightRefresh = null;
  notifyStatusListeners();
}

function subscribeSpeechStatus(listener: () => void): () => void {
  statusListeners.add(listener);
  if (statusSnapshot.phase === "idle" && inFlightRefresh === null) {
    void refreshSpeechStatus();
  }
  return () => {
    statusListeners.delete(listener);
  };
}

function getSpeechStatusSnapshot(): SpeechStatusStoreState {
  return statusSnapshot;
}

export function useSpeechStatus(): SpeechStatusStoreState {
  return useSyncExternalStore(
    subscribeSpeechStatus,
    getSpeechStatusSnapshot,
    () => ({ phase: "idle" }),
  );
}

function formatByteSize(bytes: number, locale: WebLocale): string {
  const fixed = (value: number, digits: number) =>
    new Intl.NumberFormat(locale, { minimumFractionDigits: digits, maximumFractionDigits: digits, useGrouping: false }).format(value);
  if (bytes < 1024) return `${new Intl.NumberFormat(locale, { useGrouping: false }).format(bytes)} B`;
  if (bytes < 1024 * 1024) return `${fixed(bytes / 1024, 1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${fixed(bytes / (1024 * 1024), 1)} MB`;
  return `${fixed(bytes / (1024 * 1024 * 1024), 2)} GB`;
}

function defaultPushToTalkShortcut(): string {
  if (typeof navigator !== "undefined" && /mac/i.test(navigator.platform ?? "")) {
    return "⌥ Space";
  }
  return "Alt + Space";
}

export function VoiceMicIcon({ size = 16 }: { readonly size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      style={{ flexShrink: 0 }}
    >
      <rect x="9" y="3" width="6" height="11" rx="3" />
      <path d="M5 11a7 7 0 0 0 14 0" />
      <path d="M12 18v3" />
      <path d="M8.5 21h7" />
    </svg>
  );
}

function ToggleSwitch({
  checked,
  label,
  dataAttr,
  onToggle,
}: {
  readonly checked: boolean;
  readonly label: string;
  readonly dataAttr: string;
  readonly onToggle: () => void;
}) {
  const webT = useWebT();
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      data-voice-toggle={dataAttr}
      onClick={onToggle}
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: 8,
        backgroundColor: "transparent",
        border: "none",
        cursor: "pointer",
        padding: 0,
      }}
    >
      <span style={text(12, checked ? INK : MUTED)}>
        {checked ? webT("settings.voice.toggleOn") : webT("settings.voice.toggleOff")}
      </span>
      <span
        aria-hidden="true"
        style={{
          position: "relative",
          display: "inline-flex",
          alignItems: "center",
          width: 34,
          height: 20,
          borderRadius: 999,
          backgroundColor: checked
            ? "var(--goat2-ink, #1A1A1A)"
            : "var(--goat2-border-strong, #DADADA)",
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

export function VoiceSettingsMain() {
  const webT = useWebT();
  const locale = useWebLocale();
  const statusState = useSpeechStatus();
  const [prefs, setPrefs] = useState<VoicePreferences>(() => readVoicePreferences());

  const updatePrefs = (patch: Partial<VoicePreferences>) => {
    setPrefs((current) => {
      const next: VoicePreferences = { ...current, ...patch };
      writeVoicePreferences(next);
      return next;
    });
  };

  const payload =
    statusState.phase === "loaded"
      ? statusState.status
      : statusState.phase === "loading" || statusState.phase === "error"
        ? statusState.previous
        : null;
  const isRefreshing = statusState.phase === "loading";
  const isEngineReady =
    payload !== null && payload.state === "ready" && payload.backendAttached;

  const statusPill = (() => {
    if (statusState.phase === "loading" && payload === null) {
      return <StatusPill label={webT("settings.voice.statusChecking")} tone="info" dot />;
    }
    if (statusState.phase === "offline") {
      return <StatusPill label={webT("settings.voice.statusOffline")} tone="muted" dot />;
    }
    if (isEngineReady) {
      return <StatusPill label={webT("settings.voice.statusReady")} tone="ready" dot />;
    }
    return <StatusPill label={webT("settings.voice.statusUnavailable")} tone="muted" dot />;
  })();

  const engineDetail = (() => {
    if (statusState.phase === "offline") {
      return webT("settings.voice.engineOfflineDetail");
    }
    if (statusState.phase === "error" && payload === null) {
      return statusState.message;
    }
    if (payload) {
      if (payload.state === "ready" && payload.backendAttached) {
        return webT("settings.voice.engineReadyDetail");
      }
      return payload.reason ?? webT("settings.voice.engineUnavailableDefault");
    }
    return webT("settings.voice.statusChecking");
  })();

  const acceleratorLabel = payload
    ? payload.accelerator.activeBackend.kind === "gpu"
      ? webT("settings.voice.acceleratorGpu", { device: payload.accelerator.activeBackend.device })
      : webT("settings.voice.acceleratorCpu")
    : null;

  const installedModels = payload?.models ?? [];
  const modelsCountLabel =
    installedModels.length === 1
      ? webT("settings.voice.modelsCountOne")
      : webT("settings.voice.modelsCountOther", { count: installedModels.length });

  return (
    <div data-settings-page="voice" style={PAGE_SHELL}>
      <div style={PAGE_COLUMN}>
        <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.voice.title")}</h1>
          <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("settings.voice.subtitle")}</p>
        </header>

        {/* Local speech engine status */}
        <section
          aria-label={webT("settings.voice.engineTitle")}
          data-voice-engine-card=""
          style={CARD_STYLE}
        >
          <CardHeader
            title={webT("settings.voice.engineTitle")}
            description={webT("settings.voice.engineSubtitle")}
            action={
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                {statusPill}
                <button
                  type="button"
                  data-voice-refresh=""
                  disabled={isRefreshing}
                  onClick={() => void refreshSpeechStatus()}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(isRefreshing) }}
                >
                  {isRefreshing
                    ? webT("settings.voice.refreshing")
                    : webT("settings.voice.refresh")}
                </button>
              </div>
            }
          />

          <div role="status" data-voice-engine-detail="" style={SUBTLE_BOX_STYLE}>
            <span style={text(12, MUTED)}>{engineDetail}</span>
            {payload && (
              <div
                style={{
                  display: "flex",
                  flexWrap: "wrap",
                  alignItems: "center",
                  gap: 12,
                  borderTop: `1px solid ${LINE}`,
                  paddingTop: 8,
                }}
              >
                {acceleratorLabel && (
                  <span style={text(12, INK)}>
                    <span style={text(12, FAINT)}>{webT("settings.voice.acceleratorLabel")}: </span>
                    {acceleratorLabel}
                  </span>
                )}
                {payload.accelerator.fallbackActive && (
                  <StatusPill label={webT("settings.voice.fallbackBadge")} tone="warn" dot />
                )}
                <span style={text(12, INK)}>
                  <span style={text(12, FAINT)}>
                    {webT("settings.voice.activeSessionsLabel")}:{" "}
                  </span>
                  {payload.activeSessions}
                </span>
              </div>
            )}
          </div>
        </section>

        {/* Local speech models */}
        <section
          aria-label={webT("settings.voice.modelsTitle")}
          data-voice-models-card=""
          style={CARD_STYLE}
        >
          <CardHeader
            title={webT("settings.voice.modelsTitle")}
            description={webT("settings.voice.modelsSubtitle")}
            action={
              <StatusPill
                label={modelsCountLabel}
                tone={installedModels.length > 0 ? "ready" : "muted"}
              />
            }
          />

          {payload?.modelsDir && payload.modelsDir.trim().length > 0 && (
            <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
              <span style={text(11, FAINT)}>{webT("settings.voice.modelsDirLabel")}</span>
              <span data-voice-models-dir="" style={{ ...text(12, MUTED), ...MONO_TEXT }}>
                {payload.modelsDir}
              </span>
            </div>
          )}

          {installedModels.length === 0 ? (
            <div data-voice-models-empty="" style={SUBTLE_BOX_STYLE}>
              <div style={text(13, INK, 500)}>{webT("settings.voice.modelsEmptyTitle")}</div>
              <div style={text(12, MUTED)}>{webT("settings.voice.modelsEmptyDetail")}</div>
            </div>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              {installedModels.map((model) => (
                <div
                  key={model.filename}
                  data-voice-model-row={model.filename}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 12,
                    padding: "8px 12px",
                    borderRadius: 8,
                    border: `1px solid ${LINE}`,
                    backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                  }}
                >
                  <span style={{ ...text(13, INK, 500), ...MONO_TEXT }}>{model.filename}</span>
                  <span style={{ ...text(12, MUTED), ...MONO_TEXT }}>
                    {formatByteSize(model.sizeBytes, locale)}
                  </span>
                </div>
              ))}
            </div>
          )}
        </section>

        {/* Voice dictation preferences — only interactive when a local speech engine is attached */}
        {isEngineReady ? (
          <section
            aria-label={webT("settings.voice.preferencesTitle")}
            data-voice-preferences-card=""
            style={CARD_STYLE}
          >
            <CardHeader
              title={webT("settings.voice.preferencesTitle")}
              description={webT("settings.voice.preferencesSubtitle")}
            />

            <SettingRow
              first
              label={webT("settings.voice.languageLabel")}
              description={webT("settings.voice.languageDescription")}
            >
              <select
                aria-label={webT("settings.voice.languageLabel")}
                data-voice-language-select=""
                value={prefs.language}
                onChange={(event) => {
                  const value = event.target.value;
                  if (isVoiceInputLanguage(value)) {
                    updatePrefs({ language: value });
                  }
                }}
                style={SELECT_STYLE}
              >
                <option value="auto">{webT("settings.voice.languageAuto")}</option>
                <option value="en">{webT("settings.voice.languageEn")}</option>
                <option value="ko">{webT("settings.voice.languageKo")}</option>
                <option value="ja">{webT("settings.voice.languageJa")}</option>
                <option value="zh">{webT("settings.voice.languageZh")}</option>
              </select>
            </SettingRow>

            <SettingRow
              label={webT("settings.voice.pushToTalkLabel")}
              description={webT("settings.voice.pushToTalkDescription")}
            >
              {prefs.pushToTalkEnabled && (
                <span
                  aria-label={webT("settings.voice.pushToTalkShortcutLabel")}
                  data-voice-ptt-shortcut=""
                  style={{
                    border: "1px solid var(--goat2-border-strong, #DADADA)",
                    borderRadius: 6,
                    padding: "2px 7px",
                    backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                    ...text(11, MUTED, 500),
                    ...MONO_TEXT,
                  }}
                >
                  {defaultPushToTalkShortcut()}
                </span>
              )}
              <ToggleSwitch
                checked={prefs.pushToTalkEnabled}
                label={webT("settings.voice.pushToTalkLabel")}
                dataAttr="push-to-talk"
                onToggle={() => updatePrefs({ pushToTalkEnabled: !prefs.pushToTalkEnabled })}
              />
            </SettingRow>

            <SettingRow
              label={webT("settings.voice.transcribeAfterStopLabel")}
              description={webT("settings.voice.transcribeAfterStopDescription")}
            >
              <ToggleSwitch
                checked={prefs.transcribeAfterStop}
                label={webT("settings.voice.transcribeAfterStopLabel")}
                dataAttr="transcribe-after-stop"
                onToggle={() => updatePrefs({ transcribeAfterStop: !prefs.transcribeAfterStop })}
              />
            </SettingRow>
          </section>
        ) : (
          <section
            aria-label={webT("settings.voice.preferencesTitle")}
            data-voice-unavailable-notice=""
            role="note"
            style={CARD_STYLE}
          >
            <CardHeader title={webT("settings.voice.preferencesTitle")} />
            <div style={SUBTLE_BOX_STYLE}>
              <div style={text(13, INK, 500)}>
                {webT("settings.voice.preferencesUnavailableTitle")}
              </div>
              <div style={text(12, MUTED)}>
                {webT("settings.voice.preferencesUnavailableDetail")}
              </div>
            </div>
          </section>
        )}
      </div>
    </div>
  );
}

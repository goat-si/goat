// Settings › Voice: live host speech capability & installed model status + local dictation preferences.
import type { LiveVoiceCapabilitiesSnapshot, LiveVoiceTransportKind } from "@goat2/contracts-rs";
import { useRef, useState, useSyncExternalStore, type CSSProperties } from "react";
import "../i18n/groups/settings.ts";
import { useCopyFeedback, writeClipboardText } from "../bot-home/useCopyFeedback.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { useWebLocale, useWebT, webT as translate, type WebLocale } from "../i18n/index.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import {
  isVoiceInputLanguage,
  readVoicePreferences,
  useVoicePreferences,
  writeVoicePreferences,
  type VoicePreferences,
} from "../voice/voicePreferences.ts";
import {
  isLiveVoiceTransportPreference,
  LIVE_VOICE_CHOICES,
  readLiveVoicePreferences,
  useLiveVoicePreferences,
  writeLiveVoicePreferences,
  type LiveVoicePreferences,
} from "../voice/liveVoicePreferences.ts";
import {
  getLiveVoiceByokConfigSnapshot,
  refreshLiveVoiceByokConfig,
  resetLiveVoiceByokConfigForTest,
  useLiveVoiceByokConfig,
} from "../voice/liveVoiceByokApi.ts";
import {
  getLiveVoiceCapabilitiesSnapshot,
  liveV2DescriptorOf,
  liveV2Usable,
  refreshLiveVoiceCapabilities,
  resetLiveVoiceCapabilitiesForTest,
  useLiveVoiceCapabilities,
} from "../voice/liveVoiceCapabilities.ts";
import { pickLiveV2Transport } from "../voice/liveVoiceV2.ts";
import { canCopyDictationHiddenFromHistory } from "../voice/dictationPasteHandoff.ts";
import { SETTINGS_VOICE_PATH } from "./SettingsMode.tsx";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { LiveVoiceByokCard, isLiveVoiceByokCardVisible } from "./LiveVoiceByokCard.tsx";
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
export { readVoicePreferences, writeVoicePreferences };
export type { VoiceInputLanguage, VoicePreferences } from "../voice/voicePreferences.ts";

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
  readonly liveVoice?: LiveVoiceCapabilitiesSnapshot;
}

export type SpeechStatusStoreState =
  | { readonly phase: "idle" }
  | { readonly phase: "loading"; readonly previous: SpeechCapabilityStatusPayload | null }
  | { readonly phase: "offline" }
  | { readonly phase: "loaded"; readonly status: SpeechCapabilityStatusPayload }
  | { readonly phase: "error"; readonly message: string; readonly previous: SpeechCapabilityStatusPayload | null };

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
  const token = hostAuthToken();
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
      // The status names only the v1 connections. On a host that has Live at all, the capabilities store is
      // asked once for the rest (the v2 descriptor has its own route), so the Live card shows what can be used.
      if (result.kind === "ok" && result.status.liveVoice && getLiveVoiceCapabilitiesSnapshot().phase === "idle") {
        void refreshLiveVoiceCapabilities(fetchImpl);
      }
      if (result.kind === "ok" && result.status.liveVoice && getLiveVoiceByokConfigSnapshot().phase === "idle") {
        void refreshLiveVoiceByokConfig(fetchImpl);
      }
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
  resetLiveVoiceByokConfigForTest();
  stopEndpointWatch?.();
  stopEndpointWatch = null;
  resetLiveVoiceCapabilitiesForTest();
  notifyStatusListeners();
}

// The desktop window loads before the local host is ready and is not reloaded for it (P4-A): read the status again
// whenever the host's endpoint changes, so an "offline" answer from before the host was up does not stay.
let stopEndpointWatch: (() => void) | null = null;
function watchHostEndpoint(): void {
  if (stopEndpointWatch !== null) return;
  stopEndpointWatch = subscribeDesktopHostEndpoint(() => {
    if (statusListeners.size === 0) {
      statusSnapshot = { phase: "idle" };
      return;
    }
    void (inFlightRefresh ?? Promise.resolve()).then(() => refreshSpeechStatus());
  });
}

function subscribeSpeechStatus(listener: () => void): () => void {
  watchHostEndpoint();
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

// Installed models sit inside the "Local speech models" card, so they share one recessed tray with hairline row
// dividers (DESIGN.md NO 6: never a bordered box per row inside a card).
const MODELS_TRAY_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle))",
  overflow: "hidden",
};

const MODELS_TRAY_DIVIDER = "var(--hairline-width, 1px) solid var(--border-subtle, var(--goat2-border))";

const MODELS_TRAY_EMPTY_STYLE: CSSProperties = {
  ...MODELS_TRAY_STYLE,
  gap: 4,
  padding: "10px 12px",
};

function defaultPushToTalkShortcut(): string {
  if (typeof navigator !== "undefined" && /mac/i.test(navigator.platform ?? "")) {
    return "⌥ Space";
  }
  return "Alt + Space";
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

export function VoiceSettingsMain({ embedded = false }: { readonly embedded?: boolean | undefined } = {}) {
  const webT = useWebT();
  const locale = useWebLocale();
  const statusState = useSpeechStatus();
  const liveCapsState = useLiveVoiceCapabilities();
  const byokState = useLiveVoiceByokConfig();
  const engineRef = useRef<HTMLElement | null>(null);
  const dirCopy = useCopyFeedback();
  const [dirCopyFailed, setDirCopyFailed] = useState<string | null>(null);
  const dirCopyAttemptRef = useRef(0);
  // Shared with the composer's voice control; a change in another tab shows up here too.
  const prefs = useVoicePreferences();
  const livePrefs = useLiveVoicePreferences();
  const explicitLiveCaps =
    liveCapsState.phase === "loaded"
      ? liveCapsState.capabilities
      : liveCapsState.phase === "loading" || liveCapsState.phase === "error"
        ? liveCapsState.previous
        : null;
  const payload =
    statusState.phase === "loaded"
      ? statusState.status
      : statusState.phase === "loading" || statusState.phase === "error"
        ? statusState.previous
        : null;
  const liveCaps = explicitLiveCaps ?? payload?.liveVoice ?? null;
  // The host's Live v2 descriptor comes from its own route; the capabilities store loads it with the v1 answer.
  const liveV2 = liveV2DescriptorOf(liveCapsState);
  // A connection can be used on either wire: its v1 entry is available, or the v2 descriptor offers its twin.
  // A host that offers Live only on v2 (Gemini alone, for one) still gets its connection and voice controls.
  const liveTransportAvailable = (transport: LiveVoiceTransportKind) =>
    liveCaps?.transports.some((entry) => entry.transport === transport && entry.available) === true ||
    pickLiveV2Transport(transport, liveV2) !== null;
  const geminiLiveOffered = pickLiveV2Transport("gemini_live", liveV2) === "gemini_pcm";
  const grokLiveOffered = pickLiveV2Transport("grok_live", liveV2) === "xai_pcm";
  const hasLiveTransportAvailable =
    liveCaps !== null &&
    (liveCaps.transports.some((entry) => entry.available) || liveV2Usable(liveV2));
  const canCopyDictation = canCopyDictationHiddenFromHistory();
  const availableVoices =
    liveCaps?.transports.find((entry) => entry.voices.length > 0)?.voices ?? LIVE_VOICE_CHOICES;

  const updatePrefs = (patch: Partial<VoicePreferences>) => {
    writeVoicePreferences({ ...readVoicePreferences(), ...patch });
  };
  const updateLivePrefs = (patch: Partial<LiveVoicePreferences>) => {
    writeLiveVoicePreferences({ ...readLiveVoicePreferences(), ...patch });
  };

  const isRefreshing = statusState.phase === "loading";
  // A provider key card that failed or was offline comes back with the same press.
  const recheck = () => {
    void refreshSpeechStatus();
    if (byokState.phase === "error" || byokState.phase === "offline") void refreshLiveVoiceByokConfig();
  };
  const copyModelsDir = (path: string) => {
    const attempt = ++dirCopyAttemptRef.current;
    setDirCopyFailed(null);
    dirCopy.run(() =>
      writeClipboardText(path).catch((err: unknown) => {
        if (attempt === dirCopyAttemptRef.current) setDirCopyFailed(path);
        throw err;
      }),
    );
  };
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
    <div
      data-settings-page="voice"
      style={embedded ? { ...PAGE_SHELL, overflow: "visible", flex: "none" } : PAGE_SHELL}
    >
      <div style={embedded ? { ...PAGE_COLUMN, padding: "8px min(28px, 5vw) 24px" } : PAGE_COLUMN}>
        <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          {embedded ? (
            <h2 style={{ ...text(18, INK, 600), margin: 0 }}>{webT("settings.voice.title")}</h2>
          ) : (
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.voice.title")}</h1>
          )}
          <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("settings.voice.subtitle")}</p>
        </header>

        {/* Local speech engine status */}
        <section
          ref={engineRef}
          tabIndex={-1}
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
                  onClick={recheck}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(isRefreshing) }}
                >
                  {isRefreshing
                    ? webT("settings.voice.refreshing")
                    : webT("settings.voice.refresh")}
                </button>
              </div>
            }
          />

          {statusState.phase === "error" ? (
            <div
              data-voice-engine-error=""
              style={{ ...SUBTLE_BOX_STYLE, alignItems: "center", flexDirection: "row", flexWrap: "wrap", justifyContent: "space-between" }}
            >
              <div role="alert" style={{ display: "flex", flex: "1 1 220px", flexDirection: "column", gap: 2, minWidth: 0 }}>
                <span style={text(12, "var(--goat2-danger, var(--signal-danger))", 500)}>
                  {webT("settings.voice.statusCheckFailed")}
                </span>
                <span style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}><HostErrorText message={statusState.message} /></span>
              </div>
              <button
                type="button"
                data-voice-engine-retry=""
                onClick={() => {
                  // The alert goes away while the check runs: keep the keyboard in this card.
                  engineRef.current?.focus({ preventScroll: true });
                  recheck();
                }}
                style={SECONDARY_BUTTON}
              >
                {webT("status.action.retry")}
              </button>
            </div>
          ) : null}

          {statusState.phase === "error" && payload === null ? null : (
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
          )}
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
              <span style={text(12, FAINT)}>{webT("settings.voice.modelsDirLabel")}</span>
              <div style={{ display: "flex", alignItems: "center", gap: 8, justifyContent: "space-between" }}>
                <span data-voice-models-dir="" style={{ ...text(12, MUTED), ...MONO_TEXT, minWidth: 0 }}>
                  {payload.modelsDir}
                </span>
                <button
                  type="button"
                  data-voice-models-dir-copy=""
                  onClick={() => copyModelsDir(payload.modelsDir ?? "")}
                  style={SECONDARY_BUTTON}
                >
                  <span aria-live="polite">
                    {dirCopy.state === "copied"
                      ? webT("settings.voice.modelsDirCopied")
                      : webT("settings.voice.modelsDirCopy")}
                  </span>
                </button>
              </div>
              {dirCopyFailed === payload.modelsDir ? (
                <div
                  role="alert"
                  data-voice-models-dir-copy-failed=""
                  style={text(12, "var(--goat2-danger, var(--signal-danger))")}
                >
                  {webT("settings.voice.modelsDirCopyFailed")}
                </div>
              ) : null}
            </div>
          )}

          {installedModels.length === 0 ? (
            <div data-voice-models-empty="" style={MODELS_TRAY_EMPTY_STYLE}>
              <div style={text(13, INK, 500)}>{webT("settings.voice.modelsEmptyTitle")}</div>
              <div style={text(12, MUTED)}>{webT("settings.voice.modelsEmptyDetail")}</div>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 8, paddingTop: 6 }}>
                <button
                  type="button"
                  data-voice-models-refresh=""
                  disabled={isRefreshing}
                  onClick={recheck}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(isRefreshing) }}
                >
                  {isRefreshing ? webT("settings.voice.refreshing") : webT("settings.voice.modelsRefresh")}
                </button>
                {isLiveVoiceByokCardVisible(byokState) ? (
                  <button
                    type="button"
                    data-voice-models-provider-keys=""
                    onClick={(event) => {
                      const card = event.currentTarget
                        .closest('[data-settings-page="voice"]')
                        ?.querySelector<HTMLElement>("[data-voice-live-byok-card]");
                      card?.scrollIntoView({ block: "start" });
                      card?.focus({ preventScroll: true });
                    }}
                    style={SECONDARY_BUTTON}
                  >
                    {webT("settings.voice.modelsProviderKeys")}
                  </button>
                ) : null}
              </div>
            </div>
          ) : (
            <div data-voice-models-list="" style={MODELS_TRAY_STYLE}>
              {installedModels.map((model, index) => (
                <div
                  key={model.filename}
                  data-voice-model-row={model.filename}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 12,
                    padding: "9px 12px",
                    borderTop: index === 0 ? "none" : MODELS_TRAY_DIVIDER,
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
                    borderRadius: "var(--radius-mark)",
                    padding: "2px 7px",
                    backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                    ...text(12, MUTED, 500),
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

        {/* Unified Realtime Live Voice (`Thread Live` vs `Bot Live`, BYOS / BYOK / Composable) */}
        <section
          aria-label={webT("settings.voice.live.title")}
          data-voice-live-card=""
          style={CARD_STYLE}
        >
          <CardHeader
            title={webT("settings.voice.live.title")}
            description={webT("settings.voice.live.subtitle")}
            action={
              <button
                type="button"
                data-voice-live-refresh=""
                disabled={liveCapsState.phase === "loading"}
                onClick={() => void refreshLiveVoiceCapabilities()}
                style={{
                  ...SECONDARY_BUTTON,
                  ...disabledStyle(liveCapsState.phase === "loading"),
                }}
              >
                {liveCapsState.phase === "loading"
                  ? webT("settings.voice.refreshing")
                  : webT("settings.voice.refresh")}
              </button>
            }
          />

          <div data-voice-live-oauth-guard="" style={SUBTLE_BOX_STYLE}>
            <span style={text(12, INK, 500)}>{webT("settings.voice.live.oauthGuardTitle")}</span>
            <span style={text(12, MUTED)}>{webT("settings.voice.live.oauthGuardDetail")}</span>
            {liveCaps ? (
              <div
                style={{
                  display: "flex",
                  flexWrap: "wrap",
                  gap: 8,
                  borderTop: `1px solid ${LINE}`,
                  paddingTop: 8,
                }}
              >
                {liveCaps.transports.map((entry) => (
                  <StatusPill
                    key={entry.transport}
                    label={
                      entry.transport === "codex_webrtc_v3_byos"
                        ? webT("settings.voice.live.transportByos")
                        : entry.transport === "byok_realtime"
                          ? webT("settings.voice.live.transportByok")
                          : webT("settings.voice.live.transportComposable")
                    }
                    tone={entry.available ? "ready" : "muted"}
                    dot
                  />
                ))}
              </div>
            ) : null}
          </div>

          {hasLiveTransportAvailable ? (
            <>
              <SettingRow
                first
                label={webT("settings.voice.live.transportLabel")}
                description={webT("settings.voice.live.transportDescription")}
              >
                <select
                  aria-label={webT("settings.voice.live.transportLabel")}
                  data-voice-live-transport-select=""
                  value={livePrefs.liveTransport}
                  onChange={(event) => {
                    const value = event.target.value;
                    if (isLiveVoiceTransportPreference(value)) {
                      updateLivePrefs({ liveTransport: value });
                    }
                  }}
                  style={SELECT_STYLE}
                >
                  <option value="auto">{webT("settings.voice.live.transportAuto")}</option>
                  <option value="codex_webrtc_v3_byos" disabled={!liveTransportAvailable("codex_webrtc_v3_byos")}>
                    {webT("settings.voice.live.transportByos")}
                  </option>
                  <option value="byok_realtime" disabled={!liveTransportAvailable("byok_realtime")}>
                    {webT("settings.voice.live.transportByok")}
                  </option>
                  <option value="composable_pipeline" disabled={!liveTransportAvailable("composable_pipeline")}>
                    {webT("settings.voice.live.transportComposable")}
                  </option>
                  {/* A paid provider is never picked by "Auto": it is listed only where the host offers it. */}
                  {geminiLiveOffered ? (
                    <option value="gemini_live" data-voice-live-gemini="">
                      {webT("settings.voice.live.transportGemini")}
                    </option>
                  ) : null}
                  {grokLiveOffered ? (
                    <option value="grok_live" data-voice-live-grok="">
                      {webT("settings.voice.live.transportGrok")}
                    </option>
                  ) : null}
                </select>
              </SettingRow>

              <SettingRow
                label={webT("settings.voice.live.voiceLabel")}
                description={webT("settings.voice.live.voiceDescription")}
              >
                <select
                  aria-label={webT("settings.voice.live.voiceLabel")}
                  data-voice-live-voice-select=""
                  value={livePrefs.liveVoice}
                  onChange={(event) => updateLivePrefs({ liveVoice: event.target.value })}
                  style={SELECT_STYLE}
                >
                  {availableVoices.map((voiceName) => (
                    <option key={voiceName} value={voiceName}>
                      {voiceName}
                    </option>
                  ))}
                </select>
              </SettingRow>

              <SettingRow
                label={webT("settings.voice.live.bargeInLabel")}
                description={webT("settings.voice.live.bargeInDescription")}
              >
                <ToggleSwitch
                  checked={livePrefs.liveBargeInEnabled}
                  label={webT("settings.voice.live.bargeInLabel")}
                  dataAttr="live-barge-in"
                  onToggle={() =>
                    updateLivePrefs({ liveBargeInEnabled: !livePrefs.liveBargeInEnabled })
                  }
                />
              </SettingRow>

            </>
          ) : null}

          {canCopyDictation ? (
            <SettingRow
              label={webT("settings.voice.live.stealthPasteLabel")}
              description={webT("settings.voice.live.stealthPasteDescription")}
            >
              <ToggleSwitch
                checked={livePrefs.stealthPasteHandoff}
                label={webT("settings.voice.live.stealthPasteLabel")}
                dataAttr="stealth-paste-handoff"
                onToggle={() =>
                  updateLivePrefs({ stealthPasteHandoff: !livePrefs.stealthPasteHandoff })
                }
              />
            </SettingRow>
          ) : null}
        </section>

        <LiveVoiceByokCard />
      </div>
    </div>
  );
}

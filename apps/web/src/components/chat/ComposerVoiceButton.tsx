import { webT } from "../../i18n/index.ts";
// Seam: replaces v1 apps/web/src/components/chat/ComposerVoiceButton.tsx with an honest,
// accessible GOAT 2 microphone button wired to GET /api/speech/status & POST /api/speech/transcribe.
// When the host has a speech engine but no model yet (status `catalog`), the button opens the voice model dialog, and a
// right-click always does (GOAT 1's mic context menu "Manage voice models", ComposerVoiceButton.tsx:129-143 @ 916b5ccc1b2).
import { useId, useState, useSyncExternalStore } from "react";
import type { EnvironmentId } from "@goat2/contracts";
import { subscribeDesktopHostEndpoint } from "../../host/desktopHostEndpoint.ts";
import { hostAuthToken, hostHttpBase } from "../../host/hostHttpBase.ts";
import { useWebT } from "../../i18n/index.ts";
import { deferredDialog } from "../../deferredDialog.ts";
import type { VoiceModelDialogProps } from "../../speech/VoiceModelDialog.tsx";

// The microphone only needs speech status until the person opens model management.
const VoiceModelDialog = deferredDialog<VoiceModelDialogProps>(
  () => import("../../speech/VoiceModelDialog.tsx").then((m) => m.VoiceModelDialog),
  (props) => props.open,
  (props) => props.onOpenChange(false),
);

export interface ComposerSpeechCapability {
  readonly backendAttached: boolean;
  readonly state: "ready" | "unavailable";
  readonly reason?: string;
  /** The host manages local speech models (GET /api/speech/catalog). */
  readonly catalog?: boolean;
  /** The host has its speech engine (the bundled speech helper). */
  readonly helperAvailable?: boolean;
  /** The host is downloading or checking a model; the status is read again until it is done. */
  readonly downloading?: boolean;
}

export interface SpeechTranscribeRequest {
  readonly audioBase64: string;
  readonly sampleRateHz: number;
  readonly locale?: string;
  readonly signal?: AbortSignal;
}

export type SpeechTranscribeResponse =
  | {
      readonly ok: true;
      readonly text: string;
      readonly accelerator: string;
      readonly fallbackActive: boolean;
      readonly totalBytes: number;
    }
  | {
      readonly ok: false;
      readonly code: string;
      readonly message: string;
    };

export interface ComposerVoiceButtonProps {
  readonly disabled?: boolean;
  readonly onClick: () => void;
  readonly speechStatusOverride?: ComposerSpeechCapability | null;
  readonly environmentSpeech?: {
    readonly label: string;
    readonly selected: boolean;
    readonly destinations: ReadonlyArray<{ readonly environmentId: EnvironmentId; readonly label: string }>;
    readonly enable: (id: EnvironmentId) => void;
    readonly disable: () => void;
    readonly environmentId: EnvironmentId;
    readonly canManage: boolean;
    readonly streamingAvailable: boolean;
    readonly transcribeAfterStop: boolean;
    readonly setTranscribeAfterStop: (value: boolean) => void;
    readonly resolveContext: (id: EnvironmentId) => Promise<unknown>;
  };
}

type ComposerSpeechProbeState =
  | { readonly phase: "idle" }
  | { readonly phase: "loading" }
  | { readonly phase: "resolved"; readonly capability: ComposerSpeechCapability };

const UNAVAILABLE_CAPABILITY: ComposerSpeechCapability = {
  backendAttached: false,
  state: "unavailable",
};

function parseCapability(raw: unknown): ComposerSpeechCapability | null {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return null;
  const record = raw as Record<string, unknown>;
  if (typeof record["backendAttached"] !== "boolean") return null;
  if (record["state"] !== "ready" && record["state"] !== "unavailable") return null;
  const reason = typeof record["reason"] === "string" ? record["reason"] : undefined;
  const download = record["download"];
  const downloadState = typeof download === "object" && download !== null ? (download as Record<string, unknown>)["state"] : undefined;
  return {
    backendAttached: record["backendAttached"],
    state: record["state"],
    ...(reason !== undefined ? { reason } : {}),
    ...(record["catalog"] === true ? { catalog: true } : {}),
    ...(record["helperAvailable"] === true ? { helperAvailable: true } : {}),
    ...(downloadState === "downloading" || downloadState === "verifying" ? { downloading: true } : {}),
  };
}

export async function transcribeSpeechAudio(
  input: SpeechTranscribeRequest,
  fetchImpl: typeof fetch = fetch,
  signal?: AbortSignal,
): Promise<SpeechTranscribeResponse> {
  const base = hostHttpBase();
  if (!base) {
    return {
      ok: false,
      code: "speech_unavailable",
      message: webT("chat.voiceHostUnavailable"),
    };
  }
  const token = hostAuthToken();
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
    Accept: "application/json",
  };
  if (token) {
    headers["Authorization"] = `Bearer ${token}`;
  }
  const effectiveSignal = signal ?? input.signal;
  const response = await fetchImpl(`${base}/api/speech/transcribe`, {
    method: "POST",
    headers,
    ...(effectiveSignal !== undefined ? { signal: effectiveSignal } : {}),
    body: JSON.stringify({
      audioBase64: input.audioBase64,
      sampleRateHz: input.sampleRateHz,
      ...(input.locale !== undefined ? { locale: input.locale } : {}),
    }),
  });
  const payload: unknown = await response.json().catch(() => null);
  if (typeof payload === "object" && payload !== null && !Array.isArray(payload)) {
    const rec = payload as Record<string, unknown>;
    if (response.ok && rec["ok"] === true && typeof rec["text"] === "string") {
      return {
        ok: true,
        text: rec["text"],
        accelerator: typeof rec["accelerator"] === "string" ? rec["accelerator"] : "cpu",
        fallbackActive: rec["fallbackActive"] === true,
        totalBytes: typeof rec["totalBytes"] === "number" ? rec["totalBytes"] : 0,
      };
    }
    if (typeof rec["code"] === "string" && typeof rec["message"] === "string") {
      return {
        ok: false,
        code: rec["code"],
        message: rec["message"],
      };
    }
  }
  return {
    ok: false,
    code: response.status === 503 ? "speech_unavailable" : "transcription_failed",
    message: webT("chat.voiceTranscribeFailed", { status: response.status }),
  };
}

let probeState: ComposerSpeechProbeState = { phase: "idle" };
let probeInFlight: Promise<void> | null = null;
/** Re-reads the status while the host downloads a model, so the microphone turns ready even with the dialog closed. */
let downloadFollowUp: ReturnType<typeof setTimeout> | null = null;
const DOWNLOAD_FOLLOW_UP_MS = 2_000;
const probeListeners = new Set<() => void>();

function notifyProbeListeners(): void {
  for (const listener of probeListeners) {
    listener();
  }
}

export function refreshComposerSpeechCapability(fetchImpl: typeof fetch = fetch): Promise<void> {
  if (probeInFlight !== null) return probeInFlight;
  const base = hostHttpBase();
  if (!base) {
    probeState = { phase: "resolved", capability: UNAVAILABLE_CAPABILITY };
    notifyProbeListeners();
    return Promise.resolve();
  }
  // A re-read keeps showing the last answer instead of flashing "checking".
  if (probeState.phase !== "resolved") {
    probeState = { phase: "loading" };
    notifyProbeListeners();
  }

  const token = hostAuthToken();
  const headers: Record<string, string> = { Accept: "application/json" };
  if (token) {
    headers["Authorization"] = `Bearer ${token}`;
  }
  probeInFlight = fetchImpl(`${base}/api/speech/status`, { method: "GET", headers })
    .then(async (response) => {
      if (!response.ok) {
        probeState = { phase: "resolved", capability: UNAVAILABLE_CAPABILITY };
        return;
      }
      const parsed = parseCapability(await response.json().catch(() => null));
      probeState = {
        phase: "resolved",
        capability: parsed ?? UNAVAILABLE_CAPABILITY,
      };
      if (parsed?.downloading && downloadFollowUp === null && probeListeners.size > 0) {
        downloadFollowUp = setTimeout(() => {
          downloadFollowUp = null;
          void refreshComposerSpeechCapability(fetchImpl);
        }, DOWNLOAD_FOLLOW_UP_MS);
      }
    })
    .catch(() => {
      probeState = { phase: "resolved", capability: UNAVAILABLE_CAPABILITY };
    })
    .finally(() => {
      probeInFlight = null;
      notifyProbeListeners();
    });

  return probeInFlight;
}

export function resetComposerSpeechCapabilityForTest(): void {
  if (downloadFollowUp !== null) clearTimeout(downloadFollowUp);
  downloadFollowUp = null;
  probeState = { phase: "idle" };
  probeInFlight = null;
  stopEndpointWatch?.();
  stopEndpointWatch = null;
  notifyProbeListeners();
}

// The desktop window loads before the local host is ready and is not reloaded for it (P4-A): a probe made without
// the host answered "unavailable", so ask again whenever the host's endpoint changes (ready, new server start).
let stopEndpointWatch: (() => void) | null = null;
function watchHostEndpoint(): void {
  if (stopEndpointWatch !== null) return;
  stopEndpointWatch = subscribeDesktopHostEndpoint(() => {
    if (probeListeners.size === 0) {
      probeState = { phase: "idle" };
      return;
    }
    void (probeInFlight ?? Promise.resolve()).then(() => refreshComposerSpeechCapability());
  });
}

function subscribeProbe(listener: () => void): () => void {
  watchHostEndpoint();
  probeListeners.add(listener);
  if (probeState.phase === "idle" && probeInFlight === null) {
    void refreshComposerSpeechCapability();
  }
  return () => {
    probeListeners.delete(listener);
  };
}

function getProbeSnapshot(): ComposerSpeechProbeState {
  return probeState;
}

function useComposerSpeechCapability(override?: ComposerSpeechCapability | null): ComposerSpeechProbeState {
  const probed = useSyncExternalStore(
    subscribeProbe,
    getProbeSnapshot,
    () => ({ phase: "idle" as const }),
  );
  if (override !== undefined && override !== null) {
    return { phase: "resolved", capability: override };
  }
  return probed;
}

export function ComposerVoiceButton(props: ComposerVoiceButtonProps) {
  const webT = useWebT();
  const tooltipId = useId();
  const [tooltipVisible, setTooltipVisible] = useState(false);
  const [hovered, setHovered] = useState(false);
  const [modelsOpen, setModelsOpen] = useState(false);
  const state = useComposerSpeechCapability(props.speechStatusOverride);

  const isChecking = state.phase === "idle" || state.phase === "loading";
  const isReady =
    state.phase === "resolved" &&
    state.capability.state === "ready" &&
    state.capability.backendAttached;
  const managesModels = state.phase === "resolved" && state.capability.catalog === true && state.capability.helperAvailable === true;
  const needsModel = managesModels && !isReady;
  const isInteractive = (isReady || needsModel) && !props.disabled;
  const local = isLocalHost(hostHttpBase());

  const tooltipText = isChecking
    ? webT("composer.voice.checkingTooltip")
    : isReady
      ? webT("composer.voice.readyTooltip")
      : needsModel
        ? webT("composer.voice.needsModelTooltip")
        : webT("composer.voice.unavailableTooltip");

  const voiceStateAttr = isChecking ? "checking" : isReady ? "ready" : needsModel ? "needs-model" : "unavailable";

  return (
    <span
      style={{
        position: "relative",
        display: "inline-flex",
        alignItems: "center",
      }}
      onMouseEnter={() => setTooltipVisible(true)}
      onMouseLeave={() => {
        setTooltipVisible(false);
        setHovered(false);
      }}
    >
      <button
        type="button"
        data-composer-voice-button=""
        data-voice-state={voiceStateAttr}
        aria-label={webT("composer.voice.ariaLabel")}
        aria-disabled={!isInteractive ? "true" : undefined}
        aria-describedby={tooltipVisible ? tooltipId : undefined}
        className="outline-none focus-visible:ring-2 focus-visible:ring-ring"
        onFocus={() => setTooltipVisible(true)}
        onBlur={() => setTooltipVisible(false)}
        onMouseEnter={() => setHovered(true)}
        onMouseLeave={() => setHovered(false)}
        onClick={() => {
          if (!isInteractive) {
            setTooltipVisible(true);
            return;
          }
          if (needsModel) {
            setTooltipVisible(false);
            setModelsOpen(true);
            return;
          }
          props.onClick();
        }}
        onContextMenu={(event) => {
          if (!managesModels || props.disabled) return;
          event.preventDefault();
          setTooltipVisible(false);
          setModelsOpen(true);
        }}
        style={{
          display: "inline-flex",
          alignItems: "center",
          justifyContent: "center",
          width: 28,
          height: 28,
          borderRadius: 999,
          border: "none",
          backgroundColor: "transparent",
          appearance: "none",
          color: isInteractive
            ? hovered
              ? "var(--goat2-ink, var(--fg-primary, currentColor))"
              : "var(--goat2-muted, var(--fg-muted, currentColor))"
            : "var(--goat2-faint, #8F8F8F)",
          opacity: isInteractive ? 1 : 0.6,
          cursor: isInteractive ? "pointer" : "not-allowed",
          padding: 0,
        }}
      >
        <svg
          width="15"
          height="15"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.75"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <rect x="9" y="3" width="6" height="11" rx="3" />
          <path d="M5 11a7 7 0 0 0 14 0" />
          <path d="M12 18v3" />
          <path d="M8.5 21h7" />
        </svg>
      </button>

      {tooltipVisible ? (
        <span
          id={tooltipId}
          role="tooltip"
          data-composer-voice-tooltip=""
          style={{
            position: "absolute",
            bottom: "calc(100% + 6px)",
            right: 0,
            zIndex: 40,
            maxWidth: 260,
            width: "max-content",
            padding: "6px 9px",
            borderRadius: "calc(var(--radius-control) - 2px)",
            backgroundColor: "var(--goat2-ink, #1A1A1A)",
            color: "var(--goat2-surface, #FFFFFF)",
            fontSize: 12,
            lineHeight: "16px",
            fontWeight: 400,
            boxShadow: "0 4px 14px rgba(0, 0, 0, 0.16)",
            pointerEvents: "none",
          }}
        >
          {tooltipText}
          {managesModels && isReady ? (
            <span style={{ display: "block", opacity: 0.7 }}>{webT("composer.voice.manageHint")}</span>
          ) : null}
        </span>
      ) : null}
      {modelsOpen ? (
        <VoiceModelDialog
          open
          local={local}
          onOpenChange={(open) => {
            setModelsOpen(open);
            // A download started in the dialog keeps going after it closes; the status follows it.
            if (!open) void refreshComposerSpeechCapability();
          }}
          onModelsChanged={() => void refreshComposerSpeechCapability()}
        />
      ) : null}
    </span>
  );
}

/** The host runs on this computer when the page reaches it over loopback (the desktop app). */
function isLocalHost(base: string | null): boolean {
  if (!base) return false;
  try {
    const name = new URL(base).hostname;
    return name === "127.0.0.1" || name === "localhost" || name === "[::1]";
  } catch {
    return false;
  }
}

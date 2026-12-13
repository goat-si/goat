// Unified Realtime Live Voice composer control separating `Thread Live` vs `Bot Live`.
// Zero React `useEffect`, zero `useMemo`/`useCallback`, zero native `title=` attributes.
import type { LiveVoiceMode, LiveVoiceTransportKind } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import {
  getLiveVoiceSnapshot,
  refreshLiveVoiceCapabilities,
  startLiveVoiceSession,
  stopLiveVoiceSession,
  triggerLiveVoiceBargeIn,
  useLiveVoiceCapabilities,
  useLiveVoiceSnapshot,
} from "./liveVoiceSession.ts";

// Stable per-scope React 19 ref cleanup callbacks (never recreated on state re-renders, so
// React only runs cleanup on actual unmount or scopeKey change, with zero `useEffect`).
const scopeCleanupRefs = new Map<string, (node: HTMLSpanElement | null) => () => void>();
function refForScope(scopeKey: string): (node: HTMLSpanElement | null) => () => void {
  const existing = scopeCleanupRefs.get(scopeKey);
  if (existing) return existing;
  const callback = (_node: HTMLSpanElement | null) => () => {
    const active = getLiveVoiceSnapshot();
    // Also while connecting: the session id arrives later, but the mic may already be open.
    if (active.scopeKey === scopeKey && active.state !== "idle" && active.state !== "error") {
      void stopLiveVoiceSession();
    }
  };
  scopeCleanupRefs.set(scopeKey, callback);
  return callback;
}

export interface ComposerLiveVoiceConfig {
  readonly scopeKey: string;
  readonly mode: LiveVoiceMode;
  readonly threadId?: string | undefined;
  readonly botId?: string | undefined;
  readonly disabled?: boolean | undefined;
  readonly onTranscript: (text: string) => void;
}

function WaveformIcon() {
  return (
    <svg
      width="15"
      height="15"
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <path d="M2.5 6.5v3" />
      <path d="M5.25 4v8" />
      <path d="M8 2.5v11" />
      <path d="M10.75 4.5v7" />
      <path d="M13.5 6.5v3" />
    </svg>
  );
}

function CloseIcon() {
  return (
    <svg
      width="12"
      height="12"
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <path d="M4 4l8 8M12 4l-8 8" />
    </svg>
  );
}

function transportLabelKey(
  transport: LiveVoiceTransportKind | null,
): "voice.live.transportByos" | "voice.live.transportByok" | "voice.live.transportComposable" {
  if (transport === "codex_webrtc_v3_byos") return "voice.live.transportByos";
  if (transport === "byok_realtime") return "voice.live.transportByok";
  return "voice.live.transportComposable";
}

export function ComposerLiveVoiceControl({
  scopeKey,
  mode,
  threadId,
  botId,
  disabled,
  onTranscript,
}: ComposerLiveVoiceConfig) {
  const t = useWebT();
  const snap = useLiveVoiceSnapshot();
  const caps = useLiveVoiceCapabilities();
  // Known only once the host answered: then a host with no usable transport disables Live.
  const noTransport =
    caps.phase === "loaded" && !caps.capabilities.transports.some((entry) => entry.available);
  const loadCapabilities = () => {
    if (caps.phase === "idle") void refreshLiveVoiceCapabilities();
  };
  const isThisScope = snap.scopeKey === scopeKey;
  const isActive =
    isThisScope &&
    snap.state !== "idle" &&
    snap.state !== "closed" &&
    snap.state !== "error";
  const errorText = isThisScope && snap.state === "error" ? snap.error : null;

  const modeLabel =
    mode === "bot_live" ? t("voice.live.modeBot") : t("voice.live.modeThread");
  const startLabel =
    mode === "bot_live"
      ? t("voice.live.startBotAria")
      : t("voice.live.startThreadAria");

  const bindCleanup = refForScope(scopeKey);

  return (
    <span
      ref={bindCleanup}
      data-composer-live-voice-control=""
      data-live-voice-mode={mode}
      className="relative inline-flex items-center gap-1"
    >
      {!isActive ? (
        <button
          type="button"
          data-composer-live-voice-button=""
          data-live-voice-mode={mode}
          aria-label={startLabel}
          aria-pressed={false}
          disabled={disabled === true || noTransport}
          onPointerEnter={loadCapabilities}
          onFocus={loadCapabilities}
          onClick={() =>
            void startLiveVoiceSession({
              scopeKey,
              mode,
              threadId,
              botId,
              onTranscript,
            })
          }
          className="flex size-7 items-center justify-center rounded-full text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:pointer-events-none disabled:opacity-40 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
        >
          <WaveformIcon />
        </button>
      ) : (
        <span
          role="status"
          data-live-voice-active=""
          data-live-voice-mode={mode}
          data-live-voice-turn-id={snap.turnId}
          className="inline-flex items-center gap-1 rounded-full border border-border bg-accent px-2 py-0.5 text-xs text-foreground"
        >
          <span className="font-medium">{modeLabel}</span>
          <span className="text-muted-foreground">·</span>
          <span className="tabular-nums text-muted-foreground">
            {t(transportLabelKey(snap.transport))}
          </span>
          <button
            type="button"
            data-live-voice-barge-in=""
            aria-label={t("voice.live.bargeInAria")}
            onClick={() => void triggerLiveVoiceBargeIn("user_button")}
            className="rounded-full px-1.5 py-0.5 text-xs font-medium text-foreground transition-colors hover:bg-background/70"
          >
            {t("voice.live.bargeIn")}
          </button>
          <button
            type="button"
            data-live-voice-stop=""
            aria-label={t("voice.live.stopAria")}
            onClick={() => void stopLiveVoiceSession()}
            className="flex size-5 items-center justify-center rounded-full text-muted-foreground transition-colors hover:bg-background/70 hover:text-foreground"
          >
            <CloseIcon />
          </button>
        </span>
      )}
      {isActive && snap.preview ? (
        <span
          data-live-voice-preview=""
          aria-live="polite"
          className="absolute bottom-9 right-0 z-50 w-72 rounded-lg border border-border bg-popover p-2 text-xs leading-4 text-foreground shadow-lg"
        >
          {snap.preview}
        </span>
      ) : null}
      {errorText ? (
        <span
          role="alert"
          data-live-voice-error=""
          className="absolute bottom-9 right-0 z-50 w-64 rounded-lg border border-border bg-popover p-2 text-xs leading-4 text-destructive shadow-lg"
        >
          {errorText}
        </span>
      ) : null}
    </span>
  );
}

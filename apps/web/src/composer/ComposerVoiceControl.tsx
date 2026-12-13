import { localizeHostError } from "../i18n/hostErrors";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useWebT } from "../i18n/index.ts";
import { raise } from "../lib/raise.ts";
import { useRenderPhase } from "../lib/renderPhase.ts";
import { runThenCleanup } from "../lib/runThenCleanup.ts";
import { ComposerVoiceButton, transcribeSpeechAudio } from "../components/chat/ComposerVoiceButton.tsx";
import { encodeMonoPcm16Wav, uint8ArrayToBase64 } from "./voiceWav.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { startVoiceCapture, voiceCaptureSupported, VoiceCaptureCancelled, type VoiceCapture } from "../voice/voiceCapture.ts";
import { openSpeechStream, type SpeechStream } from "../voice/speechStream.ts";
import { StreamingPcmEncoder } from "../voice/streamingPcmEncoder.ts";
import { readVoicePreferences, useVoicePreferences, voiceLocale } from "../voice/voicePreferences.ts";
import { readLiveVoicePreferences } from "../voice/liveVoicePreferences.ts";
import { copyDictationHiddenFromHistory } from "../voice/dictationPasteHandoff.ts";
import { isLiveVoiceSessionActive, registerDictationCanceller, useLiveVoiceSnapshot } from "../voice/liveVoiceSession.ts";
import { escapeOwnedAbove } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

export interface ComposerVoiceConfig {
  readonly scopeKey: string;
  readonly disabled?: boolean | undefined;
  readonly onTranscript: (text: string) => void;
}

/** "recorded": automatic transcription is off in Settings › Voice, so the stopped recording waits for the person. */
type Phase = "idle" | "starting" | "listening" | "recorded" | "transcribing";

interface HeldRecording {
  readonly chunks: readonly Float32Array[];
  readonly sampleRate: number;
}

interface DictationSession {
  readonly locale: string;
  readonly autoTranscribe: boolean;
}

/** GOAT 1 packages/client-runtime/src/voice-input/controller.ts:6 @ 916b5ccc1b2. */
const MAX_RECORDING_SECONDS = 5 * 60;
/** Push-to-talk listens only to key presses inside the composer that holds this control. */
const PUSH_TO_TALK_SCOPE = "[data-chat-composer-form]";

/** The push-to-talk shortcut Settings › Voice shows: Alt+Space (⌥ Space on macOS), no other modifier. */
function isPushToTalkKey(event: KeyboardEvent): boolean {
  return event.code === "Space" && event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey;
}

/** GOAT 1 formatVoiceRecordingDuration (apps/web/src/lib/voiceRecorder.ts:153-156). */
function formatDuration(durationMs: number): string {
  const seconds = Math.max(0, Math.floor(durationMs / 1_000));
  return Math.floor(seconds / 60) + ":" + (seconds % 60).toString().padStart(2, "0");
}

/** The host runs on this computer when the page talks to it over loopback (the desktop app). */
// The host address follows the desktop endpoint (hostHttpBase reads it live): subscribed to its changes.
const subscribeHostEndpoint = (onChange: () => void) => subscribeDesktopHostEndpoint(() => onChange());
const readTranscribesLocally = () => transcribesOnThisDevice(hostHttpBase());

function transcribesOnThisDevice(base: string | null): boolean {
  if (!base) return false;
  try {
    const name = new URL(base).hostname;
    return name === "127.0.0.1" || name === "localhost" || name === "[::1]";
  } catch {
    return false;
  }
}

export function ComposerVoiceControl({ scopeKey, disabled, onTranscript }: ComposerVoiceConfig) {
  const t = useWebT();
  const [phase, setPhase] = useState<Phase>("idle");
  const [error, setError] = useState<string | null>(null);
  const [preview, setPreview] = useState("");
  const [durationMs, setDurationMs] = useState(0);
  const [autoTranscribe, setAutoTranscribe] = useState(true);
  const liveSnap = useLiveVoiceSnapshot();
  const liveVoiceBusy = isLiveVoiceSessionActive(liveSnap);
  const effectiveDisabled = disabled === true || liveVoiceBusy;
  const { pushToTalkEnabled } = useVoicePreferences();
  const rootRef = useRef<HTMLSpanElement | null>(null);
  const generation = useRef(0);
  const capture = useRef<VoiceCapture | null>(null);
  const stream = useRef<SpeechStream | null>(null);
  const encoder = useRef<StreamingPcmEncoder | null>(null);
  const transcribeAbortRef = useRef<AbortController | null>(null);
  const held = useRef<HeldRecording | null>(null);
  // Settings are read once per dictation, when it starts.
  const session = useRef<DictationSession>({ locale: "en-US", autoTranscribe: true });
  const pushToTalkHeld = useRef(false);
  const scope = useRef(scopeKey);
  const effectScope = useRef(scopeKey);
  const transcript = useRef(onTranscript);
  const disabledNow = useRef(disabled);
  useRenderPhase(() => {
    transcript.current = onTranscript;
    disabledNow.current = effectiveDisabled;
    // Invalidate results synchronously on a scope change, before effects run.
    if (scope.current !== scopeKey) {
      scope.current = scopeKey;
      generation.current++;
    }
  });

  const release = () => {
    capture.current?.cancel();
    capture.current = null;
    stream.current?.cancel();
    stream.current = null;
    encoder.current = null;
    transcribeAbortRef.current?.abort();
    transcribeAbortRef.current = null;
    held.current = null;
  };
  const cancel = () => {
    generation.current++;
    release();
    setPhase("idle");
    setError(null);
    setPreview("");
  };
  // ratchet-allow react-effect-hooks -- Release microphone resources when the composer scope changes or unmounts.
  useEffect(() => {
    if (effectScope.current !== scopeKey) {
      effectScope.current = scopeKey;
      setPhase("idle");
      setError(null);
      setPreview("");
    }
    return () => {
      generation.current++;
      release();
    };
  }, [scopeKey]);
  // ratchet-allow react-effect-hooks -- Subscribe to Escape while recording, register Live Voice mutual-exclusion cancel, and release on disable.
  useEffect(() => {
    const unregisterCancel = registerDictationCanceller(cancel);
    if (effectiveDisabled && phase !== "idle") cancel();
    if (phase === "idle") return unregisterCancel;
    const handleKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !isImeComposingEvent(event) && !escapeOwnedAbove(event.target)) {
        event.preventDefault();
        event.stopPropagation();
        cancel();
      }
    };
    document.addEventListener("keydown", handleKey, true);
    return () => {
      unregisterCancel();
      document.removeEventListener("keydown", handleKey, true);
    };
  }, [effectiveDisabled, phase]);

  const transcribeRecording = async (chunks: readonly Float32Array[], sampleRate: number, current: number): Promise<string | null> => {
    const wav = encodeMonoPcm16Wav(chunks, sampleRate);
    if (!wav) throw new Error(t("voice.noAudio"));
    transcribeAbortRef.current?.abort();
    const controller = new AbortController();
    transcribeAbortRef.current = controller;
    return runThenCleanup(async () => {
      const result = await transcribeSpeechAudio({
        // This JSON helper sends raw mono PCM16; the host's separate WAV form also exists.
        audioBase64: uint8ArrayToBase64(wav.bytes.subarray(44)),
        sampleRateHz: wav.sampleRateHz,
        locale: session.current.locale,
        signal: controller.signal,
      });
      if (generation.current !== current) return null;
      if (!result.ok) raise(new Error(result.message));
      return result.text;
    }, () => {
      if (transcribeAbortRef.current === controller) {
        transcribeAbortRef.current = null;
      }
    });
  };

  const confirm = async () => {
    const active = capture.current;
    if (!active) return;
    const current = generation.current;
    capture.current = null;
    const auto = session.current.autoTranscribe;
    if (auto) setPhase("transcribing");
    try {
      const chunks = await active.stop();
      if (generation.current !== current) return;
      if (!auto) {
        if (!chunks.length) raise(new Error(t("voice.noAudio")));
        held.current = { chunks, sampleRate: active.sampleRate };
        setPhase("recorded");
        return;
      }
      // The stream stays in its ref until it settles, so Cancel, disable, a scope change or unmount still drop it.
      const live = stream.current;
      let text: string | null = null;
      if (live) {
        try {
          // Sends the last partial second before "finish".
          encoder.current?.finish();
        } catch {
          live.cancel();
        }
        encoder.current = null;
        text = await live.finish();
        if (generation.current !== current) return;
        if (stream.current === live) stream.current = null;
      }
      if (text === null) {
        if (!chunks.length) raise(new Error(t("voice.noAudio")));
        text = await transcribeRecording(chunks, active.sampleRate, current);
        if (text === null) return;
      }
      if (disabledNow.current) return;
      if (!text.trim()) raise(new Error(t("voice.noSpeech")));
      if (readLiveVoicePreferences().stealthPasteHandoff) {
        void copyDictationHiddenFromHistory(text);
      }
      transcript.current(text);
      setPhase("idle");
      setPreview("");
    } catch (cause) {
      if (generation.current !== current) return;
      release();
      setPhase("idle");
      setPreview("");
      setError(cause instanceof Error ? cause.message : t("voice.transcriptionFailed"));
    }
  };

  /** Sends a recording kept after stop; a failure keeps it so the person can try again or discard it. */
  const transcribeHeld = async () => {
    const recording = held.current;
    if (!recording || phase !== "recorded" || effectiveDisabled) return;
    held.current = null;
    const current = generation.current;
    setError(null);
    setPhase("transcribing");
    try {
      const text = await transcribeRecording(recording.chunks, recording.sampleRate, current);
      if (text === null || disabledNow.current) return;
      if (!text.trim()) raise(new Error(t("voice.noSpeech")));
      if (readLiveVoicePreferences().stealthPasteHandoff) {
        void copyDictationHiddenFromHistory(text);
      }
      transcript.current(text);
      setPhase("idle");
    } catch (cause) {
      if (generation.current !== current) return;
      held.current = recording;
      setPhase("recorded");
      setError(cause instanceof Error ? cause.message : t("voice.transcriptionFailed"));
    }
  };

  const start = async () => {
    if (phase !== "idle" || effectiveDisabled) return;
    const current = ++generation.current;
    const prefs = readVoicePreferences();
    session.current = { locale: voiceLocale(prefs), autoTranscribe: prefs.transcribeAfterStop };
    setAutoTranscribe(prefs.transcribeAfterStop);
    setError(null);
    setPreview("");
    setDurationMs(0);
    setPhase("starting");
    try {
      if (!voiceCaptureSupported()) raise(new Error(t("voice.unavailable")));
      const base = hostHttpBase();
      // With automatic transcription off, no audio leaves the device until the person asks for the transcript.
      const live = base && prefs.transcribeAfterStop
        ? openSpeechStream({
            httpBase: base,
            token: hostAuthToken(),
            locale: session.current.locale,
            onPreview: (text) => {
              if (generation.current === current) setPreview(text);
            },
          })
        : null;
      stream.current = live;
      let samplesSeen = 0;
      let shownSecond = 0;
      const started = await startVoiceCapture({
        maxSeconds: MAX_RECORDING_SECONDS,
        isCurrent: () => generation.current === current,
        onLimit: () => {
          if (generation.current === current) void confirm();
        },
        onNoInput: () => {
          if (generation.current !== current) return;
          generation.current++;
          release();
          setPhase("idle");
          setPreview("");
          setError(t("voice.noInput"));
        },
        onSamples: (samples, sampleRate) => {
          if (generation.current !== current) return;
          if (live && stream.current === live) {
            try {
              const pcm = encoder.current ?? new StreamingPcmEncoder(sampleRate, (frame) => live.push(frame));
              encoder.current = pcm;
              pcm.push(samples);
            } catch {
              // A broken encoder ends the live preview; the full recording is still transcribed on confirm.
              encoder.current = null;
              live.cancel();
            }
          }
          samplesSeen += samples.length;
          const second = Math.floor(samplesSeen / sampleRate);
          if (second !== shownSecond) {
            shownSecond = second;
            setDurationMs(second * 1_000);
          }
        },
      });
      if (generation.current !== current) {
        started.cancel();
        return;
      }
      capture.current = started;
      setPhase("listening");
    } catch (cause) {
      if (generation.current !== current) return;
      release();
      setPhase("idle");
      if (cause instanceof VoiceCaptureCancelled) return;
      setError(cause instanceof Error ? cause.message : t("voice.startFailed"));
    }
  };

  // Declared after confirm and start, which it calls (React Compiler refuses a use before the declaration); it is
  // still the last effect, so effects run in the same order.
  // ratchet-allow react-effect-hooks -- Subscribe to the push-to-talk shortcut while Settings › Voice turns it on.
  useEffect(() => {
    // A held shortcut is always released by its key-up or by leaving the window, even when push-to-talk was turned
    // off (in another window) or the composer was disabled while it was held.
    const handleRelease = () => {
      if (!pushToTalkHeld.current) return;
      pushToTalkHeld.current = false;
      if (capture.current) void confirm();
      else if (phase === "starting") cancel();
    };
    const handleUp = (event: KeyboardEvent) => {
      if (event.code === "Space" || event.key === "Alt") handleRelease();
    };
    document.addEventListener("keyup", handleUp, true);
    window.addEventListener("blur", handleRelease);
    const stopRelease = () => {
      document.removeEventListener("keyup", handleUp, true);
      window.removeEventListener("blur", handleRelease);
    };
    if (!pushToTalkEnabled || effectiveDisabled) return stopRelease;
    const inThisComposer = (target: EventTarget | null) => {
      const composer = rootRef.current?.closest(PUSH_TO_TALK_SCOPE);
      return composer != null && target instanceof Node && composer.contains(target);
    };
    // The microphone button knows whether the host can transcribe; the shortcut starts only what a click could.
    const microphoneReady = () =>
      rootRef.current?.querySelector("[data-composer-voice-button]")?.getAttribute("data-voice-state") === "ready";
    const handleDown = (event: KeyboardEvent) => {
      if (!isPushToTalkKey(event) || event.isComposing || !inThisComposer(event.target)) return;
      // The shortcut belongs to dictation here, so it never types a space into the prompt.
      event.preventDefault();
      if (event.repeat || phase !== "idle" || !microphoneReady()) return;
      pushToTalkHeld.current = true;
      void start();
    };
    document.addEventListener("keydown", handleDown, true);
    return () => {
      document.removeEventListener("keydown", handleDown, true);
      stopRelease();
    };
  }, [pushToTalkEnabled, effectiveDisabled, phase]);

  const local = useSyncExternalStore(subscribeHostEndpoint, readTranscribesLocally, readTranscribesLocally);
  const status = phase === "starting"
    ? t("voice.preparing")
    : phase === "listening"
      ? autoTranscribe ? t("voice.listeningLive", { duration: formatDuration(durationMs) }) : t("voice.recording", { duration: formatDuration(durationMs) })
      : phase === "recorded" ? t("voice.recorded", { duration: formatDuration(durationMs) }) : t("voice.transcribing");
  const showPreview = (phase === "listening" && autoTranscribe) || phase === "transcribing";
  return <span ref={rootRef} data-composer-voice-control="" className="relative inline-flex items-center gap-1">
    {phase === "idle" ? <ComposerVoiceButton disabled={effectiveDisabled} onClick={() => void start()} /> : <>
      <span role="status" className="shrink-0 rounded-full bg-accent px-2 py-1 text-xs tabular-nums text-muted-foreground">{status}</span>
      <button type="button" aria-label={t("voice.cancel")} onClick={cancel} className="flex size-7 items-center justify-center rounded-full text-base text-muted-foreground hover:bg-accent">×</button>
      {phase === "listening" ? <button type="button" aria-label={autoTranscribe ? t("voice.confirm") : t("voice.stopRecording")} onClick={() => void confirm()} className="flex size-7 items-center justify-center rounded-full text-sm text-muted-foreground hover:bg-accent">✓</button> : null}
      {phase === "recorded" ? <button type="button" aria-label={t("voice.transcribeRecording")} onClick={() => void transcribeHeld()} className="shrink-0 rounded-full px-2 py-1 text-xs text-foreground hover:bg-accent">{t("voice.transcribe")}</button> : null}
      {showPreview ? <span data-composer-voice-preview="" className="absolute bottom-9 right-0 z-50 flex w-72 flex-col gap-1 rounded-lg border bg-popover p-2 text-xs leading-4 shadow-lg">
        {local ? <span className="text-muted-foreground">{t("voice.transcribesHere")}</span> : null}
        <span aria-live="polite" aria-atomic="true" className="max-h-16 overflow-y-auto text-sm text-foreground">{preview}</span>
      </span> : null}
    </>}
    {error ? <span role="alert" className="absolute bottom-9 right-0 z-50 w-64 rounded-lg border bg-popover p-2 text-xs leading-4 text-error-foreground shadow-lg">{localizeHostError(error)}</span> : null}
  </span>;
}

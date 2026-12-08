import { localizeHostError } from "../../../../i18n/hostErrors";
import { useEffect, useRef, useState } from "react";
import { useWebT } from "../../../../i18n/index.ts";
import { ComposerVoiceButton, transcribeSpeechAudio } from "../../components/chat/ComposerVoiceButton.tsx";
import { encodeMonoPcm16Wav, uint8ArrayToBase64 } from "../../../../../../../packages/v1/contracts/src/voiceWav.ts";
import { hostAuthToken, hostHttpBase } from "../../../../host/hostHttpBase.ts";
import { startVoiceCapture, voiceCaptureSupported, VoiceCaptureCancelled, type VoiceCapture } from "../../../../voice/voiceCapture.ts";
import { openSpeechStream, type SpeechStream } from "../../../../voice/speechStream.ts";
import { StreamingPcmEncoder } from "../../../../voice/streamingPcmEncoder.ts";

export interface ComposerVoiceConfig {
  readonly scopeKey: string;
  readonly disabled?: boolean | undefined;
  readonly onTranscript: (text: string) => void;
}

type Phase = "idle" | "starting" | "listening" | "transcribing";
/** GOAT 1 packages/client-runtime/src/voice-input/controller.ts:6 @ 916b5ccc1b2. */
const MAX_RECORDING_SECONDS = 5 * 60;

/** GOAT 1 formatVoiceRecordingDuration (apps/web/src/lib/voiceRecorder.ts:153-156). */
function formatDuration(durationMs: number): string {
  const seconds = Math.max(0, Math.floor(durationMs / 1_000));
  return Math.floor(seconds / 60) + ":" + (seconds % 60).toString().padStart(2, "0");
}

/** The host runs on this computer when the page talks to it over loopback (the desktop app). */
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
  const generation = useRef(0);
  const capture = useRef<VoiceCapture | null>(null);
  const stream = useRef<SpeechStream | null>(null);
  const encoder = useRef<StreamingPcmEncoder | null>(null);
  const transcribeAbortRef = useRef<AbortController | null>(null);
  const scope = useRef(scopeKey);
  const effectScope = useRef(scopeKey);
  const transcript = useRef(onTranscript);
  transcript.current = onTranscript;
  const disabledNow = useRef(disabled);
  disabledNow.current = disabled;
  // Invalidate results synchronously on a scope change, before effects run.
  if (scope.current !== scopeKey) {
    scope.current = scopeKey;
    generation.current++;
  }

  const release = () => {
    capture.current?.cancel();
    capture.current = null;
    stream.current?.cancel();
    stream.current = null;
    encoder.current = null;
    transcribeAbortRef.current?.abort();
    transcribeAbortRef.current = null;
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
  // ratchet-allow react-effect-hooks -- Subscribe to Escape while recording and release on disable.
  useEffect(() => {
    if (disabled && phase !== "idle") cancel();
    if (phase === "idle") return;
    const handleKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.isComposing) {
        event.preventDefault();
        event.stopPropagation();
        cancel();
      }
    };
    document.addEventListener("keydown", handleKey, true);
    return () => document.removeEventListener("keydown", handleKey, true);
  }, [disabled, phase]);

  const transcribeRecording = async (chunks: readonly Float32Array[], sampleRate: number, current: number): Promise<string | null> => {
    const wav = encodeMonoPcm16Wav(chunks, sampleRate);
    if (!wav) throw new Error(t("voice.noAudio"));
    transcribeAbortRef.current?.abort();
    const controller = new AbortController();
    transcribeAbortRef.current = controller;
    try {
      const result = await transcribeSpeechAudio({
        // This JSON helper sends raw mono PCM16; the host's separate WAV form also exists.
        audioBase64: uint8ArrayToBase64(wav.bytes.subarray(44)),
        sampleRateHz: wav.sampleRateHz,
        locale: navigator.language || "en-US",
        signal: controller.signal,
      });
      if (generation.current !== current) return null;
      if (!result.ok) throw new Error(result.message);
      return result.text;
    } finally {
      if (transcribeAbortRef.current === controller) {
        transcribeAbortRef.current = null;
      }
    }
  };

  const confirm = async () => {
    const active = capture.current;
    if (!active) return;
    const current = generation.current;
    capture.current = null;
    setPhase("transcribing");
    try {
      const chunks = await active.stop();
      if (generation.current !== current) return;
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
        if (!chunks.length) throw new Error(t("voice.noAudio"));
        text = await transcribeRecording(chunks, active.sampleRate, current);
        if (text === null) return;
      }
      if (disabledNow.current) return;
      if (!text.trim()) throw new Error(t("voice.noSpeech"));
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

  const start = async () => {
    if (phase !== "idle" || disabled) return;
    const current = ++generation.current;
    setError(null);
    setPreview("");
    setDurationMs(0);
    setPhase("starting");
    try {
      if (!voiceCaptureSupported()) throw new Error(t("voice.unavailable"));
      const base = hostHttpBase();
      const live = base
        ? openSpeechStream({
            httpBase: base,
            token: hostAuthToken(),
            locale: navigator.language || "en-US",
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

  const local = transcribesOnThisDevice(hostHttpBase());
  return <span data-composer-voice-control="" className="relative inline-flex items-center gap-1">
    {phase === "idle" ? <ComposerVoiceButton disabled={disabled ?? false} onClick={() => void start()} /> : <>
      <span role="status" className="shrink-0 rounded-full bg-accent px-2 py-1 text-xs tabular-nums text-muted-foreground">{phase === "starting" ? t("voice.preparing") : phase === "listening" ? t("voice.listeningLive", { duration: formatDuration(durationMs) }) : t("voice.transcribing")}</span>
      <button type="button" aria-label={t("voice.cancel")} onClick={cancel} className="flex size-7 items-center justify-center rounded-full text-base text-muted-foreground hover:bg-accent">×</button>
      {phase === "listening" ? <button type="button" aria-label={t("voice.confirm")} onClick={() => void confirm()} className="flex size-7 items-center justify-center rounded-full text-sm text-muted-foreground hover:bg-accent">✓</button> : null}
      {phase === "listening" || phase === "transcribing" ? <span data-composer-voice-preview="" className="absolute bottom-9 right-0 z-50 flex w-72 flex-col gap-1 rounded-lg border bg-popover p-2 text-xs leading-4 shadow-lg">
        {local ? <span className="text-muted-foreground">{t("voice.transcribesHere")}</span> : null}
        <span aria-live="polite" aria-atomic="true" className="max-h-16 overflow-y-auto text-sm text-foreground">{preview}</span>
      </span> : null}
    </>}
    {error ? <span role="alert" className="absolute bottom-9 right-0 z-50 w-64 rounded-lg border bg-popover p-2 text-xs leading-4 text-error-foreground shadow-lg">{localizeHostError(error)}</span> : null}
  </span>;
}

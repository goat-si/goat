import { useEffect, useRef, useState } from "react";
import { ComposerVoiceButton, transcribeSpeechAudio } from "../../components/chat/ComposerVoiceButton.tsx";
import { encodeMonoPcm16Wav, uint8ArrayToBase64 } from "../../../packages/contracts/src/voiceWav.ts";

export interface ComposerVoiceConfig {
  readonly scopeKey: string;
  readonly disabled?: boolean | undefined;
  readonly onTranscript: (text: string) => void;
}

type Phase = "idle" | "starting" | "listening" | "transcribing";
const MAX_RECORDING_MS = 5 * 60 * 1000;

export function ComposerVoiceControl({ scopeKey, disabled, onTranscript }: ComposerVoiceConfig) {
  const [phase, setPhase] = useState<Phase>("idle");
  const [error, setError] = useState<string | null>(null);
  const generation = useRef(0);
  const stream = useRef<MediaStream | null>(null);
  const recorder = useRef<MediaRecorder | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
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
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
    const activeRecorder = recorder.current;
    recorder.current = null;
    if (activeRecorder && activeRecorder.state !== "inactive") activeRecorder.stop();
    stream.current?.getTracks().forEach((track) => track.stop());
    stream.current = null;
  };
  const cancel = () => {
    generation.current++;
    release();
    setPhase("idle");
    setError(null);
  };
  // ratchet-allow react-effect-hooks -- Release microphone resources when the composer scope changes or unmounts.
  useEffect(() => {
    if (effectScope.current !== scopeKey) {
      effectScope.current = scopeKey;
      setPhase("idle");
      setError(null);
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

  const start = async () => {
    if (phase !== "idle" || disabled) return;
    const current = ++generation.current;
    setError(null);
    setPhase("starting");
    try {
      if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === "undefined") {
        throw new Error("Microphone recording is not available in this browser.");
      }
      const captured = await navigator.mediaDevices.getUserMedia({ audio: true });
      if (generation.current !== current) {
        captured.getTracks().forEach((track) => track.stop());
        return;
      }
      stream.current = captured;
      const chunks: Blob[] = [];
      const active = new MediaRecorder(captured);
      recorder.current = active;
      active.ondataavailable = (event) => { if (event.data.size) chunks.push(event.data); };
      active.onerror = () => {
        if (generation.current !== current) return;
        generation.current++;
        release();
        setPhase("idle");
        setError("Microphone recording failed. Please try again.");
      };
      active.onstop = () => {
        if (generation.current !== current) return;
        if (timer.current !== null) clearTimeout(timer.current);
        timer.current = null;
        recorder.current = null;
        captured.getTracks().forEach((track) => track.stop());
        stream.current = null;
        setPhase("transcribing");
        void (async () => {
          let context: AudioContext | null = null;
          try {
            if (!chunks.length) throw new Error("No audio was captured. Check your microphone and try again.");
            const audio = await new Blob(chunks, { type: active.mimeType }).arrayBuffer();
            if (generation.current !== current) return;
            context = new AudioContext();
            const decoded = await context.decodeAudioData(audio);
            if (generation.current !== current) return;
            const length = Math.min(decoded.length, Math.floor(decoded.sampleRate * MAX_RECORDING_MS / 1000));
            if (!length || !decoded.numberOfChannels) throw new Error("No audio was captured. Check your microphone and try again.");
            const mono = new Float32Array(length);
            for (let channel = 0; channel < decoded.numberOfChannels; channel++) {
              const samples = decoded.getChannelData(channel);
              for (let i = 0; i < length; i++) mono[i] = (mono[i] ?? 0) + (samples[i] ?? 0) / decoded.numberOfChannels;
            }
            const wav = encodeMonoPcm16Wav([mono], decoded.sampleRate);
            if (!wav) throw new Error("No audio was captured. Check your microphone and try again.");
            const result = await transcribeSpeechAudio({
              // This JSON helper sends raw mono PCM16; the host's separate WAV form also exists.
              audioBase64: uint8ArrayToBase64(wav.bytes.subarray(44)),
              sampleRateHz: wav.sampleRateHz,
              locale: navigator.language || "en-US",
            });
            if (generation.current !== current) return;
            if (!result.ok) throw new Error(result.message);
            if (disabledNow.current) return;
            if (result.text.trim()) transcript.current(result.text);
            else throw new Error("No speech was recognized. Please try again.");
            setPhase("idle");
          } catch (cause) {
            if (generation.current !== current) return;
            setPhase("idle");
            setError(cause instanceof Error ? cause.message : "Voice transcription failed.");
          } finally {
            if (context) void context.close();
          }
        })();
      };
      active.start();
      setPhase("listening");
      timer.current = setTimeout(() => {
        if (generation.current === current && active.state !== "inactive") active.stop();
      }, MAX_RECORDING_MS);
    } catch (cause) {
      if (generation.current !== current) return;
      release();
      setPhase("idle");
      setError(cause instanceof Error ? cause.message : "Could not start the microphone.");
    }
  };

  return <span data-composer-voice-control="" className="relative inline-flex items-center gap-1">
    {phase === "idle" ? <ComposerVoiceButton disabled={disabled ?? false} onClick={() => void start()} /> : <>
      <span role="status" className="shrink-0 rounded-full bg-accent px-2 py-1 text-xs tabular-nums text-muted-foreground">{phase === "starting" ? "Preparing microphone…" : phase === "listening" ? "Listening…" : "Transcribing…"}</span>
      <button type="button" aria-label="Cancel voice recording (Escape)" onClick={cancel} className="flex size-7 items-center justify-center rounded-full text-base text-muted-foreground hover:bg-accent">×</button>
      {phase === "listening" ? <button type="button" aria-label="Confirm voice text" onClick={() => {
        const active = recorder.current;
        if (active && active.state !== "inactive") {
          setPhase("transcribing");
          active.stop();
        }
      }} className="flex size-7 items-center justify-center rounded-full text-sm text-muted-foreground hover:bg-accent">✓</button> : null}
    </>}
    {error ? <span role="alert" className="absolute bottom-9 right-0 z-50 w-64 rounded-lg border bg-popover p-2 text-xs leading-4 text-error-foreground shadow-lg">{error}</span> : null}
  </span>;
}

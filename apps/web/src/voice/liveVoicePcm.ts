// PCM16 playback for Live transports that send raw audio (v2 gemini_pcm and local_stt). Audio is scheduled on one
// AudioContext through one gain node, so the playout controller cuts and restores it like any other output. An
// analyser taps that gain node so the orb follows the reply on these routes too.
// The capture side feeds the same 16 kHz PCM16 frames the on-device v1 route already sends.
import { attachOutputAnalyser, pushPcmSamplesLevel } from "./liveVoiceAudioMeter.ts";
import { StreamingPcmEncoder } from "./streamingPcmEncoder.ts";
import { startVoiceCapture, voiceCaptureSupported, type VoiceCapture } from "./voiceCapture.ts";

/** Little-endian PCM16 mono to float samples. A trailing odd byte is ignored. */
export function decodePcm16(buffer: ArrayBuffer): Float32Array<ArrayBuffer> {
  const view = new DataView(buffer);
  const count = Math.floor(buffer.byteLength / 2);
  const out = new Float32Array(new ArrayBuffer(count * 4));
  for (let i = 0; i < count; i += 1) out[i] = view.getInt16(i * 2, true) / 0x8000;
  return out;
}

export interface LivePcmPlayer {
  /** Queues one chunk of the given output generation. Chunks of a cut generation are dropped. */
  enqueue(buffer: ArrayBuffer, generation: string): void;
  /** Stops what is queued of that generation and refuses the rest of it. Other generations keep playing. */
  cut(generation: string): void;
  /** Milliseconds of that generation that reached the speaker. */
  heardMs(generation: string): number;
  setGain(gain: number, rampSeconds: number): void;
  close(): void;
}

interface GenerationClock {
  startedAt: number;
  scheduledEnd: number;
  frozenMs: number | null;
}

export function createLivePcmPlayer(sampleRateHz: number): LivePcmPlayer | null {
  if (typeof AudioContext === "undefined") return null;
  let ctx: AudioContext;
  try {
    ctx = new AudioContext({ latencyHint: "interactive" });
  } catch {
    return null;
  }
  const gainNode = ctx.createGain();
  gainNode.connect(ctx.destination);
  let stopMeter: (() => void) | null = null;
  try {
    const analyser = ctx.createAnalyser();
    analyser.fftSize = 512;
    analyser.smoothingTimeConstant = 0.5;
    gainNode.connect(analyser);
    stopMeter = attachOutputAnalyser(analyser);
  } catch {
    // A context without analysers still plays; the orb then rests while the reply plays.
  }
  const active = new Map<AudioBufferSourceNode, string>();
  const clocks = new Map<string, GenerationClock>();
  const cutGenerations = new Set<string>();
  let nextTime = 0;

  const heard = (clock: GenerationClock) =>
    clock.frozenMs ?? Math.max(0, Math.min(ctx.currentTime, clock.scheduledEnd) - clock.startedAt) * 1_000;

  return {
    enqueue(buffer, generation) {
      if (cutGenerations.has(generation) || buffer.byteLength < 2) return;
      const samples = decodePcm16(buffer);
      const audio = ctx.createBuffer(1, samples.length, sampleRateHz);
      audio.copyToChannel(samples, 0);
      const source = ctx.createBufferSource();
      source.buffer = audio;
      source.connect(gainNode);
      const startAt = Math.max(ctx.currentTime, nextTime);
      nextTime = startAt + audio.duration;
      const clock = clocks.get(generation) ?? { startedAt: startAt, scheduledEnd: startAt, frozenMs: null };
      clock.scheduledEnd = nextTime;
      clocks.set(generation, clock);
      if (clocks.size > 16) {
        const oldest = clocks.keys().next().value;
        if (oldest !== undefined && oldest !== generation) clocks.delete(oldest);
      }
      active.set(source, generation);
      source.onended = () => active.delete(source);
      source.start(startAt);
    },
    cut(generation) {
      const clock = clocks.get(generation);
      if (clock && clock.frozenMs === null) clock.frozenMs = heard(clock);
      cutGenerations.add(generation);
      if (cutGenerations.size > 64) {
        const oldest = cutGenerations.values().next().value;
        if (oldest !== undefined) cutGenerations.delete(oldest);
      }
      for (const [source, owner] of active) {
        if (owner !== generation) continue;
        active.delete(source);
        try {
          source.stop();
        } catch {
          // Already ended.
        }
      }
      if (active.size === 0) nextTime = 0;
    },
    heardMs(generation) {
      const clock = clocks.get(generation);
      return clock ? Math.round(heard(clock)) : 0;
    },
    setGain(gain, rampSeconds) {
      const now = ctx.currentTime;
      gainNode.gain.cancelScheduledValues(now);
      gainNode.gain.setValueAtTime(gainNode.gain.value, now);
      gainNode.gain.linearRampToValueAtTime(gain, now + Math.max(0, rampSeconds));
    },
    close() {
      stopMeter?.();
      stopMeter = null;
      for (const source of active.keys()) {
        try {
          source.stop();
        } catch {
          // Already ended.
        }
      }
      active.clear();
      void ctx.close().catch(() => undefined);
    },
  };
}

export interface LivePcmCaptureDeps {
  readonly maxSeconds: number;
  readonly isCurrent: () => boolean;
  readonly isMuted: () => boolean;
  /** One 100 ms frame of 16 kHz PCM16 LE mono. */
  readonly send: (frame: Uint8Array) => void;
  readonly onLimit: () => void;
}

/** Microphone capture for the PCM routes. A muted call sends nothing. Returns null when capture is unsupported or superseded. */
export async function startLivePcmCapture(deps: LivePcmCaptureDeps): Promise<VoiceCapture | null> {
  if (!voiceCaptureSupported()) return null;
  let encoder: StreamingPcmEncoder | null = null;
  const captured = await startVoiceCapture({
    maxSeconds: deps.maxSeconds,
    isCurrent: deps.isCurrent,
    onLimit: () => {
      if (deps.isCurrent()) deps.onLimit();
    },
    onNoInput: () => {},
    onSamples: (samples, sampleRate) => {
      if (!deps.isCurrent()) return;
      const muted = deps.isMuted();
      pushPcmSamplesLevel(samples, muted);
      if (muted) return;
      encoder ??= new StreamingPcmEncoder(sampleRate, (frame) => deps.send(frame), 100);
      encoder.push(samples);
    },
  });
  if (!deps.isCurrent()) {
    captured.cancel();
    return null;
  }
  return captured;
}

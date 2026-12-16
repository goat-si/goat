// Imperative audio RMS meter for Live Voice plus the entry points of the playout controller (liveVoicePlayback.ts).
// Kept outside React state so the orb reads levels with zero React re-renders. The analyser only measures: the
// real output is the WebRTC audio element (or the PCM player), and the playout controller is the one place that
// sets its volume.
import { livePlayout } from "./liveVoicePlayback.ts";

export interface LiveVoiceAudioLevels {
  readonly inputLevel: number;
  readonly outputLevel: number;
  readonly localMicQuietMs: number;
}

const SMOOTH_ATTACK = 0.35;
const SMOOTH_RELEASE = 0.14;
const SPEECH_ACTIVE_THRESHOLD = 0.08;

let meterContext: AudioContext | null = null;
let inputAnalyser: AnalyserNode | null = null;
let inputSource: MediaStreamAudioSourceNode | null = null;
let inputBuf: Float32Array<ArrayBuffer> | null = null;

let outputAnalyser: AnalyserNode | null = null;
let outputSource: MediaStreamAudioSourceNode | null = null;
let outputBuf: Float32Array<ArrayBuffer> | null = null;

let smoothedInput = 0;
let smoothedOutput = 0;
let lastLocalSpeechMs = 0;
let boundAudio: HTMLAudioElement | null = null;
let unbindAudio: (() => void) | null = null;

function computeRms(samples: Float32Array): number {
  if (samples.length === 0) return 0;
  let sum = 0;
  for (let i = 0; i < samples.length; i += 1) {
    const v = samples[i] ?? 0;
    sum += v * v;
  }
  const rms = Math.sqrt(sum / samples.length);
  // Boost speech-range RMS (~0.01..0.28) into a responsive 0..1 curve.
  return Math.min(1, Math.pow(rms * 3.4, 0.85));
}

function smooth(current: number, target: number): number {
  const factor = target > current ? SMOOTH_ATTACK : SMOOTH_RELEASE;
  const next = current + (target - current) * factor;
  return next < 0.002 ? 0 : Math.min(1, next);
}

function ensureAudioContext(): AudioContext | null {
  if (typeof AudioContext === "undefined") return null;
  if (meterContext === null || meterContext.state === "closed") {
    try {
      meterContext = new AudioContext({ latencyHint: "interactive" });
    } catch {
      return null;
    }
  }
  if (meterContext.state === "suspended") {
    void meterContext.resume().catch(() => undefined);
  }
  return meterContext;
}

export function attachLocalStreamMeter(stream: MediaStream | null): void {
  detachLocalStreamMeter();
  if (!stream) return;
  const ctx = ensureAudioContext();
  if (!ctx) return;
  try {
    inputSource = ctx.createMediaStreamSource(stream);
    inputAnalyser = ctx.createAnalyser();
    inputAnalyser.fftSize = 256;
    inputAnalyser.smoothingTimeConstant = 0.65;
    inputSource.connect(inputAnalyser);
    inputBuf = new Float32Array(new ArrayBuffer(inputAnalyser.fftSize * 4));
  } catch {
    detachLocalStreamMeter();
  }
}

export function attachRemoteStreamMeter(stream: MediaStream | null): void {
  detachRemoteStreamMeter();
  if (!stream) return;
  const ctx = ensureAudioContext();
  if (!ctx) return;
  try {
    outputSource = ctx.createMediaStreamSource(stream);
    outputAnalyser = ctx.createAnalyser();
    outputAnalyser.fftSize = 256;
    outputAnalyser.smoothingTimeConstant = 0.65;
    outputSource.connect(outputAnalyser);
    outputBuf = new Float32Array(new ArrayBuffer(outputAnalyser.fftSize * 4));
  } catch {
    detachRemoteStreamMeter();
  }
}

export function detachLocalStreamMeter(): void {
  try {
    inputSource?.disconnect();
    inputAnalyser?.disconnect();
  } catch {
    // Ignore teardown errors.
  }
  inputSource = null;
  inputAnalyser = null;
  inputBuf = null;
  smoothedInput = 0;
}

export function detachRemoteStreamMeter(): void {
  try {
    outputSource?.disconnect();
    outputAnalyser?.disconnect();
  } catch {
    // Ignore teardown errors.
  }
  outputSource = null;
  outputAnalyser = null;
  outputBuf = null;
  smoothedOutput = 0;
}

export function resetAllLiveVoiceMeters(): void {
  detachLocalStreamMeter();
  detachRemoteStreamMeter();
  unbindAudio?.();
  unbindAudio = null;
  boundAudio = null;
  lastLocalSpeechMs = 0;
  if (meterContext && meterContext.state !== "closed") {
    const ctx = meterContext;
    meterContext = null;
    void ctx.close().catch(() => undefined);
  }
}

/** Feeds worklet PCM samples (ComposablePipeline) into the shared imperative mic level meter. */
export function pushPcmSamplesLevel(samples: Float32Array, muted: boolean): number {
  if (muted) {
    smoothedInput = smooth(smoothedInput, 0);
    return smoothedInput;
  }
  const level = computeRms(samples);
  smoothedInput = smooth(smoothedInput, level);
  if (smoothedInput >= SPEECH_ACTIVE_THRESHOLD) {
    lastLocalSpeechMs = Date.now();
  }
  return smoothedInput;
}

/** Makes the playout controller drive this audio element. The current gain (cut, speaker mute) applies at once. */
function bindAssistantAudio(audioEl: HTMLAudioElement | null): void {
  if (audioEl === boundAudio) return;
  unbindAudio?.();
  unbindAudio = null;
  boundAudio = audioEl;
  if (!audioEl) return;
  unbindAudio = livePlayout.addSink((gain) => {
    audioEl.volume = gain;
  });
}

/**
 * Takes over the audio element that plays a remote reply stream: metered, and driven by the playout controller.
 * It starts at the gain the playout state asks for (a cut, the person's speaker mute), never at its default volume.
 */
export function adoptAssistantAudioElement(audio: HTMLAudioElement, stream: MediaStream): HTMLAudioElement {
  audio.autoplay = true;
  audio.srcObject = stream;
  bindAssistantAudio(audio);
  attachRemoteStreamMeter(stream);
  return audio;
}

/** The person may be speaking over the reply: dip the reply. A cut is never softened into a dip. */
export function duckAssistantOutput(audioEl: HTMLAudioElement | null): void {
  bindAssistantAudio(audioEl);
  livePlayout.duck();
}

/** The dip turned out to be noise: back to full volume. Does nothing after a confirmed cut. */
export function restoreAssistantOutput(audioEl: HTMLAudioElement | null): void {
  bindAssistantAudio(audioEl);
  livePlayout.releaseDuck();
}

/** A confirmed interrupt: the reply goes silent until the next valid reply starts. */
export function cutAssistantOutputWithRamp(audioEl: HTMLAudioElement | null, generation?: string): void {
  bindAssistantAudio(audioEl);
  livePlayout.cut(generation);
}

/** The next valid reply starts: full volume again (unless the person muted the speaker). */
export function resumeAssistantOutput(audioEl: HTMLAudioElement | null, generation?: string): boolean {
  bindAssistantAudio(audioEl);
  return livePlayout.resume(generation);
}

export function setAssistantSpeakerMuted(audioEl: HTMLAudioElement | null, muted: boolean): void {
  bindAssistantAudio(audioEl);
  livePlayout.setSpeakerMuted(muted);
}

/** Samples active AnalyserNodes imperatively (called inside Orb rAF loop; zero React renders). */
export function sampleLiveVoiceAudioLevels(muted: boolean): LiveVoiceAudioLevels {
  const now = Date.now();
  if (muted) {
    smoothedInput = smooth(smoothedInput, 0);
  } else if (inputAnalyser && inputBuf) {
    inputAnalyser.getFloatTimeDomainData(inputBuf);
    smoothedInput = smooth(smoothedInput, computeRms(inputBuf));
    if (smoothedInput >= SPEECH_ACTIVE_THRESHOLD) {
      lastLocalSpeechMs = now;
    }
  }
  if (outputAnalyser && outputBuf) {
    outputAnalyser.getFloatTimeDomainData(outputBuf);
    smoothedOutput = smooth(smoothedOutput, computeRms(outputBuf));
  }
  return {
    inputLevel: smoothedInput,
    outputLevel: smoothedOutput,
    localMicQuietMs: lastLocalSpeechMs === 0 ? Number.POSITIVE_INFINITY : Math.max(0, now - lastLocalSpeechMs),
  };
}

/** Updates imperative audio levels directly (used for Composable/VAD reactivity when no WebAudio AnalyserNode is attached, and in deterministic tests). */
export function updateLiveVoiceAudioLevels(input: number, output: number): void {
  smoothedInput = Math.max(0, Math.min(1, input));
  smoothedOutput = Math.max(0, Math.min(1, output));
  if (smoothedInput >= SPEECH_ACTIVE_THRESHOLD) {
    lastLocalSpeechMs = Date.now();
  }
}

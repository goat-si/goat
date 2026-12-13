// Imperative 60fps-safe audio RMS meter + 2-stage barge-in gain controller for Live Voice.
// Kept strictly outside React state so canvas rAF reads levels with zero React re-renders.

export interface LiveVoiceAudioLevels {
  readonly inputLevel: number;
  readonly outputLevel: number;
  readonly localMicQuietMs: number;
}

const SMOOTH_ATTACK = 0.35;
const SMOOTH_RELEASE = 0.14;
const SPEECH_ACTIVE_THRESHOLD = 0.08;
const DUCK_GAIN = 0.18;
const DUCK_RAMP_SECONDS = 0.08;
const RESTORE_RAMP_SECONDS = 0.12;
const CUT_RAMP_SECONDS = 0.02;

let meterContext: AudioContext | null = null;
let inputAnalyser: AnalyserNode | null = null;
let inputSource: MediaStreamAudioSourceNode | null = null;
let inputBuf: Float32Array<ArrayBuffer> | null = null;

let outputAnalyser: AnalyserNode | null = null;
let outputSource: MediaStreamAudioSourceNode | null = null;
let outputGain: GainNode | null = null;
let outputBuf: Float32Array<ArrayBuffer> | null = null;

let smoothedInput = 0;
let smoothedOutput = 0;
let lastLocalSpeechMs = 0;
let isDucked = false;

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
    outputGain = ctx.createGain();
    outputGain.gain.value = 1;
    outputSource.connect(outputGain);
    outputGain.connect(outputAnalyser);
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
    outputGain?.disconnect();
    outputAnalyser?.disconnect();
  } catch {
    // Ignore teardown errors.
  }
  outputSource = null;
  outputGain = null;
  outputAnalyser = null;
  outputBuf = null;
  smoothedOutput = 0;
  isDucked = false;
}

export function resetAllLiveVoiceMeters(): void {
  detachLocalStreamMeter();
  detachRemoteStreamMeter();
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

/** 2-stage barge-in Stage 1: smooth 80ms local pre-ducking when user starts speaking over audio. */
export function duckAssistantOutput(audioEl: HTMLAudioElement | null): void {
  if (isDucked) return;
  isDucked = true;
  if (outputGain && meterContext) {
    const now = meterContext.currentTime;
    outputGain.gain.cancelScheduledValues(now);
    outputGain.gain.setValueAtTime(outputGain.gain.value, now);
    outputGain.gain.linearRampToValueAtTime(DUCK_GAIN, now + DUCK_RAMP_SECONDS);
  }
  if (audioEl) {
    audioEl.volume = DUCK_GAIN;
  }
}

/** Restores assistant volume over 120ms when a pre-duck turns out to be transient noise. */
export function restoreAssistantOutput(audioEl: HTMLAudioElement | null): void {
  if (!isDucked) return;
  isDucked = false;
  if (outputGain && meterContext) {
    const now = meterContext.currentTime;
    outputGain.gain.cancelScheduledValues(now);
    outputGain.gain.setValueAtTime(outputGain.gain.value, now);
    outputGain.gain.linearRampToValueAtTime(1, now + RESTORE_RAMP_SECONDS);
  }
  if (audioEl) {
    audioEl.volume = 1;
  }
}

/** 2-stage barge-in Stage 2: click-free 20ms linear ramp-down cut on confirmed interrupt. */
export function cutAssistantOutputWithRamp(audioEl: HTMLAudioElement | null): void {
  isDucked = false;
  if (outputGain && meterContext) {
    const now = meterContext.currentTime;
    outputGain.gain.cancelScheduledValues(now);
    outputGain.gain.setValueAtTime(outputGain.gain.value, now);
    outputGain.gain.linearRampToValueAtTime(0, now + CUT_RAMP_SECONDS);
  }
  if (audioEl) {
    audioEl.volume = 0;
  }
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

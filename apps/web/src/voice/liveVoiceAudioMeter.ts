// Imperative audio meter for Live Voice plus the entry points of the playout controller (liveVoicePlayback.ts).
// Kept outside React state so the orb reads levels with zero React re-renders. The analysers only measure: the
// real output is the WebRTC audio element (or the PCM player), and the playout controller is the one place that
// sets its volume. Levels follow the audio with time constants, not per call, so two orbs on screen, a render
// that reads the meter or a 144 Hz display never speed up or slow down the motion. The microphone level is gated by
// the room's tracked noise floor, so a fan or a cafe does not read as speech.
import { livePlayout } from "./liveVoicePlayback.ts";
import { speakModularLiveTts, stopModularLiveTts } from "./liveVoiceTts.ts";
import {
  bandEnergy,
  followLevel,
  gateAboveFloor,
  NO_BANDS,
  NO_FLOOR,
  rmsToVisualLevel,
  trackNoiseFloor,
  type BandEnergy,
  type NoiseFloor,
} from "./orbLevels.ts";

export interface LiveVoiceAudioLevels {
  readonly inputLevel: number;
  readonly outputLevel: number;
  readonly inputBands: BandEnergy;
  readonly outputBands: BandEnergy;
  readonly localMicQuietMs: number;
  /** Latched microphone speech: on at 0.08, off only after 250 ms below 0.05, so the state never flickers. */
  readonly inputSpeaking: boolean;
}

/** Microphone: opens on a syllable (28 ms) and holds through the dips between them (160 ms). */
const INPUT_ATTACK_MS = 28;
const INPUT_RELEASE_MS = 160;
/** Reply: a little softer, so synthetic speech reads as calm rather than twitchy. */
const OUTPUT_ATTACK_MS = 45;
const OUTPUT_RELEASE_MS = 200;
const SPEECH_ACTIVE_THRESHOLD = 0.08;
const SPEECH_RELEASE_THRESHOLD = 0.05;
const SPEECH_RELEASE_HOLD_MS = 250;
/** Readings closer together than this belong to the same frame: the second reader gets the first reading. */
const SAME_FRAME_MS = 4;

interface MeterChannel {
  analyser: AnalyserNode | null;
  source: MediaStreamAudioSourceNode | null;
  wave: Float32Array<ArrayBuffer> | null;
  spectrum: Float32Array<ArrayBuffer> | null;
  level: number;
  bands: BandEnergy;
  floor: NoiseFloor;
}

const blankChannel = (): MeterChannel => ({ analyser: null, source: null, wave: null, spectrum: null, level: 0, bands: NO_BANDS, floor: NO_FLOOR });

let meterContext: AudioContext | null = null;
const input: MeterChannel = blankChannel();
const output: MeterChannel = blankChannel();
let lastLocalSpeechMs = 0;
let inputSpeaking = false;
let belowReleaseSinceMs: number | null = null;
let lastSampleMs: number | null = null;
let lastPcmMs: number | null = null;
let boundAudio: HTMLAudioElement | null = null;
let unbindAudio: (() => void) | null = null;

const clockMs = () => (typeof performance !== "undefined" && typeof performance.now === "function" ? performance.now() : Date.now());

/** Updates the latched speech flag from the current microphone level. */
function latchSpeech(nowMs: number): void {
  if (input.level >= SPEECH_ACTIVE_THRESHOLD) {
    inputSpeaking = true;
    belowReleaseSinceMs = null;
    lastLocalSpeechMs = Date.now();
    return;
  }
  if (!inputSpeaking || input.level >= SPEECH_RELEASE_THRESHOLD) {
    belowReleaseSinceMs = null;
    return;
  }
  belowReleaseSinceMs ??= nowMs;
  if (nowMs - belowReleaseSinceMs >= SPEECH_RELEASE_HOLD_MS) {
    inputSpeaking = false;
    belowReleaseSinceMs = null;
  }
}

function computeRms(samples: Float32Array): number {
  if (samples.length === 0) return 0;
  let sum = 0;
  for (let i = 0; i < samples.length; i += 1) {
    const v = samples[i] ?? 0;
    sum += v * v;
  }
  return Math.sqrt(sum / samples.length);
}

/**
 * One microphone reading: the floor learns the room only while the reading sits near it, so a long sentence never
 * becomes the new background; the level is what stands above the floor's gate.
 */
function readInput(rms: number, dtMs: number): number {
  const gated = gateAboveFloor(rms, input.floor);
  if (input.floor.rms === null || rms < (input.floor.rms ?? 0) * 2.5 || gated === 0) input.floor = trackNoiseFloor(input.floor, rms, dtMs);
  return rmsToVisualLevel(gated);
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

function detach(channel: MeterChannel, keepFloor: boolean): void {
  try {
    channel.source?.disconnect();
    if (channel.source) channel.analyser?.disconnect();
  } catch {
    // Ignore teardown errors.
  }
  channel.source = null;
  channel.analyser = null;
  channel.wave = null;
  channel.spectrum = null;
  channel.level = 0;
  channel.bands = NO_BANDS;
  if (!keepFloor) channel.floor = NO_FLOOR;
}

function adopt(channel: MeterChannel, analyser: AnalyserNode, source: MediaStreamAudioSourceNode | null): void {
  channel.analyser = analyser;
  channel.source = source;
  channel.wave = new Float32Array(new ArrayBuffer(analyser.fftSize * 4));
  channel.spectrum = new Float32Array(new ArrayBuffer(analyser.frequencyBinCount * 4));
}

function attachStream(channel: MeterChannel, stream: MediaStream | null): void {
  detach(channel, false);
  if (!stream) return;
  const ctx = ensureAudioContext();
  if (!ctx) return;
  try {
    const source = ctx.createMediaStreamSource(stream);
    const analyser = ctx.createAnalyser();
    analyser.fftSize = 512;
    analyser.smoothingTimeConstant = 0.5;
    source.connect(analyser);
    adopt(channel, analyser, source);
  } catch {
    detach(channel, false);
  }
}

export function attachLocalStreamMeter(stream: MediaStream | null): void {
  attachStream(input, stream);
}

export function attachRemoteStreamMeter(stream: MediaStream | null): void {
  attachStream(output, stream);
}

/**
 * Meters a reply that plays through its own audio graph (the PCM player of the gemini_pcm and local_stt routes).
 * The analyser stays owned by that graph; the returned function stops metering it.
 */
export function attachOutputAnalyser(analyser: AnalyserNode): () => void {
  detach(output, false);
  adopt(output, analyser, null);
  return () => {
    if (output.analyser === analyser) detach(output, false);
  };
}

export function detachLocalStreamMeter(): void {
  detach(input, false);
}

export function detachRemoteStreamMeter(): void {
  detach(output, false);
}

export function resetAllLiveVoiceMeters(): void {
  stopModularLiveTts();
  detachLocalStreamMeter();
  detachRemoteStreamMeter();
  unbindAudio?.();
  unbindAudio = null;
  boundAudio = null;
  lastLocalSpeechMs = 0;
  inputSpeaking = false;
  belowReleaseSinceMs = null;
  lastSampleMs = null;
  lastPcmMs = null;
  if (meterContext && meterContext.state !== "closed") {
    const ctx = meterContext;
    meterContext = null;
    void ctx.close().catch(() => undefined);
  }
}

/** Feeds worklet PCM samples (the PCM routes' capture) into the shared microphone level. */
export function pushPcmSamplesLevel(samples: Float32Array, muted: boolean, now = clockMs()): number {
  const dt = lastPcmMs === null ? 0 : now - lastPcmMs;
  lastPcmMs = now;
  // A chunk covers its own duration; the follower needs at least that much time to move.
  const span = Math.max(dt, (samples.length / 48_000) * 1_000);
  if (muted) {
    input.level = followLevel(input.level, 0, span, INPUT_ATTACK_MS, INPUT_RELEASE_MS);
    latchSpeech(now);
    return input.level;
  }
  input.level = followLevel(input.level, readInput(computeRms(samples), span), span, INPUT_ATTACK_MS, INPUT_RELEASE_MS);
  latchSpeech(now);
  return input.level;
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
  stopModularLiveTts();
  bindAssistantAudio(audioEl);
  livePlayout.cut(generation);
}

/** The next valid reply starts: full volume again (unless the person muted the speaker). */
export function resumeAssistantOutput(audioEl: HTMLAudioElement | null, generation?: string): boolean {
  bindAssistantAudio(audioEl);
  return livePlayout.resume(generation);
}

export function setAssistantSpeakerMuted(audioEl: HTMLAudioElement | null, muted: boolean): void {
  if (muted) stopModularLiveTts();
  bindAssistantAudio(audioEl);
  livePlayout.setSpeakerMuted(muted);
}

/** Speaks a finalized assistant reply via host BYOK TTS when on Modular transport and unmuted. */
export function speakModularAssistantReply(
  snap: { readonly transport: string | null; readonly speakerMuted: boolean; readonly sessionId?: string | null; readonly turnId?: number },
  text: string,
): void {
  if (snap.transport === "composable_pipeline" && !snap.speakerMuted) void speakModularLiveTts(text, snap.sessionId ? { call: { sessionId: snap.sessionId, turnId: snap.turnId } } : {});
}

function readChannel(channel: MeterChannel, sampleRateHz: number, dtMs: number, attackMs: number, releaseMs: number, gate: (rms: number) => number): void {
  if (!channel.analyser || !channel.wave || !channel.spectrum) return;
  channel.analyser.getFloatTimeDomainData(channel.wave);
  channel.level = followLevel(channel.level, gate(computeRms(channel.wave)), dtMs, attackMs, releaseMs);
  channel.analyser.getFloatFrequencyData(channel.spectrum);
  const bands = channel.level > 0 ? bandEnergy(channel.spectrum, sampleRateHz) : NO_BANDS;
  channel.bands = {
    low: followLevel(channel.bands.low, bands.low, dtMs, attackMs, releaseMs),
    high: followLevel(channel.bands.high, bands.high, dtMs, attackMs, releaseMs),
  };
}

function snapshot(): LiveVoiceAudioLevels {
  return {
    inputLevel: input.level,
    outputLevel: output.level,
    inputBands: input.bands,
    outputBands: output.bands,
    localMicQuietMs: lastLocalSpeechMs === 0 ? Number.POSITIVE_INFINITY : Math.max(0, Date.now() - lastLocalSpeechMs),
    inputSpeaking,
  };
}

/**
 * Advances the meter to now and returns the levels (called from the orb's frame loop). A second call in the same
 * frame reads nothing new, so any number of orbs move exactly like one.
 */
export function sampleLiveVoiceAudioLevels(muted: boolean, nowMs = clockMs()): LiveVoiceAudioLevels {
  const dt = lastSampleMs === null ? 16 : nowMs - lastSampleMs;
  if (lastSampleMs !== null && dt >= 0 && dt < SAME_FRAME_MS) return snapshot();
  lastSampleMs = nowMs;
  if (muted) {
    input.level = followLevel(input.level, 0, dt, INPUT_ATTACK_MS, INPUT_RELEASE_MS);
    input.bands = NO_BANDS;
  } else {
    const rate = input.analyser?.context.sampleRate ?? 48_000;
    readChannel(input, rate, dt, INPUT_ATTACK_MS, INPUT_RELEASE_MS, (rms) => readInput(rms, dt));
  }
  latchSpeech(nowMs);
  readChannel(output, output.analyser?.context.sampleRate ?? 48_000, dt, OUTPUT_ATTACK_MS, OUTPUT_RELEASE_MS, (rms) => rmsToVisualLevel(gateAboveFloor(rms, NO_FLOOR)));
  return snapshot();
}

/** The current levels without advancing the meter: for renders, which must never move the motion. */
export function peekLiveVoiceAudioLevels(): LiveVoiceAudioLevels {
  return snapshot();
}

/** Sets the levels directly (routes that report speech without audio to measure, and deterministic tests). */
export function updateLiveVoiceAudioLevels(inputLevel: number, outputLevel: number): void {
  input.level = Math.max(0, Math.min(1, inputLevel));
  output.level = Math.max(0, Math.min(1, outputLevel));
  inputSpeaking = input.level >= SPEECH_ACTIVE_THRESHOLD;
  belowReleaseSinceMs = null;
  if (inputSpeaking) lastLocalSpeechMs = Date.now();
}

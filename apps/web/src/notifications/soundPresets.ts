// Distinct Web Audio tone profiles for Settings › Notifications sound presets.
import type { NotificationSoundPreset } from "./prefs.ts";

export type AudibleNotificationSoundPreset = Exclude<NotificationSoundPreset, "none">;
export type NotificationSoundEventKind = "completion" | "input";
export type FallbackNotificationSoundPlayer = (
  kind: NotificationSoundEventKind,
  shouldPlay: () => boolean,
) => Promise<void>;

export interface SoundToneStep {
  readonly frequencyHz: number;
  readonly delaySec: number;
  readonly durationSec: number;
  readonly gain: number;
  readonly waveform: OscillatorType;
}

export interface SoundPresetProfile {
  readonly completion: readonly SoundToneStep[];
  readonly input: readonly SoundToneStep[];
}

export const SOUND_PRESET_PROFILES: Readonly<
  Record<AudibleNotificationSoundPreset, SoundPresetProfile>
> = {
  chime: {
    completion: [
      { frequencyHz: 523.25, delaySec: 0, durationSec: 0.14, gain: 0.16, waveform: "sine" },
      { frequencyHz: 659.25, delaySec: 0.1, durationSec: 0.18, gain: 0.16, waveform: "sine" },
      { frequencyHz: 783.99, delaySec: 0.2, durationSec: 0.24, gain: 0.14, waveform: "sine" },
    ],
    input: [
      { frequencyHz: 659.25, delaySec: 0, durationSec: 0.12, gain: 0.16, waveform: "triangle" },
      { frequencyHz: 880, delaySec: 0.11, durationSec: 0.2, gain: 0.15, waveform: "triangle" },
    ],
  },
  subtle: {
    completion: [
      { frequencyHz: 392, delaySec: 0, durationSec: 0.12, gain: 0.08, waveform: "sine" },
      { frequencyHz: 440, delaySec: 0.09, durationSec: 0.14, gain: 0.07, waveform: "sine" },
    ],
    input: [
      { frequencyHz: 440, delaySec: 0, durationSec: 0.11, gain: 0.09, waveform: "sine" },
    ],
  },
  bell: {
    completion: [
      { frequencyHz: 740, delaySec: 0, durationSec: 0.28, gain: 0.17, waveform: "triangle" },
      { frequencyHz: 1108.73, delaySec: 0.04, durationSec: 0.24, gain: 0.1, waveform: "sine" },
    ],
    input: [
      { frequencyHz: 830.61, delaySec: 0, durationSec: 0.18, gain: 0.18, waveform: "triangle" },
      { frequencyHz: 1244.51, delaySec: 0.13, durationSec: 0.26, gain: 0.14, waveform: "sine" },
    ],
  },
  ping: {
    completion: [
      { frequencyHz: 987.77, delaySec: 0, durationSec: 0.1, gain: 0.15, waveform: "sine" },
      { frequencyHz: 1318.51, delaySec: 0.08, durationSec: 0.15, gain: 0.12, waveform: "sine" },
    ],
    input: [
      { frequencyHz: 1174.66, delaySec: 0, durationSec: 0.09, gain: 0.16, waveform: "sine" },
      { frequencyHz: 1567.98, delaySec: 0.08, durationSec: 0.14, gain: 0.13, waveform: "sine" },
    ],
  },
};

interface AudioParamLike {
  value?: number;
  setValueAtTime?: (value: number, startTime: number) => void;
  exponentialRampToValueAtTime?: (value: number, endTime: number) => void;
  linearRampToValueAtTime?: (value: number, endTime: number) => void;
}

interface OscillatorLike {
  type: OscillatorType;
  frequency?: AudioParamLike;
  connect: (destination: unknown) => unknown;
  start: (when?: number) => void;
  stop: (when?: number) => void;
}

interface GainNodeLike {
  gain?: AudioParamLike;
  connect: (destination: unknown) => unknown;
}

interface SynthAudioContextLike {
  readonly state?: AudioContextState | string;
  readonly currentTime?: number;
  readonly destination?: unknown;
  resume?: () => Promise<void>;
  createOscillator?: () => OscillatorLike;
  createGain?: () => GainNodeLike;
}

type AudioContextConstructor = new () => SynthAudioContextLike;

interface GlobalAudioScope {
  readonly AudioContext?: AudioContextConstructor;
  readonly webkitAudioContext?: AudioContextConstructor;
}

const MIN_GAIN_EPSILON = 0.0001;

let cachedAudioCtor: AudioContextConstructor | null = null;
let cachedAudioContext: SynthAudioContextLike | null = null;

function resolveAudioContextConstructor(): AudioContextConstructor | null {
  const scope = globalThis as unknown as GlobalAudioScope;
  if (typeof scope.AudioContext === "function") return scope.AudioContext;
  if (typeof scope.webkitAudioContext === "function") return scope.webkitAudioContext;
  return null;
}

function getOrCreateSynthAudioContext(): SynthAudioContextLike | null {
  const ctor = resolveAudioContextConstructor();
  if (!ctor) {
    cachedAudioCtor = null;
    cachedAudioContext = null;
    return null;
  }
  if (
    cachedAudioContext === null ||
    cachedAudioCtor !== ctor ||
    cachedAudioContext.state === "closed"
  ) {
    try {
      cachedAudioContext = new ctor();
      cachedAudioCtor = ctor;
    } catch {
      cachedAudioContext = null;
      cachedAudioCtor = null;
      return null;
    }
  }
  return cachedAudioContext;
}

function scheduleToneStep(
  context: SynthAudioContextLike & {
    readonly createOscillator: () => OscillatorLike;
    readonly createGain: () => GainNodeLike;
  },
  baseTime: number,
  step: SoundToneStep,
): void {
  const startTime = baseTime + step.delaySec;
  const endTime = startTime + step.durationSec;
  const attackEnd = startTime + Math.min(0.015, step.durationSec * 0.25);

  const oscillator = context.createOscillator();
  const gainNode = context.createGain();
  oscillator.type = step.waveform;

  if (typeof oscillator.frequency?.setValueAtTime === "function") {
    oscillator.frequency.setValueAtTime(step.frequencyHz, startTime);
  } else if (oscillator.frequency) {
    oscillator.frequency.value = step.frequencyHz;
  }

  const peakGain = Math.max(step.gain, MIN_GAIN_EPSILON);
  if (typeof gainNode.gain?.setValueAtTime === "function") {
    gainNode.gain.setValueAtTime(MIN_GAIN_EPSILON, startTime);
    if (typeof gainNode.gain.exponentialRampToValueAtTime === "function") {
      gainNode.gain.exponentialRampToValueAtTime(peakGain, attackEnd);
      gainNode.gain.exponentialRampToValueAtTime(MIN_GAIN_EPSILON, endTime);
    } else if (typeof gainNode.gain.linearRampToValueAtTime === "function") {
      gainNode.gain.linearRampToValueAtTime(peakGain, attackEnd);
      gainNode.gain.linearRampToValueAtTime(MIN_GAIN_EPSILON, endTime);
    } else {
      gainNode.gain.setValueAtTime(peakGain, startTime);
      gainNode.gain.setValueAtTime(0, endTime);
    }
  } else if (gainNode.gain) {
    gainNode.gain.value = peakGain;
  }

  oscillator.connect(gainNode);
  gainNode.connect(context.destination);
  oscillator.start(startTime);
  oscillator.stop(endTime + 0.01);
}

export interface PlayPresetSoundOptions {
  /** When true, untouched default presets (chime for completion, bell for input) delegate to `fallbackPlay` to preserve native audio files. */
  readonly preferFallbackForDefault?: boolean | undefined;
  /** When true (default), skips playback if the same event kind is already playing so back-to-back alerts merge cleanly. */
  readonly deduplicate?: boolean | undefined;
}

const activePlaybackKinds = new Set<NotificationSoundEventKind>();
const activePlaybackTimers = new Map<NotificationSoundEventKind, ReturnType<typeof setTimeout>>();

/** Clears any tracked in-flight synthesized preset playback (e.g. when a notification coordinator stops or switches mode). */
export function clearActivePresetPlayback(): void {
  for (const timer of activePlaybackTimers.values()) {
    clearTimeout(timer);
  }
  activePlaybackTimers.clear();
  activePlaybackKinds.clear();
}

export function isDefaultSoundPreset(
  preset: NotificationSoundPreset,
  kind: NotificationSoundEventKind,
): boolean {
  return (kind === "completion" && preset === "chime") || (kind === "input" && preset === "bell");
}

/** Unlocks/resumes the preset synthesizer AudioContext during a user gesture. */
export function unlockPresetNotificationAudio(): void {
  const context = getOrCreateSynthAudioContext();
  if (context && context.state === "suspended" && typeof context.resume === "function") {
    void context.resume().catch(() => {
      // Ignore autoplay unlock errors until the next gesture.
    });
  }
}

function sequenceDurationMs(steps: ReadonlyArray<SoundToneStep>): number {
  let maxEndSec = 0;
  for (const step of steps) {
    const endSec = step.delaySec + step.durationSec + 0.02;
    if (endSec > maxEndSec) maxEndSec = endSec;
  }
  return Math.max(50, Math.ceil(maxEndSec * 1000));
}

async function runFallback(
  fallbackPlay: FallbackNotificationSoundPlayer | undefined,
  kind: NotificationSoundEventKind,
  shouldPlay: () => boolean,
): Promise<boolean> {
  if (!fallbackPlay || !shouldPlay()) return false;
  await fallbackPlay(kind, shouldPlay);
  return true;
}

/** Synthesizes the chosen notification sound preset via Web Audio, merging back-to-back alerts and falling back cleanly when needed. */
export async function playPresetNotificationSound(
  preset: NotificationSoundPreset,
  kind: NotificationSoundEventKind,
  shouldPlay: () => boolean,
  fallbackPlay?: FallbackNotificationSoundPlayer,
  options?: PlayPresetSoundOptions,
): Promise<boolean> {
  if (preset === "none" || !shouldPlay()) {
    return false;
  }

  const deduplicate = options?.deduplicate ?? false;

  if (options?.preferFallbackForDefault && fallbackPlay && isDefaultSoundPreset(preset, kind)) {
    return await runFallback(fallbackPlay, kind, shouldPlay);
  }

  const context = getOrCreateSynthAudioContext();
  if (
    !context ||
    typeof context.createOscillator !== "function" ||
    typeof context.createGain !== "function"
  ) {
    return await runFallback(fallbackPlay, kind, shouldPlay);
  }

  if (deduplicate && activePlaybackKinds.has(kind)) {
    return false;
  }

  const synthContext = context as SynthAudioContextLike & {
    readonly createOscillator: () => OscillatorLike;
    readonly createGain: () => GainNodeLike;
  };

  if (deduplicate) activePlaybackKinds.add(kind);
  let releaseViaTimer = false;
  try {
    if (synthContext.state === "suspended" && typeof synthContext.resume === "function") {
      try {
        await synthContext.resume();
      } catch {
        return await runFallback(fallbackPlay, kind, shouldPlay);
      }
    }

    if (!shouldPlay()) {
      return false;
    }

    if (synthContext.state === "closed" || synthContext.state === "suspended") {
      return await runFallback(fallbackPlay, kind, shouldPlay);
    }

    try {
      const steps = SOUND_PRESET_PROFILES[preset][kind];
      const baseTime = typeof synthContext.currentTime === "number" ? synthContext.currentTime : 0;
      for (const step of steps) {
        scheduleToneStep(synthContext, baseTime, step);
      }
      if (deduplicate) {
        releaseViaTimer = true;
        const holdMs = sequenceDurationMs(steps);
        const existingTimer = activePlaybackTimers.get(kind);
        if (existingTimer !== undefined) clearTimeout(existingTimer);
        const timer = setTimeout(() => {
          activePlaybackTimers.delete(kind);
          activePlaybackKinds.delete(kind);
        }, holdMs);
        activePlaybackTimers.set(kind, timer);
      }
      return true;
    } catch {
      return await runFallback(fallbackPlay, kind, shouldPlay);
    }
  } finally {
    if (deduplicate && !releaseViaTimer) {
      activePlaybackKinds.delete(kind);
    }
  }
}

export function __resetSoundPresetAudioForTests(): void {
  cachedAudioCtor = null;
  cachedAudioContext = null;
  clearActivePresetPlayback();
}

// Audio levels for the Live meter: an exponential follower with separate rise and fall times, the input noise floor
// that keeps a quiet room from reading as speech, and a two-band split of the spectrum. Pure functions, independent of
// how often they are called. Kept apart from the orb's spring (orbMotion.ts) so the session chunk carries only these.

/** Exponential follow with separate rise and fall time constants, independent of how often it is called. */
export function followLevel(current: number, target: number, dtMs: number, attackMs: number, releaseMs: number): number {
  const dt = Math.max(0, Math.min(250, Number.isFinite(dtMs) ? dtMs : 0));
  const tau = target > current ? attackMs : releaseMs;
  const next = current + (target - current) * (1 - Math.exp(-dt / Math.max(1, tau)));
  return next < 0.002 ? 0 : Math.min(1, next);
}

export interface NoiseFloor {
  /** Linear RMS of the steady background, or null before the first reading. */
  readonly rms: number | null;
}

export const NO_FLOOR: NoiseFloor = { rms: null };

/** Lowest floor tracked (about -66 dBFS): below it everything is silence anyway. */
const FLOOR_MIN_RMS = 0.0005;
/** Highest floor tracked (about -28 dBFS): a floor above it would swallow normal speech. */
const FLOOR_MAX_RMS = 0.04;
/** The floor rises slowly (dB per second) so a held vowel never becomes the new background... */
const FLOOR_RISE_DB_PER_S = 3;
/** ...and falls fast, so it follows a room going quiet within a fraction of a second. */
const FLOOR_FALL_DB_PER_S = 24;
/** Speech must clear the floor by this much (dB) before the orb reacts. */
const GATE_MARGIN_DB = 6;
/** The gate never opens below this level (-50 dBFS), whatever the floor. */
const GATE_MIN_RMS = 0.00316;

const dbToRatio = (db: number) => Math.pow(10, db / 20);

/** Tracks the background level from successive RMS readings. */
export function trackNoiseFloor(floor: NoiseFloor, rms: number, dtMs: number): NoiseFloor {
  const sample = Math.max(FLOOR_MIN_RMS, Math.min(FLOOR_MAX_RMS, Number.isFinite(rms) ? rms : 0));
  if (floor.rms === null) return { rms: sample };
  const dt = Math.max(0, Math.min(250, Number.isFinite(dtMs) ? dtMs : 0)) / 1_000;
  const next =
    sample > floor.rms
      ? Math.min(sample, floor.rms * dbToRatio(FLOOR_RISE_DB_PER_S * dt))
      : Math.max(sample, floor.rms / dbToRatio(FLOOR_FALL_DB_PER_S * dt));
  return { rms: Math.max(FLOOR_MIN_RMS, Math.min(FLOOR_MAX_RMS, next)) };
}

/** The part of rms above the gate (floor + 6 dB, never below -50 dBFS), as linear RMS; 0 inside the gate. */
export function gateAboveFloor(rms: number, floor: NoiseFloor): number {
  if (!Number.isFinite(rms) || rms <= 0) return 0;
  const gate = Math.max(GATE_MIN_RMS, (floor.rms ?? 0) * dbToRatio(GATE_MARGIN_DB));
  return rms > gate ? rms - gate : 0;
}

/** Maps speech-range RMS (about 0.01 to 0.3) onto a responsive 0..1 visual level. */
export function rmsToVisualLevel(rms: number): number {
  if (!Number.isFinite(rms) || rms <= 0) return 0;
  return Math.min(1, Math.pow(rms * 3.4, 0.85));
}

export interface BandEnergy {
  /** Voice body (about 120 to 700 Hz), 0..1. */
  readonly low: number;
  /** Consonants and brightness (about 1.8 to 4.2 kHz), 0..1. */
  readonly high: number;
}

export const NO_BANDS: BandEnergy = { low: 0, high: 0 };

/**
 * Splits an analyser's dB spectrum into two bands. Each bin's dB value is mapped from [-90, -20] onto 0..1 and a band
 * is the mean of its bins, so a louder voice and a brighter one move different parts of the orb.
 */
export function bandEnergy(spectrumDb: ArrayLike<number>, sampleRateHz: number): BandEnergy {
  const bins = spectrumDb.length;
  if (bins === 0 || !(sampleRateHz > 0)) return NO_BANDS;
  const hzPerBin = sampleRateHz / 2 / bins;
  const band = (fromHz: number, toHz: number) => {
    const from = Math.max(1, Math.floor(fromHz / hzPerBin));
    const to = Math.min(bins - 1, Math.ceil(toHz / hzPerBin));
    if (to < from) return 0;
    let sum = 0;
    for (let i = from; i <= to; i += 1) {
      const db = spectrumDb[i] ?? Number.NEGATIVE_INFINITY;
      sum += Number.isFinite(db) ? Math.max(0, Math.min(1, (db + 90) / 70)) : 0;
    }
    return sum / (to - from + 1);
  };
  return { low: band(120, 700), high: band(1_800, 4_200) };
}

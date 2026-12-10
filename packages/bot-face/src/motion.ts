// Fractions of the existing eye cycle and face height keep the gesture legible at every icon size.
export interface BodyFrame {
  at: number;
  tilt: number;
  lift: number;
  height: number;
}

const rest = { tilt: 0, lift: 0, height: 1 };
const reading: BodyFrame[] = [
  { at: 0, ...rest },
  { at: 0.16, tilt: -6, lift: 0.023, height: 0.975 },
  { at: 0.34, tilt: 5, lift: 0, height: 1 },
  { at: 0.41, tilt: -1.4, lift: -0.012, height: 1.012 },
  { at: 0.48, ...rest },
  { at: 1, ...rest },
];
const working: BodyFrame[] = [
  { at: 0, ...rest },
  { at: 0.05, tilt: 1, lift: 0.035, height: 0.95 },
  { at: 0.11, tilt: -1, lift: -0.02, height: 1.025 },
  { at: 0.16, ...rest },
  { at: 0.5, ...rest },
  { at: 0.6, tilt: 6, lift: -0.025, height: 1.02 },
  { at: 0.67, tilt: 5, lift: -0.02, height: 1.01 },
  { at: 0.75, tilt: -1.5, lift: 0.012, height: 0.99 },
  { at: 0.81, ...rest },
  { at: 1, ...rest },
];

// A completed run compresses, lifts, lands and settles once.
const finished: BodyFrame[] = [
  { at: 0, ...rest },
  { at: 0.16, tilt: -3, lift: 0.04, height: 0.9 },
  { at: 0.48, tilt: 7, lift: -0.13, height: 1.06 },
  { at: 0.74, tilt: -2, lift: 0.035, height: 0.94 },
  { at: 0.88, tilt: 1, lift: -0.015, height: 1.02 },
  { at: 1, ...rest },
];
const still = [
  { at: 0, ...rest },
  { at: 1, ...rest },
];

export function botBodyFrames(state: string): readonly BodyFrame[] {
  if (state === "reading") return reading;
  if (state === "working") return working;
  if (state === "finished") return finished;
  return still;
}

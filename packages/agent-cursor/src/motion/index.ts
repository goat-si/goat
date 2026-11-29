// The agent cursor motion: a vendored copy of @trycua/cursor-motion src/ (MIT, see LICENSE here and
// docs/PROVENANCE.md). Same exports as its src/index.ts, minus render.ts (a canvas player that draws
// the Cua arrow) and driver.ts (Cua Driver CLI snippets); GOAT 2 draws its own arrow from cursorSpec.json.
export * from './geom.ts';
export { Rng, hashString } from './rng.ts';
export * from './ease.ts';
export { Path, cuaPath, bowPath, straightPath, naturalSide, type ArcShape } from './path.ts';
export { planDubins, type PlannedPath, type PathState } from './dubins.ts';
export * from './style.ts';
export * from './params.ts';
export * from './spec.ts';
export {
  planMove,
  planSpec,
  fittsTimingMs,
  Trajectory,
  DT_MS,
  DEFAULT_TARGET_PT,
  REST_HEADING,
  type MoveRequest,
  type Sample,
} from './plan.ts';
import * as effects from './effects.ts';
export { effects };
export {
  DEFAULT_TRAIL,
  type TrailSpec,
  type EffectFrame,
  type TrailSeg,
  type Glow,
  type Magnet,
  type Ripple,
} from './effects.ts';

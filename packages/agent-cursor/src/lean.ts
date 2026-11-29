// The arrow's lean while it travels. Ported from goat-cu @ 3de2d77 (MIT, Copyright (c) 2026 Cua AI,
// Inc.) rust/crates/cursor-overlay/src/cursor_pose.rs:134-229 (travel_rotation in lean mode, ramps,
// smoothstep, hop_length, tip_axis). GOAT 2 values: the cap is cursorSpec.rotate.maxDeg (PRD
// part3/cursor.md 6: lean at most 15 degrees) and the body offset comes from the GOAT arrow path.
import { wrapAngle, type Trajectory } from "./motion/index.ts";
import { cursorSpec } from "./spec.ts";

/** Hops shorter than this never rotate (cursor_pose.rs ROTATE_MIN_HOP_PT). */
export const ROTATE_MIN_HOP_PX = 40;
const ROTATE_RAMP_IN_SECS = 0.15;
const ROTATE_RAMP_OUT_SECS = 0.25;
const LEAN_MAX_RADIANS = (cursorSpec.rotate.maxDeg * Math.PI) / 180;

/** The upright arrow's body centre relative to its tip, from the spec path's vertices. */
function bodyOffset(): { x: number; y: number } {
  const nums = cursorSpec.arrow.path.match(/-?\d+(\.\d+)?/g)?.map(Number) ?? [];
  const xs = nums.filter((_, i) => i % 2 === 0);
  const ys = nums.filter((_, i) => i % 2 === 1);
  const mean = (v: number[]) => v.reduce((a, b) => a + b, 0) / Math.max(1, v.length);
  return { x: mean(xs) - cursorSpec.arrow.hotspot.x, y: mean(ys) - cursorSpec.arrow.hotspot.y };
}

const BODY = bodyOffset();
/** Direction from the arrow body to its tip for the upright arrow, radians, y down. */
const TIP_AXIS = Math.atan2(-BODY.y, -BODY.x);

const smoothstep = (x: number) => {
  const t = Math.min(Math.max(x, 0), 1);
  return t * t * (3 - 2 * t);
};

function ramps(t: number, arrival: number): [number, number] {
  const rampIn = Math.max(Math.min(ROTATE_RAMP_IN_SECS, arrival * 0.5), 1e-6);
  const rampOut = Math.max(Math.min(ROTATE_RAMP_OUT_SECS, arrival * 0.5), 1e-6);
  return [smoothstep(t / rampIn), smoothstep((arrival - t) / rampOut)];
}

function hopLength(traj: Trajectory): number {
  const a = traj.samples[0];
  const b = traj.end();
  return a ? Math.hypot(b.x - a.x, b.y - a.y) : 0;
}

/**
 * Lean in radians from upright, t seconds into the move: toward the direction of travel, at most
 * the spec's cap, upright at the start, at arrival and after it, and on hops under 40 px.
 */
export function leanAt(traj: Trajectory, t: number): number {
  if (t >= traj.arrivalT || hopLength(traj) < ROTATE_MIN_HOP_PX) return 0;
  const a = traj.samples[0]!;
  const b = traj.end();
  const chord = Math.atan2(b.y - a.y, b.x - a.x);
  const [pIn, pOut] = ramps(t, traj.arrivalT);
  const [vx, vy] = traj.velocityAt(t);
  const travel = Math.hypot(vx, vy) > 1 ? Math.atan2(vy, vx) : chord;
  const target = wrapAngle(chord - TIP_AXIS) + wrapAngle(travel - chord);
  return LEAN_MAX_RADIANS * Math.tanh(target / LEAN_MAX_RADIANS) * pIn * pOut;
}

// Mobile's motion entry until apps/mobile adopts @goat2/motion (packages/motion, frontend lattice L2-leaf, which this
// L1 package may not import): only what mobile reads. apps/web/src/motion/motionCoreParity.test.ts pins these values and
// this behaviour to @goat2/motion so the two cannot drift.
export { MOTION_TOKENS } from "./tokens.ts";
export { createWorkShimmerArbiter, type WorkShimmerArbiter } from "./shimmerArbiter.ts";

// Moved to @goat2/client (Cut 2B): the web seam imports it from there; v1 callers keep this path.
export * from "@goat2/client/bot-face-motion";
import type { FaceMotion } from "@goat2/client/bot-face-motion";

// Only v1 tests call this, so it stays with v1 instead of shipping in @goat2/client without a caller.
/** How much of a cycle the eyes hold still. */
export function faceMotionStillFraction(motion: FaceMotion): number {
  let still = 0;
  for (let index = 1; index < motion.frames.length; index++) {
    const previous = motion.frames[index - 1];
    const frame = motion.frames[index];
    if (previous === undefined || frame === undefined) continue;
    if (
      previous.x === frame.x &&
      (previous.y ?? 0) === (frame.y ?? 0) &&
      previous.scaleY === frame.scaleY &&
      (previous.yawDeg ?? 0) === (frame.yawDeg ?? 0)
    ) {
      still += frame.at - previous.at;
    }
  }
  return still;
}

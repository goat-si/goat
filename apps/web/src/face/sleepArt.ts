// The still picture of a sleeping face: head tilted and lowered, closed lids that curve down, GOAT's ears hanging. The
// numbers come from the engine's rest picture (scripts/build-sleep-art.ts), so nothing jumps when the face starts to move.
import { GOAT_SLEEP_DOME, GOAT_SLEEP_LEFT } from "./sleepArt.gen.ts";

export { GOAT_SLEEP, MEMBER_SLEEP } from "./sleepArt.gen.ts";

/** A closed lid around its middle, and the width of its line. */
export const SLEEP_LID = "M-1.4 0Q0 1.7 1.4 0";
export const SLEEP_LID_WIDTH = 1.2;

/** Mirrored points run backwards, so every outline keeps its direction and one nonzero fill joins them. */
const mirrored = (points: string): string =>
  points
    .split(" ")
    .reverse()
    .map((value, i, all) => (i % 2 === 0 ? (24 - Number(all[i + 1])).toFixed(2) : all[i - 1]))
    .join(" ");

export const GOAT_SLEEP_BODY = GOAT_SLEEP_DOME + GOAT_SLEEP_LEFT.map((part) => `M${part}ZM${mirrored(part)}Z`).join("");

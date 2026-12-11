import { MOTION } from "@goat2/client/motion-tokens";

export const MOBILE_SHAPE = {
  /** Same as --radius-card in global.css. */
  card: 16,
  group: { ios: 24, android: 28 },
  toast: 26,
  glass: 32,
} as const;

export const MOBILE_COMPOSER = {
  regular: { borderRadius: 27, paddingVertical: 2 },
  large: { borderRadius: 31, paddingVertical: 9 },
  controlMinSize: { ios: 44, android: 48 },
} as const;

export const MOBILE_MOTION = MOTION;

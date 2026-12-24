// The light on the edge of a body that is nearly black. On a dark page its outline would be lost, so the theme lights it
// from around (--g3d-edge, clear in light). The colour stays the person's. The canvas paints the same (facePainter.ts).

export const CLEAR = "rgb(255 255 255 / 0)";

/** Whether a colour (#RRGGBB) is too dark to stand out from a dark page: darker than about #303030. */
export function isNearBlack(hex: string): boolean {
  const value = Number.parseInt(hex.slice(1), 16);
  return (2 * (value >> 16) + 5 * ((value >> 8) & 255) + (value & 255)) / 8 < 48;
}

/** Lies in the box of the body, or in this one in face units. */
export function EdgeLight({ id, box }: { readonly id: string; readonly box?: string }) {
  return (
    <radialGradient id={id} {...(box === undefined ? {} : { gradientUnits: "userSpaceOnUse", cx: 0, cy: 0, r: 1, gradientTransform: box })}>
      <stop offset="55%" stopColor={CLEAR} />
      <stop offset="100%" stopColor={`var(--g3d-edge, ${CLEAR})`} />
    </radialGradient>
  );
}

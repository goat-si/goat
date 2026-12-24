import type { CSSProperties } from "react";

/** A card has no edge of its own; high contrast draws one, and the focus ring takes its place (app.css --card-outline). */
const EDGE = { outline: "var(--card-outline)", outlineOffset: -1 } as const satisfies CSSProperties;

/** The card of a page made of cards (DESIGN.md §2.1 --surface-card): lighter than its floor, no border, no shadow. */
export const CARD_SURFACE = {
  backgroundColor: "var(--surface-card)",
  borderRadius: "var(--radius-card)",
  ...EDGE,
} as const satisfies CSSProperties;

/** A card one line high. The card corner would make it a capsule, so it takes the corner of a control. */
export const STRIP_SURFACE = {
  backgroundColor: "var(--surface-card)",
  borderRadius: "var(--radius-control)",
  ...EDGE,
} as const satisfies CSSProperties;

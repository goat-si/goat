import type { CSSProperties } from "react";

/** The card of a page made of cards (DESIGN.md §2.1 --surface-card): lighter than its floor, no border, no shadow. */
export const CARD_SURFACE = {
  backgroundColor: "var(--surface-card)",
  borderRadius: "var(--radius-card)",
} as const satisfies CSSProperties;

/** A card one line high. The card corner would make it a capsule, so it takes the corner of a control. */
export const STRIP_SURFACE = {
  backgroundColor: "var(--surface-card)",
  borderRadius: "var(--radius-control)",
} as const satisfies CSSProperties;

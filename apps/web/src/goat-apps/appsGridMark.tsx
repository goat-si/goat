/** The GOAT Apps mark for the rail and tab strips: a 2x2 grid in one 1.75px stroke (ICON-SYSTEM-01). A plain function,
 * not a component, so the entry carries no memo slots for it. */
export const appsMark = (size: number, stroke = "currentColor") => (
  <svg width={size} height={size} viewBox="0 0 20 20" aria-hidden="true" fill="none" stroke={stroke} strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" style={{ flexShrink: 0 }}>
    <rect x="2.75" y="2.75" width="5.75" height="5.75" rx="1.5" />
    <rect x="11.5" y="2.75" width="5.75" height="5.75" rx="1.5" />
    <rect x="2.75" y="11.5" width="5.75" height="5.75" rx="1.5" />
    <rect x="11.5" y="11.5" width="5.75" height="5.75" rx="1.5" />
  </svg>
);

// Match the fixed Paper rail targets even when the interface font changes the rem scale.
export const railFooterButton = {
  "data-rail-hover-target": "",
  style: { width: 30, height: 30 },
} as const;

export const railFooterIconSize = 16;

// Every count on the rail. One character sits on the icon's empty corner. A wider count rises above the icon, so it covers
// nothing at "99+" (app.css [data-rail-nav-scroll] leaves the room).
export const railCountStyle = { top: -4, right: -4, minWidth: 14, height: 14, fontSize: 12 };
export const wideRailCountStyle = { ...railCountStyle, top: -7 };
export const railCountLabel = (count: number): string => (count > 99 ? "99+" : String(count));

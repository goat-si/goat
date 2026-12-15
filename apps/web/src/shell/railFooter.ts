// Match the fixed Paper rail targets even when the interface font changes the rem scale.
export const railFooterButton = {
  "data-rail-hover-target": "",
  style: { width: 30, height: 30 },
} as const;

export const railFooterIconSize = 16;

// Leave the arrow clear when the badge widens to two or more characters.
export const railCountStyle = { top: -4, right: -4, minWidth: 14, height: 14, fontSize: 12 };
export const wideRailCountStyle = { ...railCountStyle, top: -6 };

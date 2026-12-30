// Match the composer and timeline gutter plus ChatCanvas insets. The list already accounts for
// its scrollbar. Outside the list, resolve cqi against the thread pane and keep the same centered lane.
export const CHAT_LANE_PADDING = {
  boxSizing: "border-box",
  paddingInlineStart: "calc(clamp(16px, 4.5cqi, 48px) + var(--chat-lane-inset-start, 0px))",
  paddingInlineEnd: "calc(clamp(16px, 4.5cqi, 48px) + var(--chat-lane-inset-end, 0px))",
} as const;

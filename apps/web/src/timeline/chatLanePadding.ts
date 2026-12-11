/**
 * The inline padding of a thread's chat column outside the scrolling list: the timeline's fluid gutter (lift-entry.css
 * `.messages-timeline-scroll` in a chat canvas, the same clamp the thread composer pads with) plus the lane insets
 * ChatCanvas sets for the inline details card. Inside it, v1's `.chat-content-lane` (centred, capped at
 * --chat-content-max-width) gives the column the rows and the composer stand in. The list subtracts its scrollbar
 * gutter from the same sum and gets it back from the gutter, so this omits it. `cqi` resolves against the thread pane.
 */
export const CHAT_LANE_PADDING = {
  boxSizing: "border-box",
  paddingInlineStart: "calc(clamp(16px, 4.5cqi, 48px) + var(--chat-lane-inset-start, 0px))",
  paddingInlineEnd: "calc(clamp(16px, 4.5cqi, 48px) + var(--chat-lane-inset-end, 0px))",
} as const;

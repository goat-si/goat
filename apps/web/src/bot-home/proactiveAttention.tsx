// The quiet unread dot on the main bot's sidebar and rail entries: an unread briefing or a draft waiting for review.
import { useHostSelector } from "../host/HostProvider.tsx";

export function useProactiveAttention(): boolean {
  return useHostSelector(
    (s) => (s.state.proactiveStatus?.unreadBriefings ?? 0) + (s.state.proactiveStatus?.pendingDrafts ?? 0) > 0,
    Object.is,
  );
}

/** Neutral ink, so it never reads as the accent "Needs you" dot. The entry's accessible name carries the meaning. */
export function ProactiveDot() {
  return (
    <span
      aria-hidden="true"
      data-proactive-attention-dot=""
      style={{ backgroundColor: "var(--fg-muted)", borderRadius: 999, display: "inline-block", flexShrink: 0, height: 7, width: 7 }}
    />
  );
}

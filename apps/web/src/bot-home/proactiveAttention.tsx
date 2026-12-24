// The quiet unread dot on the main bot's sidebar and rail entries: a briefing or a waiting draft the person has not had
// on screen. Opening the chat clears the dot and leaves the briefing unread on the host, so its card stays.
import { useState } from "react";
import { useHostSelector } from "../host/HostProvider.tsx";

/** What the chat last showed, kept for this window only: a reload marks unread briefings again. */
interface ProactiveSeen {
  readonly briefingId: string | null;
  readonly briefingAtMs: number;
  readonly drafts: number;
}

const NOTHING_SEEN: ProactiveSeen = { briefingId: null, briefingAtMs: 0, drafts: 0 };

/** Call from one always-mounted component. `chatOnScreen`: the main bot's chat is the view being shown. */
export function useProactiveAttention(chatOnScreen: boolean): boolean {
  const status = useHostSelector((s) => s.state.proactiveStatus, Object.is);
  const [seen, setSeen] = useState(NOTHING_SEEN);
  if (!status) return false;
  const latest = status.latestBriefing;
  const shown = chatOnScreen ? latest : undefined;
  const next: ProactiveSeen = {
    briefingId: shown ? shown.id : seen.briefingId,
    briefingAtMs: shown ? shown.createdAtMs : seen.briefingAtMs,
    // Off screen the count only goes down, so a draft that replaces a sent one counts as new.
    drafts: chatOnScreen ? status.pendingDrafts : Math.min(seen.drafts, status.pendingDrafts),
  };
  if (next.briefingId !== seen.briefingId || next.briefingAtMs !== seen.briefingAtMs || next.drafts !== seen.drafts) {
    setSeen(next);
  }
  // An older briefing that becomes the latest again (the newer one was dismissed elsewhere) stays quiet.
  const newBriefing =
    status.unreadBriefings > 0 &&
    (!latest || (latest.id !== next.briefingId && latest.createdAtMs >= next.briefingAtMs));
  return newBriefing || status.pendingDrafts > next.drafts;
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

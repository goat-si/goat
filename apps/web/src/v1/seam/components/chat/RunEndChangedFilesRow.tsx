// GOAT 2 seam (Part 5, 2026-12-10): a run that was stopped, failed or lost before it wrote any assistant text has no
// message to carry its changed-files card (v1 anchors it on the run's last assistant message,
// threadCheckpoints.ts:52-63 @916b5ccc1b2, so v1 shows none). GOAT 2 draws the same card under the row holding the
// run's end ("Run interrupted", or its error in the work log); deriveRows.ts picks that row.
import { use } from "react";
import { AssistantChangedFilesSection } from "../../../components/chat/TimelineAssistantRows";
import { TimelineRowCtx, type TimelineRow } from "../../../components/chat/timelineRowContext";

export function RunEndChangedFilesRow({ row }: { row: Extract<TimelineRow, { kind: "event" | "work" }> }) {
  const ctx = use(TimelineRowCtx);
  if (!row.turnDiffSummary || !ctx.onOpenTurnDiff) return null;
  return (
    <AssistantChangedFilesSection
      turnSummary={row.turnDiffSummary}
      routeThreadKey={ctx.routeThreadKey}
      resolvedTheme={ctx.resolvedTheme}
      onOpenTurnDiff={ctx.onOpenTurnDiff}
    />
  );
}

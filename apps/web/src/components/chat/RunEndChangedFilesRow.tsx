// When a run ends before producing assistant text, deriveRows anchors its changed files
// to the end event or work log error instead.
import { use } from "react";
import { AssistantChangedFilesSection } from "./TimelineAssistantRows";
import { TimelineRowCtx, type TimelineRow } from "./timelineRowContext";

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

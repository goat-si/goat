// GOAT 2 seam (rescue port of 781fad223c, checkpoint safety): the "Roll back" action in v1's expanded checkpoint
// inspector (V2ItemInspector.tsx:602-616 @916b5ccc1b2). v1 shows it only for a ready checkpoint. GOAT 2 also shows it,
// focusable but inert (aria-disabled), while the host is still checking or failed to load the thread's authoritative
// checkpoint turns, so the action never maps a guessed turn; its tooltip says which.
import { use } from "react";
import { RotateCcwIcon } from "~/components/solar";
import { useWebT } from "../../../../i18n/index.ts";
import { Button } from "../../../components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { TimelineCheckpointPendingContext, useTimelineThreadId } from "../../goat2/timeline/threadContext.ts";

export function CheckpointRollbackButton(props: {
  readonly ready: boolean;
  readonly sourceThreadId: string | undefined;
  readonly onRollback: () => void;
}) {
  const contextPending = use(TimelineCheckpointPendingContext);
  const timelineThreadId = useTimelineThreadId();
  const tr = useWebT();
  // An item inherited from another thread (fork history) is not covered by this timeline's checkpoint read.
  const pending = timelineThreadId && props.sourceThreadId !== timelineThreadId ? null : contextPending;
  if (!props.ready && pending !== "checking" && pending !== "error") return null;
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            size="xs"
            variant="outline"
            aria-disabled={pending !== null || undefined}
            onClick={() => {
              if (pending === null) props.onRollback();
            }}
          />
        }
      >
        <RotateCcwIcon className="size-3" />
        {tr("chat.rollBack")}
      </TooltipTrigger>
      {pending !== null ? (
        <TooltipPopup>{tr(pending === "error" ? "rollback.checkpoints.failed" : "rollback.checkpoints.checking")}</TooltipPopup>
      ) : null}
    </Tooltip>
  );
}

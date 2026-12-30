// While checking checkpoints or after a lookup failure, keep the button focusable for its tooltip
// but disable rollback to avoid guessing the target turn.
import { use } from "react";
import { RotateCcwIcon } from "~/components/solar";
import { useWebT } from "../../i18n/index.ts";
import { Button } from "../ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { TimelineCheckpointPendingContext, useTimelineThreadId } from "../../timeline/threadContext.ts";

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

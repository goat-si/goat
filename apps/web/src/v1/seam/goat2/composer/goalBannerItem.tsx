// GOAT 2 seam wrapper around the byte-frozen v1 `goalBannerItem`
// (`apps/web/src/v1/components/chat/ThreadActivityBanners.tsx`).
// Provides ChatGPT.app-parity 1-click Pause / Resume / Clear controls wired to the non-chat
// `goal_control` ClientFrame without injecting chat messages or modifying byte-frozen v1 files.
import type { GoalControlAction } from "@goat2/contracts-rs";
import type { OrchestrationV2ProviderGoal, ThreadId } from "@goat2/contracts";
import { presentProviderGoal } from "@goat2/client-runtime/state/thread-execution";
import { webT } from "../../../../i18n/index.ts";
import type { ComposerBannerStackItem } from "../../../components/chat/ComposerBannerStack";
import { goalBannerItem as v1GoalBannerItem } from "../../../components/chat/ThreadActivityBanners";
import { Button } from "../../../components/ui/button";

export interface Goat2GoalBannerInput {
  readonly threadId: ThreadId;
  readonly goal: OrchestrationV2ProviderGoal;
  readonly isWorking: boolean;
  readonly disabled?: boolean;
  readonly onGoalControl: (action: GoalControlAction, failureMessage: string) => Promise<void>;
}

const NOOP_SEND = async () => {};

export function goalBannerItem(input: Goat2GoalBannerInput): ComposerBannerStackItem {
  const { goal, isWorking, disabled = false, onGoalControl } = input;
  const base = v1GoalBannerItem({
    threadId: input.threadId,
    goal,
    isWorking,
    onSendCommand: NOOP_SEND,
  });
  const presentation = presentProviderGoal(goal, isWorking);
  const canPause = goal.status === "active";
  const canResume = presentation.canResume && !isWorking;
  return {
    ...base,
    actions: (
      <>
        {canPause ? (
          <Button
            size="xs"
            variant="ghost"
            disabled={disabled}
            onClick={() => void onGoalControl("pause", "Failed to pause goal.")}
          >
            {webT("settings.routines.pauseButton")}
          </Button>
        ) : null}
        {canResume ? (
          <Button
            size="xs"
            variant="ghost"
            disabled={disabled}
            onClick={() => void onGoalControl("resume", "Failed to resume goal.")}
          >
            {webT("settings.routines.resumeButton")}
          </Button>
        ) : null}
        <Button
          size="xs"
          variant="ghost"
          disabled={disabled}
          onClick={() => void onGoalControl("clear", "Failed to clear goal.")}
        >
          {webT("agents.clear")}
        </Button>
      </>
    ),
  };
}

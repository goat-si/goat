import { worktreeSetupPresentation } from "../worktree-setup-state";
import { worktreeSetupHandedOff } from "../worktree-setup-card";
import type { ThreadFeedRow } from "../pending-thread-feed";
import type { ThreadFeedProps } from "./types";

/** Where the worktree setup card, its details link or the preparing header sit in the feed. */
export function deriveThreadFeedSetupRows(
  props: Pick<ThreadFeedProps, "worktreeSetup" | "worktreeSetupDetails" | "preparingWorktree" | "latestRun">,
  presentedFeed: ReadonlyArray<ThreadFeedRow>,
) {
  const setupPresentation = worktreeSetupPresentation({
    hasSetup: !!props.worktreeSetup,
    preparing: !!props.preparingWorktree,
  });
  const finishedSetupDetails =
    !props.worktreeSetup &&
    props.worktreeSetupDetails &&
    props.worktreeSetupDetails.snapshot.phase === "done" &&
    !props.worktreeSetupDetails.snapshot.stages.some((stage) => stage.status === "failed") &&
    worktreeSetupHandedOff(props.worktreeSetupDetails);
  const setupAnchorIndex = presentedFeed.findIndex(
    (entry) => entry.type === "message" && entry.message.role === "user",
  );
  const setupPrompt = presentedFeed[setupAnchorIndex];
  const setupRunId =
    setupPrompt?.type === "message"
      ? (setupPrompt.message.runId ??
        (presentedFeed.filter((entry) => entry.type === "message" && entry.message.role === "user")
          .length === 1
          ? (props.latestRun?.runId ?? `runless:${setupPrompt.id}`)
          : `runless:${setupPrompt.id}`))
      : null;
  const setupFoldRowId =
    props.worktreeSetup &&
    worktreeSetupHandedOff(props.worktreeSetup) &&
    props.worktreeSetup.snapshot.phase === "running"
      ? (presentedFeed.find(
          (entry, index) =>
            index > setupAnchorIndex && entry.type === "run-fold" && entry.runId === setupRunId,
        )?.id ?? null)
      : null;
  return { setupPresentation, finishedSetupDetails, setupAnchorIndex, setupFoldRowId };
}

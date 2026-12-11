import type { RunId } from "@goat2/contracts";
import {
  useEffect,
  useEffectEvent,
  useRef,
  useState,
  type Dispatch,
  type SetStateAction,
} from "react";
import type { ThreadFeedLatestRun } from "../../../lib/threadActivity";
import type { ThreadFeedRow } from "../pending-thread-feed";
import { nextSettleAnchorId } from "../turn-settle";
import type { ThreadFeedInteractionState } from "./types";

/**
 * When the latest run changes, an interrupted run unfolds, a run that is no longer latest folds
 * back, and a settling run anchors its reply until the folded rows have measured.
 */
export function useThreadFeedSettleAnchor(
  latestRun: ThreadFeedLatestRun | null,
  presentedFeed: ReadonlyArray<ThreadFeedRow>,
  expandedTurnIds: ReadonlySet<RunId>,
  setInteractionState: Dispatch<SetStateAction<ThreadFeedInteractionState>>,
) {
  const settleAnchorFrameRef = useRef<number | null>(null);
  // An interrupted run unfolds; a run that is no longer latest folds back.
  const [previousLatestRun, setPreviousLatestRun] = useState(latestRun);
  // A settling run folds its work above its reply; anchor the reply, not the user message above.
  const [settleAnchorId, setSettleAnchorId] = useState<string | null>(null);
  if (previousLatestRun !== latestRun) {
    setPreviousLatestRun(latestRun);
    setSettleAnchorId((anchor) =>
      nextSettleAnchorId(anchor, previousLatestRun, latestRun, presentedFeed),
    );
    const latest = latestRun;
    const previous = previousLatestRun;
    if (latest && previous) {
      if (latest.runId !== previous.runId) {
        if (expandedTurnIds.has(previous.runId)) {
          setInteractionState((current) => {
            const next = new Set(current.expandedTurnIds);
            next.delete(previous.runId);
            return { ...current, expandedTurnIds: next };
          });
        }
      } else if (previous.status === "running" && latest.status === "interrupted") {
        setInteractionState((current) => ({
          ...current,
          expandedTurnIds: new Set(current.expandedTurnIds).add(latest.runId),
        }));
      }
    }
  }
  const settleAnchorIndex =
    settleAnchorId === null ? -1 : presentedFeed.findIndex((row) => row.id === settleAnchorId);
  const releaseSettleAnchorAfterLayout = useEffectEvent(() => {
    if (settleAnchorFrameRef.current !== null) cancelAnimationFrame(settleAnchorFrameRef.current);
    settleAnchorFrameRef.current = requestAnimationFrame(() => {
      settleAnchorFrameRef.current = requestAnimationFrame(() => {
        settleAnchorFrameRef.current = null;
        setSettleAnchorId(null);
      });
    });
  });
  // oxlint-disable-next-line goat/react-effect-budget -- the fold's rows measure after commit; release the anchor once they settle
  useEffect(() => {
    if (settleAnchorId === null) return;
    releaseSettleAnchorAfterLayout();
    return () => {
      if (settleAnchorFrameRef.current !== null) cancelAnimationFrame(settleAnchorFrameRef.current);
      settleAnchorFrameRef.current = null;
    };
  }, [settleAnchorId]);
  return { settleAnchorId, settleAnchorIndex, releaseSettleAnchorAfterLayout };
}

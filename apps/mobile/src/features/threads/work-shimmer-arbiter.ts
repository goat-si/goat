import { createWorkShimmerArbiter, type WorkShimmerArbiter } from "@goat2/client/motion";
import { createContext, useContext, useEffect, useState, useSyncExternalStore } from "react";

export { createWorkShimmerArbiter, type WorkShimmerArbiter };

export const WorkShimmerArbiterContext = createContext<WorkShimmerArbiter | null>(null);
/** The index of the feed entry a label renders in; -1 outside feed entries. */
export const FeedEntryShimmerContext = createContext(-1);

let lastLabel = 0;
const nextLabel = () => ++lastLabel;
const subscribeNothing = () => () => {};
const ownerNothing = () => null;

/** Whether this label may run its shimmer now. Without an arbiter every eligible label may. */
export function useWorkShimmerTurn(eligible: boolean): boolean {
  const arbiter = useContext(WorkShimmerArbiterContext);
  const rank = useContext(FeedEntryShimmerContext);
  const [label] = useState(nextLabel);
  // oxlint-disable-next-line goat/react-effect-budget -- holds this label's claim in the screen's shimmer arbiter while it may animate
  useEffect(() => {
    if (arbiter === null || !eligible) return;
    arbiter.claim(label, rank);
    return () => arbiter.release(label);
  }, [arbiter, eligible, label, rank]);
  const owner = useSyncExternalStore(
    arbiter?.subscribe ?? subscribeNothing,
    arbiter?.owner ?? ownerNothing,
  );
  return arbiter === null ? eligible : eligible && owner === label;
}

import { createWorkShimmerArbiter, type WorkShimmerArbiter } from "@goat2/client/motion";
import { createContext, use, useEffect, useState, useSyncExternalStore, type ReactNode } from "react";

const WebWorkShimmerArbiterContext = createContext<WorkShimmerArbiter | null>(null);

let lastWebShimmerLabel = 0;
const nextWebShimmerLabel = () => ++lastWebShimmerLabel;
const subscribeNothing = () => () => undefined;
const ownerNothing = () => null;

/**
 * Provides a per-timeline shimmer arbiter so at most one work row shimmers at a time on Web,
 * matching Mobile's single-shimmer discipline.
 */
export function WebWorkShimmerArbiterProvider({ children }: { readonly children: ReactNode }) {
  const [arbiter] = useState(createWorkShimmerArbiter);
  return <WebWorkShimmerArbiterContext value={arbiter}>{children}</WebWorkShimmerArbiterContext>;
}

/**
 * Claims the timeline's single shimmer slot while `eligible` is true. Without an enclosing
 * provider, every eligible caller is allowed so standalone rows and unit tests keep working.
 */
export function useWebWorkShimmerTurn(eligible: boolean, rank = 0): boolean {
  const arbiter = use(WebWorkShimmerArbiterContext);
  const [label] = useState(nextWebShimmerLabel);

  // oxlint-disable-next-line goat/react-effect-budget -- holds this row's claim in the timeline shimmer arbiter while eligible
  useEffect(() => {
    if (arbiter === null || !eligible) return;
    arbiter.claim(label, rank);
    return () => arbiter.release(label);
  }, [arbiter, eligible, label, rank]);

  const owner = useSyncExternalStore(
    arbiter?.subscribe ?? subscribeNothing,
    arbiter?.owner ?? ownerNothing,
    ownerNothing,
  );
  return arbiter === null ? eligible : eligible && owner === label;
}

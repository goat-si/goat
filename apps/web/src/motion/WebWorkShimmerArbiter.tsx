import { createWorkShimmerArbiter, type WorkShimmerArbiter } from "@goat2/motion";
import { createContext, use, useEffect, useState, useSyncExternalStore, type ReactNode } from "react";

const WebWorkShimmerArbiterContext = createContext<WorkShimmerArbiter | null>(null);

let lastWebShimmerLabel = 0;
const nextWebShimmerLabel = () => ++lastWebShimmerLabel;
const subscribeNothing = () => () => undefined;
const ownerNothing = () => null;

/** Only one work row per timeline may shimmer at a time, matching mobile. */
export function WebWorkShimmerArbiterProvider({ children }: { readonly children: ReactNode }) {
  const [arbiter] = useState(createWorkShimmerArbiter);
  return <WebWorkShimmerArbiterContext value={arbiter}>{children}</WebWorkShimmerArbiterContext>;
}

/** Standalone rows can shimmer without a provider. */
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

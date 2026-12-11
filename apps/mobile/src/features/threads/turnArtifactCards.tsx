import type { EnvironmentId, RunId, ThreadId } from "@goat2/contracts";
import { decodeRemoteMachineThreadId } from "@goat2/client";
import { createContext, lazy, Suspense, use } from "react";
import { View } from "react-native";
import type { Target } from "./turnArtifactCards.logic";

const ArtifactChip = lazy(() => import("./TurnArtifactChip").then((module) => ({ default: module.ArtifactChip })));
export const TurnArtifactsContext = createContext<ReadonlyMap<string, readonly Target[]>>(new Map());

export function TurnArtifactCards(props: { readonly runId: RunId | null; readonly environmentId: EnvironmentId; readonly threadId: ThreadId }) {
  const targets = use(TurnArtifactsContext);
  if (props.runId === null || decodeRemoteMachineThreadId(props.threadId) !== null) return null;
  const items = targets.get(props.runId);
  if (items === undefined || items.length === 0) return null;
  return <View className="mt-2 gap-1.5"><Suspense fallback={null}>{items.map((target) => <ArtifactChip key={target.key} target={target} environmentId={props.environmentId} />)}</Suspense></View>;
}

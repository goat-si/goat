// Mounts the Live Orchestration Board while one is open. The board and its live host subscription live in the
// deferred chunk (OrchestrationBoard.tsx) so nothing of it is fetched or kept in first-frame JS until a board opens.
import { deferredSurface } from "../deferredSurface.ts";
import { useOrchestrationBoardGroup, type BoardClient } from "../features/orchestration/index.ts";
import type { OpenOrchestrationBoardProps } from "./OrchestrationBoard.tsx";

const DeferredOpenBoard = deferredSurface<OpenOrchestrationBoardProps>(
  () => import("./OrchestrationBoard.tsx").then((m) => m.OpenOrchestrationBoard),
  { reloadGuard: "orchestration-board" },
);

interface HostProps {
  readonly client: BoardClient | null;
  readonly onOpenThread: (key: string) => void;
  readonly onError: (message: string) => void;
}

export function OrchestrationBoardHost({ client, onOpenThread, onError }: HostProps) {
  const groupId = useOrchestrationBoardGroup();
  if (groupId === null || client === null) return null;
  return <DeferredOpenBoard groupId={groupId} client={client} onOpenThread={onOpenThread} onError={onError} />;
}

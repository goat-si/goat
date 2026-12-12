// Mounts the Live Orchestration Board while one is open. The board is its own chunk (deferredSurface): nothing of it is
// fetched until a board opens. A closed board reads and sends nothing; an open one reads the thread groups feed the
// sidebar already keeps and the cards the client already holds (remote members' cards come over the existing Pen 2 card
// subscription), so opening it subscribes to nothing new on the host.
import { useSyncExternalStore } from "react";
import { deferredSurface } from "../../deferredSurface.ts";
import { closeOrchestrationBoard, useOrchestrationBoardGroup } from "./boardState.ts";
import type { OrchestrationBoardProps } from "./OrchestrationBoard.tsx";
import type { BoardClient } from "./boardModel.ts";
import { useThreadGroups } from "./useThreadGroups.ts";

const DeferredBoard = deferredSurface<OrchestrationBoardProps>(() =>
  import("./OrchestrationBoard.tsx").then((m) => m.OrchestrationBoard),
);

export function preloadOrchestrationBoard(): Promise<void> {
  return DeferredBoard.preload();
}

interface HostProps {
  readonly client: BoardClient | null;
  readonly onOpenThread: (key: string) => void;
  readonly onError: (message: string) => void;
}

export function OrchestrationBoardHost({ client, onOpenThread, onError }: HostProps) {
  const groupId = useOrchestrationBoardGroup();
  if (groupId === null || client === null) return null;
  return <OpenBoard groupId={groupId} client={client} onOpenThread={onOpenThread} onError={onError} />;
}

function OpenBoard({ groupId, client, onOpenThread, onError }: { readonly groupId: string; readonly client: BoardClient } & Omit<HostProps, "client">) {
  const feed = useThreadGroups(client);
  const snapshot = useSyncExternalStore(client.subscribe, client.getSnapshot, client.getSnapshot);
  const group = feed.groups.find((g) => g.groupId === groupId) ?? null;
  return (
    <DeferredBoard
      group={group}
      cards={snapshot.state.cards}
      client={client}
      onClose={closeOrchestrationBoard}
      onOpenThread={(key) => {
        closeOrchestrationBoard();
        onOpenThread(key);
      }}
      onError={onError}
    />
  );
}

// The host client surface the board UI needs beyond board calls (Cycle 06): member thread cards for names and live runs,
// and the stop commands LiveRescueMenu sends. Kept narrow so component tests pass a plain object.
import { useSyncExternalStore } from "react";
import type { OrchestrationRequest } from "@goat2/contracts-rs";
import type { ThreadCard } from "@goat2/contracts-rs";
import { cardsSubscribeOf } from "../../lib/cardsSubscribe.ts";
import type { BoardSource } from "./boardSource.ts";

export interface BoardHostClient extends BoardSource {
  readonly subscribe: (cb: () => void) => () => void;
  readonly subscribeCards?: (cb: () => void) => () => void;
  readonly getSnapshot: () => { readonly connection?: string | undefined; readonly state: { readonly cards: Readonly<Record<string, ThreadCard>> } };
  readonly command: (body: { readonly type: "stop_thread"; readonly threadId: string }) => Promise<{ readonly ok: boolean; readonly error?: { readonly message?: string } | undefined }>;
  readonly changeOrchestration: (request: OrchestrationRequest) => Promise<{ readonly ok: boolean; readonly error?: { readonly message?: string } | undefined; readonly value?: { readonly forceStop?: { readonly status: string } } | undefined }>;
}

/** One member thread's card: direct key lookup with fallback to scoped remote card ids. */
export function useMemberCard(client: BoardHostClient, threadKey: string): ThreadCard | undefined {
  return useSyncExternalStore(
    cardsSubscribeOf(client),
    () => {
      const cards = client.getSnapshot().state.cards;
      const direct = cards[threadKey];
      if (direct) return direct;
      for (const card of Object.values(cards)) {
        if (!card.machine && card.id === threadKey) return card;
      }
      return undefined;
    },
    () => undefined,
  );
}


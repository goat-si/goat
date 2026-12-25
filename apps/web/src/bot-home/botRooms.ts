// Conversations several bots share (board_action list_bot_rooms), one read per client shared by whoever shows them: when
// the first one mounts, when the host link opens, and again while shown, since the host pushes no list of them. A host
// without the action refuses it: what was read before stays, else there are none to show.
import { useSyncExternalStore } from "react";
import type { BotRoom } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { useClient } from "../host/HostProvider.tsx";
import { visibleInterval } from "../lib/visibleInterval.ts";

/** The host reads every board to answer, and new shared conversations are rare. Previews come from the cards at once. */
const BOT_ROOMS_REFRESH_MS = 120_000;
/** After a refusal: an older host has no such list, a busy one may answer later. */
const BOT_ROOMS_RETRY_MS = 600_000;
const NONE: readonly BotRoom[] = [];

interface RoomStore {
  readonly get: () => readonly BotRoom[];
  readonly subscribe: (listener: () => void) => () => void;
}

const stores = new WeakMap<HostClient, RoomStore>();

function sameRooms(a: readonly BotRoom[], b: readonly BotRoom[]): boolean {
  return a.length === b.length && a.every((room, i) => {
    const other = b[i];
    return other !== undefined && room.boardId === other.boardId && room.lastEventAt === other.lastEventAt && room.botIds.join() === other.botIds.join();
  });
}

export function botRoomStore(client: HostClient): RoomStore {
  const existing = stores.get(client);
  if (existing) return existing;
  let rooms = NONE;
  let quietUntil = 0;
  let wasOpen = false;
  let stop: (() => void) | null = null;
  let stopRefresh: (() => void) | null = null;
  let readAt = 0;
  const listeners = new Set<() => void>();
  const read = () => {
    if (Date.now() < quietUntil) return;
    readAt = Date.now();
    client.boardAction({ action: "list_bot_rooms" }).then((result) => {
      const answer = result.ok ? result.value?.boardAction : undefined;
      if (answer?.action === "list_bot_rooms") {
        if (sameRooms(rooms, answer.result.rooms)) return;
        rooms = answer.result.rooms;
        for (const listener of listeners) listener();
      } else if (!result.ok && client.getSnapshot().connection === "open") quietUntil = Date.now() + BOT_ROOMS_RETRY_MS;
    }, () => undefined);
  };
  const store: RoomStore = {
    get: () => rooms,
    subscribe: (listener) => {
      listeners.add(listener);
      if (listeners.size === 1) {
        wasOpen = client.getSnapshot().connection === "open";
        if (wasOpen) queueMicrotask(read);
        stop = client.subscribe(() => {
          const open = client.getSnapshot().connection === "open";
          // A reconnect can reach a newer host.
          if (open && !wasOpen) { quietUntil = 0; read(); }
          wasOpen = open;
        });
        // Coming back to the window reads again only when a read was due meanwhile.
        const refresh = () => { if (wasOpen) read(); };
        stopRefresh = visibleInterval(refresh, BOT_ROOMS_REFRESH_MS, { onShow: () => { if (Date.now() - readAt >= BOT_ROOMS_REFRESH_MS) refresh(); } });
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size > 0) return;
        stop?.();
        stop = null;
        stopRefresh?.();
        stopRefresh = null;
      };
    },
  };
  stores.set(client, store);
  return store;
}

const noSubscribe = () => () => undefined;

/** The shared conversations. With fewer than two bots there can be none, and nothing is asked. */
export function useBotRooms(enabled: boolean): readonly BotRoom[] {
  const store = botRoomStore(useClient());
  return useSyncExternalStore(enabled ? store.subscribe : noSubscribe, enabled ? store.get : () => NONE, () => NONE);
}

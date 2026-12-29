// Keep this the only static board import in the thread and sidebar so the store,
// UI, styles and strings load together on demand.
import { lazy, useSyncExternalStore } from "react";

type StatusWatchable = { readonly watchHostStatus?: (cb: (status: { readonly boardWs?: boolean; readonly remoteBoard?: boolean } | null) => void) => () => void };

/** Latest host_status.boardWs per client (board_ws/1). */
const capability = new WeakMap<object, { local: boolean; remote: boolean }>();

export function useBoardCapability(client: StatusWatchable, remote = false): boolean {
  return useSyncExternalStore(
    (onChange) => client.watchHostStatus?.((status) => { capability.set(client, { local: status?.boardWs === true, remote: status?.boardWs === true && status.remoteBoard === true }); onChange(); }) ?? (() => {}),
    () => capability.get(client)?.[remote ? "remote" : "local"] === true,
  );
}

const surface = () => import("./BoardSurface.tsx");
export const LazyBoard = lazy(surface);
/** After a #6059 move: offer (never perform) joining the new parent's board. */
export const loadJoinBoardOffer = () => surface().then((module) => module.offerJoinBoard);

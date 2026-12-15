// Thread board entry points for the thread screen (Cycle 06): the only board module the thread screen and the sidebar
// import statically, so it stays small (first-frame budget). The capability check reads host_status.boardWs; the board
// store, UI, CSS and strings load with the one lazy board chunk (BoardSurface.tsx). The board shows as the right panel's
// Board tab (part "panel") with its needs-you count (part "count") on that tab and on the header's panel toggle.
import { lazy, useSyncExternalStore } from "react";

type StatusWatchable = { readonly watchHostStatus?: (cb: (status: { readonly boardWs?: boolean } | null) => void) => () => void };

/** Latest host_status.boardWs per client (board_ws/1). */
const capability = new WeakMap<object, boolean>();

/** Whether the connected host serves thread boards over the WebSocket. */
export function useBoardCapability(client: StatusWatchable): boolean {
  return useSyncExternalStore(
    (onChange) => client.watchHostStatus?.((status) => { capability.set(client, status?.boardWs === true); onChange(); }) ?? (() => {}),
    () => capability.get(client) === true,
  );
}

const surface = () => import("./BoardSurface.tsx");
/** The right panel's Board pane (part "panel") or its needs-you count (part "count"). */
export const LazyBoard = lazy(surface);
/** After a #6059 move: offer (never perform) joining the new parent's board. */
export const loadJoinBoardOffer = () => surface().then((module) => module.offerJoinBoard);

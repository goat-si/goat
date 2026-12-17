// After a thread moves under a new parent (#6059 set_thread_parent), offer to put it on that parent's board. Moving
// never joins by itself: only the person's click on Join sends join_thread. Shown only when the host serves boards and
// the parent already has a writable board. Once joined, the toast offers Open board: the parent's right panel on its
// Board tab.
import "../i18n/groups/board.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { webT } from "../i18n/index.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import { boardSourceFor, boardIdOf, runBoardAction, type BoardSource } from "../features/board/index.ts";

export interface JoinBoardOffer {
  readonly source: BoardSource;
  readonly machine?: MachineRef;
  readonly parentThreadId: string;
  readonly parentTitle: string;
  readonly threadId: string;
  /** Shows the parent's board (opens the parent thread with its right panel on the Board tab); the joined toast's action. */
  readonly openBoard?: (() => void) | undefined;
}

/** host_status.boardWs as the client last heard it (the status feed replays its latest frame to a new watcher). */
function boardWsOn(source: JoinBoardOffer["source"], machine?: MachineRef): boolean {
  let on = false;
  const stop = source.watchHostStatus?.((status) => { on = status?.boardWs === true && (!machine || status.remoteBoard === true); });
  stop?.();
  return on;
}

/** Ask the host whether the parent has a board and, if so, show the opt-in toast. Resolves whether it was shown. */
export async function offerJoinBoard({ source: client, machine, parentThreadId, parentTitle, threadId, openBoard }: JoinBoardOffer): Promise<boolean> {
  if (!boardWsOn(client, machine)) return false;
  const source = boardSourceFor(client, machine);
  const boardId = boardIdOf(parentThreadId);
  const summary = await runBoardAction(source, { action: "summary", boardId });
  if (!summary.ok || !summary.value.summary || summary.value.summary.tombstoned || summary.value.summary.readOnly) return false;
  const join = async () => {
    const joined = await runBoardAction(source, { action: "join_thread", boardId, threadId });
    toastManager.add(!joined.ok ? { type: "error", title: webT("board.joinFailed") }
      : openBoard ? { type: "success", title: webT("board.joined"), actionProps: { children: webT("board.open"), onClick: openBoard } }
      : { type: "success", title: webT("board.joined") });
  };
  toastManager.add({
    type: "info",
    title: webT("board.joinPrompt", { title: parentTitle }),
    timeout: 0,
    actionProps: { children: webT("board.join"), onClick: () => void join() },
  });
  return true;
}


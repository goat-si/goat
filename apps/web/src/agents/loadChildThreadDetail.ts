// The activity of an agent that runs as a GOAT thread of its own: watches that thread while the detail is open and
// publishes when it, or its card, changed. The client wakes its listeners for every thread's streamed text, so a frame
// that left this thread alone publishes nothing.
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { ThreadView } from "../host/store.ts";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import type { ThreadCard } from "../host/wire.ts";
import type { AgentDetailData, LoadAgentDetail } from "./AgentDetail.tsx";
import type { AgentEntry } from "./model.ts";

export function loadChildThreadDetail(
  client: HostClient,
  child: string,
  agent: AgentEntry,
  signal: AbortSignal,
  onUpdate: Parameters<LoadAgentDetail>[2],
): Promise<AgentDetailData> {
  return new Promise((resolve, reject) => {
    let unsubscribe = () => {};
    let settled = false;
    let shownView: ThreadView | undefined;
    let shownCard: ThreadCard | undefined;
    const machine = client.getSnapshot().state.cards[child]?.machine;
    const releaseMachine = machine ? client.holdMachineInterest(machine, "focus", { open: true }) : () => {};
    const unwatch = client.watchThread(child);
    const abort = () => { signal.removeEventListener("abort", abort); unsubscribe(); unwatch(); releaseMachine(); if (!settled) reject(new DOMException("Aborted", "AbortError")); };
    signal.addEventListener("abort", abort, { once: true });
    const update = () => {
      const { threads, cards } = client.getSnapshot().state;
      const view = threads[child];
      if (view?.subscriptionError) {
        signal.removeEventListener("abort", abort); unsubscribe(); unwatch(); releaseMachine();
        if (settled) onUpdate?.({ kind: "error", message: view.subscriptionError });
        else { settled = true; reject(new Error(view.subscriptionError)); }
        return;
      }
      const childCard = cards[child];
      if (!view?.caughtUp || (view === shownView && childCard === shownCard)) return;
      shownView = view;
      shownCard = childCard;
      const items = view.lines.slice(-256).flatMap((line) => line.type === "item.completed" && (!agent.runId || line.runId === agent.runId) && isKnownTurnItem(line.item) ? [line.item] : []);
      const response = items.filter((item) => item.type === "assistant_message" && item.phase === "final_answer").at(-1);
      const activity = items.filter((item) => item.type !== "assistant_message" && item.type !== "user_message").slice(-20).map((item) => item.title || item.type.replaceAll("_", " ")).join("\n") || null;
      const childCwd = effectiveThreadCwd(childCard);
      const folds = view.foldedTurns ? { foldedTurns: view.foldedTurns, foldPages: view.foldPages, onExpandFoldedTurn: (runId: string) => client.expandFoldedTurn(child, runId) } : {};
      const data = { kind: "available" as const, activity, finalResponse: response && response.type === "assistant_message" ? response.text : null, thread: { lines: view.lines, streaming: view.streaming, running: view.running, streamKinds: view.streamKinds, ...(childCwd ? { cwd: childCwd } : {}), ...(childCard?.fenced ? { stopped: true } : {}), ...folds } };
      if (settled) onUpdate?.(data); else { settled = true; resolve(data); }
    };
    unsubscribe = client.subscribe(update);
    if (signal.aborted) abort(); else update();
  });
}

// GOAT 2 seam (P3-R): one command row's output as v1's CommandOutputPanel reads it (client-runtime CommandOutputView),
// from GOAT 2's host state. v1 streamed it from its server's CommandOutputHub (orchestration.subscribeCommandOutput,
// CommandOutputHub.ts @916b5ccc1b2): a bounded tail while the command runs, then the final output. GOAT 2 has the same
// pieces in the client: a running row (ThreadView.running, host item_started), its live output (HostState.toolOutput,
// text_append command_output, woken at most every 100 ms), and when it finished, the output on its item.completed line or,
// when the log omitted it, the host's get_turn_item (hostItems.ts).
// Perf: the live text is fed to v1's terminal model incrementally (only the new tail of each wake), so a 1 MiB stream costs
// one pass, not one per wake; nothing is recomputed when the row's own text and status did not change.
import type { CommandOutputView } from "@goat/client-runtime/state/command-output";
import { appendTerminalOutput, EMPTY_TERMINAL_OUTPUT } from "@goat/shared/terminalOutput";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom } from "effect/reactivity";
import type { HostClient } from "../../../../host/client.ts";
import type { HostState } from "../../../../host/store.ts";
import { appAtomRegistry } from "../../../rpc/atomRegistry";
import { fetchTurnItemDetail, TurnItemDetailError, timelineHostAtom } from "./hostItems.ts";

/** What the row shows now: live text (running or not), a logged final output, or "ask the host". */
export type OutputSource =
  | { readonly kind: "text"; readonly text: string; readonly running: boolean }
  | { readonly kind: "fetch" };

/** Where this row's output comes from in the current host state. */
export function commandOutputSource(state: HostState, threadId: string, itemId: string): OutputSource {
  const view = state.threads[threadId];
  const running = view?.running[itemId] !== undefined;
  const live = state.toolOutput[threadId]?.[itemId];
  if (live !== undefined) return { kind: "text", text: live.text, running };
  if (running) return { kind: "text", text: "", running: true };
  const lines = view?.lines ?? [];
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i]!;
    if (line.type !== "item.completed" || line.item.id !== itemId) continue;
    const output = (line.item as { output?: unknown }).output;
    return typeof output === "string" ? { kind: "text", text: output, running: false } : { kind: "fetch" };
  }
  return { kind: "fetch" };
}

/** Characters of the previous text compared to tell growth from a replacement (the store only appends, or resends whole
 * from offset 0 on a resync); comparing them all would cost the whole output on every wake. */
const GROWTH_PROBE = 256;

/** Feed only what is new since \`prev\` (same text grown at its end); otherwise start over. */
export function advanceOutput(prev: { readonly text: string; readonly view: CommandOutputView } | null, text: string, running: boolean): CommandOutputView {
  if (prev !== null && text === prev.text) return running === prev.view.running ? prev.view : { output: prev.view.output, running };
  const n = prev?.text.length ?? 0;
  if (prev !== null && text.length > n && text.slice(Math.max(0, n - GROWTH_PROBE), n) === prev.text.slice(-GROWTH_PROBE)) {
    return { output: appendTerminalOutput(prev.view.output, text.slice(n)), running };
  }
  return { output: text.length === 0 ? EMPTY_TERMINAL_OUTPUT : appendTerminalOutput(EMPTY_TERMINAL_OUTPUT, text), running };
}

type OutputResult = AsyncResult.AsyncResult<CommandOutputView, TurnItemDetailError>;
const fail = (message: string): OutputResult => AsyncResult.failure(Cause.fail(new TurnItemDetailError(message)));

/** The atom one mounted CommandOutputPanel reads; it follows the host while mounted. */
export const commandOutputFamily = Atom.family((key: string) => {
  const [threadId = "", itemId = ""] = JSON.parse(key) as [string, string];
  return Atom.make((get): OutputResult => {
    const client: HostClient | null = appAtomRegistry.get(timelineHostAtom);
    if (client === null) return fail("Not connected to this Mac's GOAT.");
    let shown: { text: string; view: CommandOutputView } | null = null;
    let fetching = false;
    let cancelled = false;
    let lastResult: OutputResult = AsyncResult.initial(true);
    // Unchanged thread view and output map: nothing of this row changed (other threads and cards wake us too).
    let seen: { view: unknown; outputs: unknown } | null = null;
    const compute = (): OutputResult => {
      const state = client.getSnapshot().state;
      const view = state.threads[threadId];
      const outputs = state.toolOutput[threadId];
      if (seen !== null && seen.view === view && seen.outputs === outputs) return lastResult;
      seen = { view, outputs };
      const source = commandOutputSource(state, threadId, itemId);
      if (source.kind === "text") {
        fetching = false;
        const next = advanceOutput(shown, source.text, source.running);
        if (shown !== null && next === shown.view) return lastResult;
        shown = { text: source.text, view: next };
        return AsyncResult.success(next);
      }
      // Ask the host only for a caught-up view: during a reset's replay the row has no source yet (review P2 on 3f4fcac).
      if (!fetching && view?.caughtUp === true) {
        fetching = true;
        const settle = (result: () => OutputResult) => {
          // Apply only if the row still needs the host's answer (a replay may have brought it back running).
          if (cancelled || !fetching || commandOutputSource(client.getSnapshot().state, threadId, itemId).kind !== "fetch") return;
          lastResult = result();
          get.setSelf(lastResult);
        };
        fetchTurnItemDetail(client, threadId, itemId).then(
          ({ item }) => settle(() => {
            if (item === null) return fail("Output is no longer available.");
            const output = item.type === "command_execution" && typeof item.output === "string" ? item.output : "";
            shown = { text: output, view: advanceOutput(null, output, false) };
            return AsyncResult.success(shown.view);
          }),
          (error: unknown) => settle(() => fail(error instanceof TurnItemDetailError ? error.message : "Couldn't load this item.")),
        );
      }
      return lastResult;
    };
    const unsubscribe = client.subscribe(() => {
      const next = compute();
      if (next !== lastResult) {
        lastResult = next;
        get.setSelf(next);
      }
    });
    get.addFinalizer(() => {
      cancelled = true;
      unsubscribe();
    });
    lastResult = compute();
    return lastResult;
  });
});

export const commandOutputKey = (threadId: string, itemId: string) => JSON.stringify([threadId, itemId]);

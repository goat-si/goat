// GOAT 2 seam (P3-R): one command row's output as v1's CommandOutputPanel reads it (CommandOutputView),
// from GOAT 2's host state. v1 streamed it from its server's CommandOutputHub (orchestration.subscribeCommandOutput,
// CommandOutputHub.ts @916b5ccc1b2): a bounded tail while the command runs, then the final output. GOAT 2 has the same
// pieces in the client: a running row (ThreadView.running, host item_started), its live output (HostState.toolOutput,
// text_append command_output, woken at most every 100 ms), and when it finished, the output on its item.completed line or,
// when the log omitted it, the host's get_turn_item (hostItems.ts).
// Perf: the live text is fed to v1's terminal model incrementally (only the new tail of each wake), so a 1 MiB stream costs
// one pass, not one per wake; nothing is recomputed when the row's own text and status did not change.
import { appendTerminalOutput, EMPTY_TERMINAL_OUTPUT, type TerminalOutputState } from "@goat2/shared/terminalOutput";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom } from "effect/reactivity";
import type { HostClient } from "../host/client.ts";
import type { HostState } from "../host/store.ts";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { fetchTurnItemDetail, findHistoryAddress, historyAddressRevisionAtom, TurnItemDetailError, timelineHostAtom } from "./hostItems.ts";
import type { HistoryAddress } from "./projectThread.ts";
import { parseItemKey } from "./itemKeys.ts";
import { thisMachineEn } from "../i18n/machine.ts";

/** One command row's output as a client holds it. */
export interface CommandOutputView {
  readonly output: TerminalOutputState;
  /** False once the command settled and "output" is final. */
  readonly running: boolean;
}

/** What the row shows now: live text (running or not), a logged final output, or "ask the host". */
export type OutputSource =
  | { readonly kind: "text"; readonly text: string; readonly running: boolean; readonly base?: number; readonly rev?: number }
  | { readonly kind: "fetch" };

/** Where this row's output comes from in the current host state. */
export function commandOutputSource(state: HostState, threadId: string, key: string, mapped?: { ownerThreadId: string; address: HistoryAddress }): OutputSource {
  const owner = mapped?.ownerThreadId ?? threadId;
  const view = state.threads[owner];
  const inherited = mapped !== undefined && mapped.address.sourceThreadId !== owner;
  const lines = inherited ? view?.inherited?.segments.find((segment) => segment.threadId === threadId)?.lines ?? [] : view?.lines ?? [];
  // A row is (runId, itemId) (itemKeys.ts): a plain id is the run that completed it first, else the live item's run.
  const { itemId, runId: keyRunId } = mapped ? { itemId: mapped.address.originalItemId, runId: mapped.address.originalRunId } : parseItemKey(key);
  let runId = keyRunId;
  if (runId === null) {
    const first = lines.find((line) => line.type === "item.completed" && line.item.id === itemId);
    runId = first?.type === "item.completed" ? first.runId : (!inherited ? view?.running[itemId]?.runId ?? null : null);
  }
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i];
    if (line === undefined) continue;
    if (line.type !== "item.completed" || line.item.id !== itemId || (runId !== null && line.runId !== runId)) continue;
    const output = (line.item as { output?: unknown }).output;
    if (typeof output === "string") return { kind: "text", text: output, running: false };
    // The log omitted it: the live output this client kept for that run, without asking the host (owner P1 2026-12-01).
    const kept = inherited ? undefined : state.toolOutput[owner]?.[itemId];
    if (kept !== undefined && kept.finishedRunId === line.runId) return { kind: "text", text: kept.text, running: false, ...(kept.base ? { base: kept.base } : {}), ...(kept.rev ? { rev: kept.rev } : {}) };
    return { kind: "fetch" };
  }
  // Not finished in its run: the live output, which is the live run's.
  const started = inherited ? undefined : view?.running[itemId];
  const running = started !== undefined && (runId === null || started.runId === null || started.runId === runId);
  const found = inherited ? undefined : state.toolOutput[owner]?.[itemId];
  // A finished output kept for another run (an engine reused the id) is not this row's.
  const live = found !== undefined && (found.finishedRunId === undefined || runId === null || found.finishedRunId === runId) ? found : undefined;
  // base: the host kept only the command's last units (E2 bounded tail); v1 shows "Earlier output not shown".
  if (live !== undefined) return { kind: "text", text: live.text, running, ...(live.base ? { base: live.base } : {}), ...(live.rev ? { rev: live.rev } : {}) };
  if (running) return { kind: "text", text: "", running: true };
  return { kind: "fetch" };
}

/** Characters of the previous text compared to tell growth from a replacement (the store appends, or resends from its
 * base on a resync); comparing them all would cost the whole output on every wake. */
const GROWTH_PROBE = 256;

/** What a row has shown: the text (the stream from unit base on) and v1's view of it. */
export interface ShownOutput { readonly text: string; readonly view: CommandOutputView; readonly base?: number; readonly rev?: number }

/** Feed only what is new since `prev` (the same stream grown at its end, also when its kept start moved on); otherwise
 * start over. A stream whose start is not kept (base > 0) shows as truncated (v1 CommandOutputPanel). */
export function advanceOutput(prev: ShownOutput | null, text: string, running: boolean, base = 0, rev = 0): CommandOutputView {
  const prevBase = prev?.base ?? 0;
  // The host replaced the output since it was shown (rev): a replacement may change text already shown, so build it again.
  if (prev !== null && (prev.rev ?? 0) !== rev) prev = null;
  if (prev !== null && text === prev.text && base === prevBase) return running === prev.view.running ? prev.view : { output: prev.view.output, running };
  const view = (output: CommandOutputView["output"]): CommandOutputView => ({ output: base > 0 && !output.truncated ? { ...output, truncated: true } : output, running });
  if (prev !== null) {
    // Positions in the whole stream: what was shown ends at prevEnd; the new text runs from base to its end.
    const prevEnd = prevBase + prev.text.length;
    const at = prevEnd - base;
    // Only while the kept start stays or moves on: a stream whose start comes back (the finished command's whole output
    // after a live tail) is built again, so what its restored start sets (colors, cursor moves) applies.
    if (base >= prevBase && at >= 0 && at < text.length) {
      const probe = Math.min(GROWTH_PROBE, at, prev.text.length);
      if (text.slice(at - probe, at) === prev.text.slice(prev.text.length - probe)) return view(appendTerminalOutput(prev.view.output, text.slice(at)));
    }
  }
  return view(text.length === 0 ? EMPTY_TERMINAL_OUTPUT : appendTerminalOutput(EMPTY_TERMINAL_OUTPUT, text));
}

type OutputResult = AsyncResult.AsyncResult<CommandOutputView, TurnItemDetailError>;
const fail = (message: string): OutputResult => AsyncResult.failure(Cause.fail(new TurnItemDetailError(message)));

/** The atom one mounted CommandOutputPanel reads; it follows the host while mounted. */
export const commandOutputFamily = Atom.family((key: string) => {
  const [threadId = "", itemId = ""] = JSON.parse(key) as [string, string];
  return Atom.make((get): OutputResult => {
    get(historyAddressRevisionAtom);
    const client: HostClient | null = appAtomRegistry.get(timelineHostAtom);
    if (client === null) return fail(`Not connected to ${thisMachineEn()}'s GOAT.`);
    let shown: ShownOutput | null = null;
    let fetching = false;
    let cancelled = false;
    let lastResult: OutputResult = AsyncResult.initial(true);
    // Unchanged thread view and output map: nothing of this row changed (other threads and cards wake us too).
    let seen: { view: unknown; outputs: unknown } | null = null;
    const compute = (): OutputResult => {
      const state = client.getSnapshot().state;
      const mapped = findHistoryAddress(client, threadId, itemId);
      const owner = mapped?.ownerThreadId ?? threadId;
      const view = state.threads[owner];
      const outputs = state.toolOutput[owner];
      if (seen !== null && seen.view === view && seen.outputs === outputs) return lastResult;
      seen = { view, outputs };
      const source = commandOutputSource(state, threadId, itemId, mapped);
      if (source.kind === "text") {
        fetching = false;
        const next = advanceOutput(shown, source.text, source.running, source.base ?? 0, source.rev ?? 0);
        if (shown !== null && next === shown.view) return lastResult;
        shown = { text: source.text, view: next, ...(source.base ? { base: source.base } : {}), ...(source.rev ? { rev: source.rev } : {}) };
        return AsyncResult.success(next);
      }
      // Ask the host only for a caught-up view: during a reset's replay the row has no source yet (review P2 on 3f4fcac).
      if (!fetching && view?.caughtUp === true) {
        fetching = true;
        const settle = (result: () => OutputResult) => {
          // Apply only if the row still needs the host's answer (a replay may have brought it back running).
          if (cancelled || !fetching || commandOutputSource(client.getSnapshot().state, threadId, itemId, findHistoryAddress(client, threadId, itemId)).kind !== "fetch") return;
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
    const onUpdate = () => {
      const next = compute();
      if (next !== lastResult) {
        lastResult = next;
        get.setSelf(next);
      }
    };
    const initialMapped = findHistoryAddress(client, threadId, itemId);
    const owner = initialMapped?.ownerThreadId ?? threadId;
    let unsubscribe: () => void;
    if (typeof client.subscribeThread === "function" && typeof client.subscribeToolOutput === "function") {
      const unsubThread = client.subscribeThread(owner, onUpdate);
      const unsubOutput = client.subscribeToolOutput(owner, onUpdate);
      unsubscribe = () => {
        unsubThread();
        unsubOutput();
      };
    } else {
      unsubscribe = client.subscribe(onUpdate);
    }
    get.addFinalizer(() => {
      cancelled = true;
      unsubscribe();
    });
    lastResult = compute();
    return lastResult;
  });
});

export const commandOutputKey = (threadId: string, itemId: string) => JSON.stringify([threadId, itemId]);

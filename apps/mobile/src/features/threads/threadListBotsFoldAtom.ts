import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { Atom } from "effect/reactivity";

import { environmentThreadShells } from "../../state/threads";
import { rowKey, runningBotCodingThreads, sameBotsFoldRows } from "./threadListBotsFoldRows";

export const BOT_CODING_HOLD_MS = 2500;

const stateAtom = Atom.make(() => ({
  holds: new Map<string, number>(),
  previousRows: [] as ReadonlyArray<EnvironmentThreadShell>,
})).pipe(Atom.keepAlive);

/** A single membership used by both the fold and the list. */
export const runningBotCodingThreadsAtom = Atom.make((get) => {
  const state = get(stateAtom);
  const { holds } = state;
  const threads = get(environmentThreadShells.quietThreadShellsAtom);
  const running = runningBotCodingThreads(threads);
  // Fast path: when no bot coding threads are running or held, avoid allocating a 9,639-entry Map.
  if (running.length === 0 && holds.size === 0) {
    if (state.previousRows.length === 0) return state.previousRows;
    state.previousRows = [];
    return state.previousRows;
  }
  const now = Date.now();
  const runningKeys = new Set(running.map(rowKey));
  for (const key of runningKeys) holds.set(key, Infinity);
  // Look up only the small set of held keys instead of indexing all threads into a full Map.
  const heldThreads = new Map<string, EnvironmentThreadShell>();
  for (const thread of threads) {
    const key = rowKey(thread);
    if (holds.has(key)) heldThreads.set(key, thread);
  }
  for (const [key, until] of holds) {
    const thread = heldThreads.get(key);
    if (!thread || thread.archivedAt !== null || thread.source.botWorkKind !== "coding") {
      holds.delete(key);
    } else if (!runningKeys.has(key)) {
      if (until === Infinity) holds.set(key, now + BOT_CODING_HOLD_MS);
      else if (until <= now) holds.delete(key);
    }
  }
  const next = [...running, ...[...holds.keys()].filter((key) => !runningKeys.has(key)).flatMap((key) => {
    const thread = heldThreads.get(key);
    return thread ? [thread] : [];
  })];
  const deadline = Math.min(...[...holds.values()].filter(Number.isFinite));
  if (Number.isFinite(deadline)) {
    const timer = setTimeout(() => get.refreshSelf(), Math.max(0, deadline - now));
    get.addFinalizer(() => clearTimeout(timer));
  }
  if (sameBotsFoldRows(state.previousRows, next)) return state.previousRows;
  state.previousRows = next;
  return next;
}).pipe(Atom.keepAlive, Atom.withLabel("mobile-running-bot-coding-threads"));

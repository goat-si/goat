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
  const { holds } = get(stateAtom);
  const state = get(stateAtom);
  const threads = get(environmentThreadShells.quietThreadShellsAtom);
  const now = Date.now();
  const running = runningBotCodingThreads(threads);
  const runningKeys = new Set(running.map(rowKey));
  const available = new Map(threads.map((thread) => [rowKey(thread), thread]));
  for (const key of runningKeys) holds.set(key, Infinity);
  for (const [key, until] of holds) {
    const thread = available.get(key);
    if (!thread || thread.archivedAt !== null || thread.source.botWorkKind !== "coding") {
      holds.delete(key);
    } else if (!runningKeys.has(key)) {
      if (until === Infinity) holds.set(key, now + BOT_CODING_HOLD_MS);
      else if (until <= now) holds.delete(key);
    }
  }
  const next = [...running, ...[...holds.keys()].filter((key) => !runningKeys.has(key)).flatMap((key) => {
    const thread = available.get(key);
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

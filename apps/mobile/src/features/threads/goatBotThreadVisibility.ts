import { AsyncResult, Atom } from "effect/reactivity";

import { mobilePreferencesAtom } from "../../state/preferences";
import { environmentThreadShells } from "../../state/threads";
import { runningBotCodingThreadsAtom } from "./threadListBotsFoldAtom";
import { rowKey } from "./threadListBotsFoldRows";

const NO_KEYS: ReadonlySet<string> = new Set();
let previous: ReadonlySet<string> = NO_KEYS;

/**
 * GOAT Bot's observation threads that thread lists leave out, keyed `environmentId:threadId`,
 * plus the threads the "Bots · N running" fold shows (running or held between turns) with their subagent and delegated
 * children: those stay with the fold even while this device shows GOAT Bot threads, so a thread is never in both.
 * Lists, moves and held orders all read this one set; it keeps its identity while its members stay the same.
 */
export const hiddenGoatBotThreadKeysAtom = Atom.make((get) => {
  const preferences = get(mobilePreferencesAtom);
  const shown = AsyncResult.isSuccess(preferences) && preferences.value.showGoatBotThreads === true;
  const folded = foldedThreadKeys(get);
  const next = shown ? folded : unionOf(get(environmentThreadShells.goatBotObservationThreadKeysAtom), folded);
  if (next.size === previous.size && [...next].every((key) => previous.has(key))) return previous;
  previous = next.size === 0 ? NO_KEYS : next;
  return previous;
  // Kept: moves and held orders read it outside React, between list renders.
}).pipe(Atom.keepAlive, Atom.withLabel("mobile-hidden-goat-bot-thread-keys"));

function unionOf(a: ReadonlySet<string>, b: ReadonlySet<string>): ReadonlySet<string> {
  if (b.size === 0) return a;
  if (a.size === 0) return b;
  return new Set([...a, ...b]);
}

/** The fold's threads and every subagent or delegated child below them. */
function foldedThreadKeys(get: Atom.AtomContext): ReadonlySet<string> {
  const rows = get(runningBotCodingThreadsAtom);
  if (rows.length === 0) return NO_KEYS;
  const folded = new Set(rows.map(rowKey));
  const threads = get(environmentThreadShells.quietThreadShellsAtom);
  let changed = true;
  while (changed) {
    changed = false;
    for (const thread of threads) {
      const key = rowKey(thread);
      if (folded.has(key)) continue;
      const parent = thread.lineage.relationshipToParent === "subagent" ? thread.lineage.parentThreadId : null;
      const launcher = thread.source.launchedBy;
      const delegatedParent = launcher?.kind === "launch" && launcher.via === "delegate_task"
        ? `${launcher.environmentId ?? thread.environmentId}:${launcher.threadId}` : null;
      if ((parent !== null && folded.has(`${thread.environmentId}:${parent}`)) || (delegatedParent !== null && folded.has(delegatedParent))) {
        folded.add(key);
        changed = true;
      }
    }
  }
  return folded;
}

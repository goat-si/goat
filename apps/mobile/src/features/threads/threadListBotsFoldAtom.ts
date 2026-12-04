import type { EnvironmentThreadShell } from "@goat/client-runtime/state/shell";
import { Atom } from "effect/reactivity";

import { environmentThreadShells } from "../../state/threads";
import { runningBotCodingThreads, sameBotsFoldRows } from "./threadListBotsFoldRows";

let previousRows: ReadonlyArray<EnvironmentThreadShell> = [];

/**
 * The running bot coding threads for the Threads list's fold. It reads every thread shell,
 * subagent children included: a bot's `thread.start` coding work is a child of its session,
 * which the navigation list leaves out. Rows read only the thread's key, title and machine, so
 * the list keeps its identity until one of those, or membership, changes.
 */
export const runningBotCodingThreadsAtom = Atom.make((get) => {
  const next = runningBotCodingThreads(get(environmentThreadShells.quietThreadShellsAtom));
  if (sameBotsFoldRows(previousRows, next)) return previousRows;
  previousRows = next;
  return next;
}).pipe(Atom.withLabel("mobile-running-bot-coding-threads"));

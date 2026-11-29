// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/state/threads.ts @916b5cc. GOAT 2 threads come from the host log (seam goat2/timeline), not v1 thread atoms: no deferred work to page in, no live subagent details.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Cause from "effect/Cause";
import { Atom, AsyncResult } from "effect/reactivity";
import type { AtomCommand } from "@goat/client-runtime/state/runtime";
import type { ScopedThreadRef } from "@goat/contracts";
import type * as DateTime from "effect/DateTime";

const noHistory = new Error("GOAT 2 replays the whole thread; there is no earlier history to load.");

export const threadEnvironment: {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  readonly loadEarlierHistory: AtomCommand<any, { readonly _tag: "error" }, Error>;
} = {
  loadEarlierHistory: {
    label: "thread:load-earlier-history",
    run: async () => AsyncResult.failure(Cause.fail(noHistory)),
  },
};

interface Goat2LiveSubagent {
  readonly id: string;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  readonly status: any;
  readonly startedAt: DateTime.Utc | null;
  readonly completedAt: DateTime.Utc | null;
}
const noThread = Atom.make<{ readonly projection: { readonly subagents?: ReadonlyArray<Goat2LiveSubagent> } } | null>(null);

export const environmentThreadDetails = {
  threadAtom: (_ref: ScopedThreadRef) => noThread,
} as const;

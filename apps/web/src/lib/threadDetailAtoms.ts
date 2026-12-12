// Seam (lane F, gap G6) for v1 packages/client-runtime/src/state/threadDetail.ts @916b5ccc1b2: v1's thread detail atoms (RPC
// thread state) are not carried. The lifted decision inbox reads only the type of the four detail atoms it takes
// (threadDetail.ts:679-700); GOAT 2 provides them from the host log in seam state/decisionInbox.ts.
import type { ScopedThreadRef, Handoff } from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import type { PendingThreadRequests } from "./threadRequests.ts";
import type { EnvironmentThreadStatus } from "./threadState.ts";

// eslint-disable-next-line @typescript-eslint/no-unused-vars -- keep Atom namespace import referenced for declaration parity
type _AtomNs = typeof Atom;
export declare function createEnvironmentThreadDetailAtoms(): {
  readonly pendingRequestsAtom: (ref: ScopedThreadRef) => Atom.Atom<PendingThreadRequests | null>;
  readonly pendingHandoffsAtom: (ref: ScopedThreadRef) => Atom.Atom<ReadonlyArray<Handoff>>;
  readonly statusAtom: (ref: ScopedThreadRef) => Atom.Atom<EnvironmentThreadStatus>;
  readonly errorAtom: (ref: ScopedThreadRef) => Atom.Atom<string | null>;
};

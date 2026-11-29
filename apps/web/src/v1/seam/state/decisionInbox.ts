// Seam (lane F, gap G6; structure/71) for v1 apps/web/src/state/decisionInbox.ts @916b5ccc1b2: v1's file builds the inbox with
// the lifted createDecisionInboxAtoms (packages/client-runtime/src/state/decisionInbox.ts, verbatim) from v1's catalog,
// thread shells, presentations, thread details and decision feed (state/decisionInbox.ts:10-16). GOAT 2 gives it the same
// inputs from the host (seam goat2/inbox/source.ts): one environment (this machine's host, connected while the client
// is), thread shells from the cards (seam goat2/sidebar/cardShell.ts: a needs_you card is a thread with a pending
// approval or input), and each waiting thread's open requests as v1 pending approvals / user inputs (the dock's
// dockRequests, seam goat2/dock/requests.ts). No decision feed yet (lane C's inbox feed, structure/71 I-9): v1 then counts
// waiting threads (decisionInbox.ts:383-405) and lists every open request routed to the person; GOAT 2 has no approval
// handoffs, so pendingHandoffsAtom is empty.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, Handoff, ScopedThreadRef } from "@goat/contracts";
import { createDecisionInboxAtoms } from "@goat/client-runtime/state/decision-inbox";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import type { PendingThreadRequests } from "@goat/client-runtime/state/thread-requests";
import type { EnvironmentThreadStatus } from "@goat/client-runtime/state/threads";
import type { EnvironmentCatalogState } from "../packages/client-runtime/src/state/connections.ts";
import type { EnvironmentPresentation } from "../packages/client-runtime/src/connection/presentation.ts";
import type { ConnectionCatalogEntry } from "../packages/client-runtime/src/connection/index.ts";
import * as Option from "effect/Option";
import { Atom } from "effect/reactivity";
import { GOAT2_ENVIRONMENT_ID, GOAT2_ENVIRONMENT_LABEL } from "../goat2/environment";
import { cardShell } from "../goat2/sidebar/cardShell";
import { dockRequests } from "../goat2/dock/requests";
import { inboxSourceAtom, type Goat2InboxThread } from "../goat2/inbox/source";

const entry: ConnectionCatalogEntry = {
  target: { _tag: "PrimaryConnectionTarget", label: GOAT2_ENVIRONMENT_LABEL },
  profile: Option.none(),
  enabled: true,
};
const catalogValueAtom = Atom.make<EnvironmentCatalogState>({ isReady: true, entries: new Map([[GOAT2_ENVIRONMENT_ID, entry]]) });

const connectedAtom = Atom.make((get) => get(inboxSourceAtom).connected);
const presentationFamily = Atom.family((environmentId: EnvironmentId) =>
  Atom.make((get): EnvironmentPresentation | null =>
    environmentId !== GOAT2_ENVIRONMENT_ID
      ? null
      : {
          entry,
          connection: { phase: get(connectedAtom) ? "connected" : "reconnecting", error: null, traceId: null },
          serverConfig: null,
          refusedRouteIds: [],
        }),
);

const threadShellsAtom = Atom.make((get): ReadonlyArray<EnvironmentThreadShell> => {
  const cards = get(inboxSourceAtom).cards;
  const shells: EnvironmentThreadShell[] = [];
  for (const card of Object.values(cards)) {
    if (card.archivedAt) continue;
    const shell = cardShell(card, cards);
    if (shell) shells.push(shell);
  }
  return shells;
});

// One v1 request list per loaded thread object, so an unchanged thread keeps its list (and v1's items keep theirs).
const pendingByThread = new WeakMap<Goat2InboxThread, PendingThreadRequests>();
const pendingFamily = Atom.family((threadId: string) =>
  Atom.make((get): PendingThreadRequests | null => {
    const thread = get(inboxSourceAtom).threads[threadId];
    if (!thread) return null;
    let pending = pendingByThread.get(thread);
    if (!pending) {
      const dock = dockRequests(thread.open, thread.items);
      pending = { approvals: dock.approvals, userInputs: dock.userInputs };
      pendingByThread.set(thread, pending);
    }
    return pending;
  }),
);
const statusFamily = Atom.family((threadId: string) =>
  Atom.make((get): EnvironmentThreadStatus => {
    const source = get(inboxSourceAtom);
    if (!source.cards[threadId]) return "deleted";
    return source.threads[threadId]?.caughtUp ? "live" : "synchronizing";
  }),
);
const NO_HANDOFFS = Atom.make<ReadonlyArray<Handoff>>([]);
const NO_ERROR = Atom.make<string | null>(null);
const other = <A>(value: A) => Atom.make(value);
const OTHER_PENDING = other<PendingThreadRequests | null>(null);
const OTHER_STATUS = other<EnvironmentThreadStatus>("empty");

export const decisionInbox = createDecisionInboxAtoms({
  catalogValueAtom,
  threadShellsAtom,
  presentationAtom: presentationFamily,
  details: {
    pendingRequestsAtom: (ref: ScopedThreadRef) => (ref.environmentId === GOAT2_ENVIRONMENT_ID ? pendingFamily(ref.threadId) : OTHER_PENDING),
    pendingHandoffsAtom: () => NO_HANDOFFS,
    statusAtom: (ref: ScopedThreadRef) => (ref.environmentId === GOAT2_ENVIRONMENT_ID ? statusFamily(ref.threadId) : OTHER_STATUS),
    errorAtom: () => NO_ERROR,
  },
});

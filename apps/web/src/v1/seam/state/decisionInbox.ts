// Seam (lane F, gap G6; structure/71) for v1 apps/web/src/state/decisionInbox.ts @916b5ccc1b2: v1's file builds the inbox with
// the lifted createDecisionInboxAtoms (packages/client-runtime/src/state/decisionInbox.ts, verbatim) from v1's catalog,
// thread shells, presentations, thread details and decision feed (state/decisionInbox.ts:10-16). GOAT 2 gives it the same
// inputs from the host (seam goat2/inbox/source.ts): one environment (this machine's host, connected while the client
// is), thread shells from the cards (seam goat2/sidebar/cardShell.ts: a needs_you card is a thread with a pending
// approval or input; archived ones too, structure/71 §7), and each waiting thread's open requests as v1 pending
// approvals / user inputs (the dock's dockRequests, seam goat2/dock/requests.ts). The feed is GOAT 2's open requests
// (seam goat2/inbox/feed.ts), so the count is per request (structure/71 §5); until every waiting thread is loaded there
// is none and v1 counts waiting threads (decisionInbox.ts:383-405). GOAT 2 has no approval handoffs: pendingHandoffsAtom
// is empty. A thread the bridge does not watch (past its limit) has nothing pending here, so it never shows as loading.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { DecisionFeed, EnvironmentId, Handoff, ProviderRequestKind, ScopedThreadRef } from "@goat/contracts";
import { createDecisionInboxAtoms } from "../../packages/client-runtime/src/state/decisionInbox";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import type { PendingThreadRequests, ThreadPendingApproval } from "@goat/client-runtime/state/thread-requests";
import type { EnvironmentThreadStatus } from "@goat/client-runtime/state/threads";
import type { EnvironmentCatalogState } from "../packages/client-runtime/src/state/connections.ts";
import type { EnvironmentPresentation } from "../packages/client-runtime/src/connection/presentation.ts";
import type { ConnectionCatalogEntry } from "../packages/client-runtime/src/connection/index.ts";
import * as Option from "effect/Option";
import { Atom } from "effect/reactivity";
import { GOAT2_ENVIRONMENT_ID, GOAT2_ENVIRONMENT_LABEL } from "../goat2/environment";
import { cardShell } from "../goat2/sidebar/cardShell";
import { cardNeedsYouCount } from "../../../requests/needsYouCount.ts";
import { threadKey } from "../../../host/threadIdentity.ts";
import { inboxSourceAtom, type Goat2InboxThread } from "../goat2/inbox/source";
import { goat2InboxFeed, inboxDockRequests } from "../goat2/inbox/feed";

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

// Only the threads the inbox can show: each card waiting on the person and its launcher chain (the "Asked by" names).
// Shells of every card would decode thousands of changed cards in one commit after the window comes back from hidden
// (mesh-30 return gate, PRD perf.md #14); v1 builds the inbox from waiting threads only (decisionInbox.ts:383-405).
/** The cards whose shells the inbox needs: every card waiting on the person and its launcher chain. */
export function inboxShellIds(cards: Readonly<Record<string, { readonly id: string; readonly machine?: { readonly nodeId: string } | null | undefined; readonly parent?: { readonly threadId: string } | null } & Parameters<typeof cardNeedsYouCount>[0]>>): Set<string> {
  const wanted = new Set<string>();
  for (const card of Object.values(cards)) {
    if (cardNeedsYouCount(card) === 0) continue;
    for (let at: (typeof card) | undefined = card; at && !wanted.has(threadKey(at.id, at.machine)); at = at.parent ? cards[threadKey(at.parent.threadId, at.machine)] : undefined) wanted.add(threadKey(at.id, at.machine));
  }
  return wanted;
}
const threadShellsAtom = Atom.make((get): ReadonlyArray<EnvironmentThreadShell> => {
  const cards = get(inboxSourceAtom).cards;
  const shells: EnvironmentThreadShell[] = [];
  for (const id of inboxShellIds(cards)) {
    const shell = cardShell(cards[id]!, cards);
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
      const dock = inboxDockRequests(thread);
      const summaryById = new Map(thread.open.map((r) => [r.requestId, r.summary] as const));
      const cuaApprovals: ThreadPendingApproval[] = [
        ...dock.computerUsePermissions.map((request) => ({
          requestId: request.requestId,
          requestKind: "permission" as ProviderRequestKind,
          createdAt: request.createdAt,
          detail: summaryById.get(request.requestId) ?? request.missingPermissions ?? request.detail ?? "",
          ...(request.detail ? { reason: request.detail } : {}),
          options: [],
          responseCapability: "live" as const,
          supportsFeedback: false,
        })),
        ...dock.computerUseResumes.map((request) => ({
          requestId: request.requestId,
          requestKind: "permission" as ProviderRequestKind,
          createdAt: request.createdAt,
          detail: request.summary || summaryById.get(request.requestId) || "",
          ...(request.detail ? { reason: request.detail } : {}),
          options: [],
          responseCapability: "live" as const,
          supportsFeedback: false,
        })),
      ];
      pending = {
        approvals: [...cuaApprovals, ...dock.approvals],
        userInputs: dock.userInputs,
      };
      pendingByThread.set(thread, pending);
    }
    return pending;
  }),
);
const statusFamily = Atom.family((threadId: string) =>
  Atom.make((get): EnvironmentThreadStatus => {
    const source = get(inboxSourceAtom);
    if (!source.cards[threadId]) return "deleted";
    const thread = source.threads[threadId];
    if (thread) return thread.caughtUp ? "live" : "synchronizing";
    return source.waiting.includes(threadId) ? "synchronizing" : "live";
  }),
);
const NO_HANDOFFS = Atom.make<ReadonlyArray<Handoff>>([]);
const NO_ERROR = Atom.make<string | null>(null);
const other = <A>(value: A) => Atom.make(value);
const OTHER_PENDING = other<PendingThreadRequests | null>(null);
const OTHER_STATUS = other<EnvironmentThreadStatus>("empty");

const feedAtom = Atom.make((get): DecisionFeed | null => goat2InboxFeed(get(inboxSourceAtom)));
const NO_FEED = Atom.make<DecisionFeed | null>(null);

export const decisionInbox = createDecisionInboxAtoms({
  feedAtom: (environmentId: EnvironmentId) => (environmentId === GOAT2_ENVIRONMENT_ID ? feedAtom : NO_FEED),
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

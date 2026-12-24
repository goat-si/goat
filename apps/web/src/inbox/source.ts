// GOAT 2 seam (lane F, gap G6; structure/71): what v1's decision inbox reads from the GOAT 2 host. The workspace's
// InboxBridge (apps/web/src/inbox) publishes the host's thread cards, whether it is connected, and the open requests of
// every thread that waits on the person (loaded with watchThread); answers go back through the installed port as
// resolve_request (the same frames the composer dock sends). The source is an external store read by a readable atom,
// so any atom registry (atom-react's default one, or v1's appAtomRegistry that useDecisionInbox reads) sees it.
import { Atom } from "effect/reactivity";
import type { DecisionItem as HostDecisionItem, InboxUnreadable } from "@goat2/contracts-rs";
import type { ThreadCard, TurnItem } from "../host/wire.ts";
import type { Goat2OpenRequest } from "../dock/requests.ts";

export interface Goat2InboxHostFeed {
  readonly loaded: boolean;
  readonly items: ReadonlyArray<HostDecisionItem>;
  readonly unreadable?: InboxUnreadable;
  readonly unavailable?: string | null;
}

export interface Goat2InboxThread {
  readonly open: ReadonlyArray<Goat2OpenRequest>;
  readonly items: Readonly<Record<string, TurnItem>>;
  /** The thread's log is caught up (its open requests are authoritative). */
  readonly caughtUp: boolean;
}

export interface Goat2InboxSource {
  readonly connected: boolean;
  /** The host has not said yet what waits on the person, so an empty list is not an answer. */
  readonly loading?: boolean;
  /** The waiting threads the bridge watches (oldest first, up to its limit); each has an entry in threads once loaded. */
  readonly waiting: ReadonlyArray<string>;
  /** Waiting threads beyond the watch limits or unavailable on older peers, keyed by threadKey. */
  readonly unwatched?: ReadonlyArray<string>;
  readonly outdated?: ReadonlyArray<string>;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly threads: Readonly<Record<string, Goat2InboxThread>>;
  /** Canonical host SubscribeInbox feed when loaded (B-F09). */
  readonly inbox?: Goat2InboxHostFeed | null;
  /** This machine's own node id (the fleet's local machine), null while the fleet is not known. With it (null too) a
   * remote launcher never resolves to a same-id local thread; absent, an unknown machine id may (threadIdentity). */
  readonly localNodeId?: string | null;
}

/** A resolve_request body (the composer dock's, seam goat2/dock/requests.ts resolveBody / an approval decision). */
export type Goat2InboxResolve = { readonly threadId: string; readonly requestId: string } & (
  | { readonly outcome: string }
  | { readonly outcome: "answered"; readonly answers: Record<string, string | string[]> }
  | { readonly outcome: "answered"; readonly text: string }
  | { readonly outcome: "decided"; readonly optionId: string }
);

export interface Goat2InboxPort {
  /** Sends resolve_request; ok once the host took it (the request then leaves the thread's open requests). */
  resolve(body: Goat2InboxResolve): Promise<{ readonly ok: true } | { readonly ok: false; readonly message: string }>;
}

const EMPTY: Goat2InboxSource = { connected: false, waiting: [], cards: {}, threads: {} };
let source: Goat2InboxSource = EMPTY;
const listeners = new Set<() => void>();

export function setGoat2InboxSource(next: Goat2InboxSource | null): void {
  next ??= EMPTY;
  if (next === source) return;
  source = next;
  for (const listener of listeners) listener();
}

export const currentGoat2InboxSource = (): Goat2InboxSource => source;

export const inboxSourceAtom: Atom.Atom<Goat2InboxSource> = Atom.readable((get) => {
  const listener = () => get.setSelf(source);
  listeners.add(listener);
  get.addFinalizer(() => listeners.delete(listener));
  return source;
}).pipe(Atom.withLabel("goat2-inbox-source"));

let port: Goat2InboxPort | null = null;
export function installGoat2InboxPort(next: Goat2InboxPort | null): () => void {
  port = next;
  return () => { if (port === next) port = null; };
}
export const currentGoat2InboxPort = (): Goat2InboxPort | null => port;

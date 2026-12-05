// GOAT 2 seam (lane F, gap G6; structure/71): what v1's decision inbox reads from the GOAT 2 host. The workspace's
// InboxBridge (apps/web/src/inbox) publishes the host's thread cards, whether it is connected, and the open requests of
// every thread that waits on the person (loaded with watchThread); answers go back through the installed port as
// resolve_request (the same frames the composer dock sends). The source is an external store read by a readable atom,
// so any atom registry (atom-react's default one, or v1's appAtomRegistry that useDecisionInbox reads) sees it.
import { Atom } from "effect/reactivity";
import type { ThreadCard, TurnItem } from "../../../../host/wire.ts";
import type { Goat2OpenRequest } from "../dock/requests.ts";

export interface Goat2InboxThread {
  readonly open: ReadonlyArray<Goat2OpenRequest>;
  readonly items: Readonly<Record<string, TurnItem>>;
  /** The thread's log is caught up (its open requests are authoritative). */
  readonly caughtUp: boolean;
}

export interface Goat2InboxSource {
  readonly connected: boolean;
  /** The waiting threads the bridge watches (oldest first, up to its limit); each has an entry in threads once loaded. */
  readonly waiting: ReadonlyArray<string>;
  /** Every other thread waiting on the person, oldest first: local ones past the watch limit and every remote one (a
   * remote thread is never watched from here). The inbox lists each as a card row that opens the thread, and counts
   * it, so nothing waiting is dropped at 100 machines (docs/lanes/goat2_fleet_scale_100.md W2). Keys are threadKey. */
  readonly unwatched?: ReadonlyArray<string>;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly threads: Readonly<Record<string, Goat2InboxThread>>;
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

// Lane F, gap G6 (docs/structure/71): feeds v1's decision inbox (seam v1/seam/goat2/inbox/source.ts) from the host. Every
// local thread waiting on the person (a card with open asks or resends, or a needs_you card that is not only a usage
// limit; archived ones too, docs/structure/71 §7) is watched,
// oldest first up to INBOX_WATCH_LIMIT, so its open requests and their items load like an open thread's. Watches change
// one thread at a time (a thread that starts or stops waiting is the only one watched or released). Every other waiting
// thread (local past the limit, and every thread waiting on another machine, never watched from here) goes to the inbox
// as unwatched: listed as a card row and counted (docs/lanes/goat2_fleet_scale_100.md W2). The inbox gets the
// cards, the watched threads and whether the host is connected. Answers are given in the thread (docs/structure/70), so the
// port only exists for v1's lifted answer commands (resolve_request with the dock's bodies).
import { useEffect, useMemo, useRef } from "react";
import { installGoat2InboxPort, setGoat2InboxSource } from "@v1/surfaces";
import { deriveThreadCached, useClient, useHostSelector } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import type { ThreadView } from "../host/store.ts";

/** Waiting threads watched at once (each keeps its log in memory while waiting); the oldest waits first. */
export const INBOX_WATCH_LIMIT = 200;

export const waitsOnPerson = (card: ThreadCard): boolean => cardNeedsYouCount(card) > 0;

/** Remote relayed cards carry `card.machine`; local host cards omit it. */
export const isRemoteCard = (card: ThreadCard): boolean => card.machine !== undefined;

/** Local waiting cards only: remote relayed cards cannot be watched via local `subscribe_thread`. */
export const waitsOnLocalPerson = (card: ThreadCard): boolean => waitsOnPerson(card) && !isRemoteCard(card);

type Derived = ReturnType<typeof deriveThreadCached>;
type InboxThread = { readonly open: Derived["openRequests"]; readonly items: Derived["requestItems"]; readonly caughtUp: boolean };
// One entry per thread view, so an unchanged thread keeps its object (the seam caches v1's request lists by it).
const entries = new WeakMap<ThreadView, InboxThread>();
const EMPTY_CARDS: Readonly<Record<string, ThreadCard>> = {};
const EMPTY_VIEWS: Readonly<Record<string, ThreadView | undefined>> = {};

function shallowRecordEqual<T>(a: Readonly<Record<string, T>>, b: Readonly<Record<string, T>>): boolean {
  if (a === b) return true;
  const ka = Object.keys(a);
  const kb = Object.keys(b);
  if (ka.length !== kb.length) return false;
  for (const k of ka) {
    if (!Object.prototype.hasOwnProperty.call(b, k) || !Object.is(a[k], b[k])) return false;
  }
  return true;
}

/** Extracts the waiting cards (local and remote, keyed by threadKey) and their launcher parent chain, so unrelated card
 * churn never invalidates InboxBridge. Remote ones are listed, never watched (docs/lanes/goat2_fleet_scale_100.md W2). */
function selectInboxCards(allCards: Readonly<Record<string, ThreadCard>>): Readonly<Record<string, ThreadCard>> {
  let out: Record<string, ThreadCard> | null = null;
  for (const card of Object.values(allCards)) {
    if (!waitsOnPerson(card)) continue;
    for (let at: ThreadCard | undefined = card; at; at = at.parent ? allCards[threadKey(at.parent.threadId, at.machine)] : undefined) {
      if (out === null) out = {};
      const key = threadKey(at.id, at.machine);
      if (out[key] !== undefined) break;
      out[key] = at;
    }
  }
  return out ?? EMPTY_CARDS;
}

const oldestFirst = (a: ThreadCard, b: ThreadCard) => a.updatedAt.localeCompare(b.updatedAt) || a.id.localeCompare(b.id);

export function InboxBridge(): null {
  const client = useClient();
  const cards = useHostSelector((s) => selectInboxCards(s.state.cards), shallowRecordEqual);
  const connected = useHostSelector((s) => s.connection === "open", Object.is);
  const waitingKey = useMemo(
    () => Object.values(cards).filter(waitsOnLocalPerson).sort(oldestFirst).slice(0, INBOX_WATCH_LIMIT).map((c) => c.id).join("\n"),
    [cards],
  );
  const waiting = useMemo(() => (waitingKey ? waitingKey.split("\n") : []), [waitingKey]);
  // Everything else waiting on the person: local threads past the watch limit and every remote one, listed as rows.
  const unwatchedKey = useMemo(() => {
    const watched = new Set(waiting);
    return Object.values(cards)
      .filter((c) => waitsOnPerson(c) && !watched.has(threadKey(c.id, c.machine)))
      .sort(oldestFirst)
      .map((c) => threadKey(c.id, c.machine))
      .join("\n");
  }, [cards, waiting]);
  const unwatched = useMemo(() => (unwatchedKey ? unwatchedKey.split("\n") : []), [unwatchedKey]);
  // Per-thread watches: only threads that start or stop waiting are watched or released.
  const watches = useRef(new Map<string, () => void>());
  useEffect(() => {
    const keep = new Set(waiting);
    for (const [id, stop] of watches.current) if (!keep.has(id)) { stop(); watches.current.delete(id); }
    for (const id of waiting) if (!watches.current.has(id)) watches.current.set(id, client.watchThread(id));
  }, [client, waiting]);
  useEffect(() => () => {
    for (const stop of watches.current.values()) stop();
    watches.current.clear();
  }, [client]);
  const views = useHostSelector(
    (s) => {
      if (waiting.length === 0) return EMPTY_VIEWS;
      const next: Record<string, ThreadView | undefined> = {};
      for (const id of waiting) next[id] = s.state.threads[id];
      return next;
    },
    shallowRecordEqual,
  );
  useEffect(() => {
    const threads: Record<string, InboxThread> = {};
    for (const id of waiting) {
      const view = views[id];
      if (!view) continue;
      let entry = entries.get(view);
      if (!entry) {
        const derived = deriveThreadCached(view);
        entry = { open: derived.openRequests, items: derived.requestItems, caughtUp: view.caughtUp };
        entries.set(view, entry);
      }
      threads[id] = entry;
    }
    setGoat2InboxSource({ connected, waiting, unwatched, cards, threads });
  }, [connected, cards, views, waiting, unwatched]);
  useEffect(() => () => setGoat2InboxSource(null), []);
  useEffect(() => installGoat2InboxPort({
    resolve: async (body) => {
      const r = await client.command({ type: "resolve_request", ...body } as Parameters<typeof client.command>[0]);
      return r.ok ? { ok: true } : { ok: false, message: r.error?.message ?? "The host did not take this answer." };
    },
  }), [client]);
  return null;
}

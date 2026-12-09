// Feed the inbox from the host's canonical SubscribeInbox stream (B-F09), which also carries the asks of reachable
// remote machines (host ws/feeds_inbox.rs merge_inbox_with_remote), as Mobile reads it (client-runtime
// goat2/decisionMethod.ts). No thread is watched while the host serves the stream: before its first snapshot every
// waiting thread is a card row, and once it is loaded only remote waiting threads the stream does not list yet (an
// unreachable peer) are. The bounded per-thread watches are the fallback for a host that refuses or loses the stream
// and for demo mode, which has no inbox items.
import { useEffect, useMemo, useRef, useState } from "react";
import { installGoat2InboxPort, setGoat2InboxSource } from "@v1/surfaces";
import type { InboxFeed } from "../host/client.ts";
import { deriveThreadCached, useClient, useHostSelector } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import type { ThreadView } from "../host/store.ts";
import { useWebT } from "../i18n/index.ts";

/** Oldest local and remote waiting threads watched per group, in the fallback only. */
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
 * churn never invalidates InboxBridge. */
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

const oldestFirst = (a: ThreadCard, b: ThreadCard) =>
  (a.needsYouAt ?? a.updatedAt).localeCompare(b.needsYouAt ?? b.updatedAt) ||
  threadKey(a.id, a.machine).localeCompare(threadKey(b.id, b.machine));

function coveredRemoteThreadKeys(inbox: InboxFeed | null): ReadonlySet<string> | null {
  if (!inbox?.loaded) return null;
  const keys = new Set<string>();
  for (const item of inbox.items) {
    if (!item.machine) continue;
    const rawThreadId = item.from.threadId || item.dock?.threadId || item.pending?.threadId;
    if (rawThreadId) keys.add(threadKey(rawThreadId, item.machine));
  }
  return keys;
}

export function InboxBridge(): null {
  const client = useClient();
  const t = useWebT();
  const cards = useHostSelector((s) => selectInboxCards(s.state.cards), shallowRecordEqual);
  const connected = useHostSelector((s) => s.connection === "open", Object.is);
  const demo = useHostSelector((s) => s.demo !== null, Object.is);
  // This machine's node id, so the inbox never names a remote launcher after a same-id local thread (seam inbox/feed.ts).
  const localNodeId = findLocalFleetMachine(useFleetFeed().snapshot)?.status.machine.nodeId ?? null;
  const [inboxFeed, setInboxFeed] = useState<InboxFeed | null>(null);
  const hostInbox = !demo && inboxFeed?.loaded ? inboxFeed : null;
  // The host refused the stream or gave up on it (InboxFeed.unavailable), or there is no host stream (demo).
  const fallback = demo || (inboxFeed !== null && !inboxFeed.loaded);
  const waitingKey = useMemo(
    () => {
      if (!fallback) return "";
      const sorted = Object.values(cards).filter(waitsOnPerson).sort(oldestFirst);
      return [...sorted.filter((c) => !isRemoteCard(c)).slice(0, INBOX_WATCH_LIMIT),
        ...sorted.filter(isRemoteCard).slice(0, INBOX_WATCH_LIMIT)]
        .map((c) => threadKey(c.id, c.machine)).join("\n");
    },
    [cards, fallback],
  );
  const waiting = useMemo(() => (waitingKey ? waitingKey.split("\n") : []), [waitingKey]);
  // Everything else waiting on the person is listed as a card row.
  const unwatchedKey = useMemo(() => {
    const watched = new Set(waiting);
    const coveredRemote = coveredRemoteThreadKeys(hostInbox);
    return Object.values(cards)
      .filter((c) => {
        if (!waitsOnPerson(c)) return false;
        const key = threadKey(c.id, c.machine);
        if (watched.has(key)) return false;
        if (coveredRemote !== null) return isRemoteCard(c) && !coveredRemote.has(key);
        return true;
      })
      .sort(oldestFirst)
      .map((c) => threadKey(c.id, c.machine))
      .join("\n");
  }, [cards, waiting, hostInbox]);
  const unwatched = useMemo(() => (unwatchedKey ? unwatchedKey.split("\n") : []), [unwatchedKey]);
  // Per-thread watches: only threads that start or stop waiting are watched or released.
  const watches = useRef(new Map<string, () => void>());
  useEffect(() => {
    const keep = new Set(waiting);
    for (const [id, stop] of watches.current) if (!keep.has(id)) { stop(); watches.current.delete(id); }
    for (const id of waiting) if (!watches.current.has(id)) watches.current.set(id, client.watchThread(id));
  }, [client, waiting]);
  useEffect(() => {
    if (demo) {
      setInboxFeed(null);
      return () => {
        for (const stop of watches.current.values()) stop();
        watches.current.clear();
      };
    }
    const stopInbox = client.watchInbox(setInboxFeed);
    return () => {
      stopInbox();
      setInboxFeed(null);
      for (const stop of watches.current.values()) stop();
      watches.current.clear();
    };
  }, [client, demo]);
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
    const outdated: string[] = [];
    for (const id of waiting) {
      const view = views[id];
      if (!view) continue;
      if (view.subscriptionErrorCode === "remote_outdated") { outdated.push(id); continue; }
      let entry = entries.get(view);
      if (!entry) {
        const derived = deriveThreadCached(view);
        entry = { open: derived.openRequests, items: derived.requestItems, caughtUp: view.caughtUp };
        entries.set(view, entry);
      }
      threads[id] = entry;
    }
    setGoat2InboxSource({
      connected,
      waiting: waiting.filter((id) => !outdated.includes(id)),
      unwatched: [...unwatched, ...outdated],
      outdated,
      cards,
      threads,
      inbox: hostInbox,
      localNodeId,
    });
  }, [connected, cards, views, waiting, unwatched, hostInbox, localNodeId]);
  useEffect(() => () => setGoat2InboxSource(null), []);
  useEffect(() => installGoat2InboxPort({
    resolve: async (body) => {
      const r = await client.command({ type: "resolve_request", ...body } as Parameters<typeof client.command>[0]);
      if (r.ok) return { ok: true };
      const machine = client.getSnapshot().state.cards[body.threadId]?.machine;
      const message = r.error?.reason === "remote_outdated" && machine
        ? t("inbox.updateRemote", { machine: machine.name || machine.nodeId })
        : r.error?.message ?? "The host did not take this answer.";
      return { ok: false, message };
    },
  }), [client, t]);
  return null;
}

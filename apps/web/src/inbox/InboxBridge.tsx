// Lane F, gap G6 (structure/71): feeds v1's decision inbox (seam v1/seam/goat2/inbox/source.ts) from the host. Every
// thread waiting on the person (a card with open asks or resends, or a needs_you card that is not only a usage limit;
// archived ones too, structure/71 §7) is watched,
// oldest first up to INBOX_WATCH_LIMIT, so its open requests and their items load like an open thread's. Watches change
// one thread at a time (a thread that starts or stops waiting is the only one watched or released). The inbox gets the
// cards, the watched threads and whether the host is connected. Answers are given in the thread (structure/70), so the
// port only exists for v1's lifted answer commands (resolve_request with the dock's bodies).
import { useEffect, useMemo, useRef } from "react";
import { installGoat2InboxPort, setGoat2InboxSource } from "@v1/surfaces";
import { deriveThreadCached, useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { ThreadCard } from "../host/wire.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import type { ThreadView } from "../host/store.ts";

/** Waiting threads watched at once (each keeps its log in memory while waiting); the oldest waits first. */
export const INBOX_WATCH_LIMIT = 200;

export const waitsOnPerson = (card: ThreadCard): boolean => cardNeedsYouCount(card) > 0;

type Derived = ReturnType<typeof deriveThreadCached>;
type InboxThread = { readonly open: Derived["openRequests"]; readonly items: Derived["requestItems"]; readonly caughtUp: boolean };
// One entry per thread view, so an unchanged thread keeps its object (the seam caches v1's request lists by it).
const entries = new WeakMap<ThreadView, InboxThread>();

export function InboxBridge(): null {
  const client = useClient();
  const cards = useHostSelector((s) => s.state.cards, Object.is);
  const connected = useHostSelector((s) => s.connection === "open", Object.is);
  const waitingKey = useMemo(
    () => Object.values(cards).filter(waitsOnPerson).sort((a, b) => a.updatedAt.localeCompare(b.updatedAt) || a.id.localeCompare(b.id)).slice(0, INBOX_WATCH_LIMIT).map((c) => c.id).join("\n"),
    [cards],
  );
  const waiting = useMemo(() => (waitingKey ? waitingKey.split("\n") : []), [waitingKey]);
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
  const views = useHostSelector((s) => Object.fromEntries(waiting.map((id) => [id, s.state.threads[id]])) as Record<string, ThreadView | undefined>);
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
    setGoat2InboxSource({ connected, waiting, cards, threads });
  }, [connected, cards, views, waiting]);
  useEffect(() => () => setGoat2InboxSource(null), []);
  useEffect(() => installGoat2InboxPort({
    resolve: async (body) => {
      const r = await client.command({ type: "resolve_request", ...body } as Parameters<typeof client.command>[0]);
      return r.ok ? { ok: true } : { ok: false, message: r.error?.message ?? "The host did not take this answer." };
    },
  }), [client]);
  return null;
}

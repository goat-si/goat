// Lane F, gap G6 (structure/71): feeds v1's decision inbox (seam v1/seam/goat2/inbox/source.ts) from the host. Every
// thread waiting on the person (a needs_you card, or one with open asks) is watched, so its open requests and their
// items load like an open thread's; the inbox gets the cards, those threads and whether the host is connected. Answers
// go back as resolve_request with the composer dock's bodies (the seam builds them; this only sends).
import { useEffect, useMemo } from "react";
import { installGoat2InboxPort, setGoat2InboxSource } from "@v1/surfaces";
import { deriveThreadCached, useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { ThreadCard } from "../host/wire.ts";
import type { ThreadView } from "../host/store.ts";

/** Waiting threads watched at once (each keeps its log in memory while waiting); the oldest waits first. */
export const INBOX_WATCH_LIMIT = 50;

export const waitsOnPerson = (card: ThreadCard): boolean =>
  !card.archivedAt && (card.status === "needs_you" || (card.openAsks ?? 0) > 0);

type InboxThread = { readonly open: ReturnType<typeof deriveThreadCached>["openRequests"]; readonly items: ReturnType<typeof deriveThreadCached>["requestItems"]; readonly caughtUp: boolean };
// One entry per thread view, so an unchanged thread keeps its object (the seam caches v1's request lists by it).
const entries = new WeakMap<ThreadView, InboxThread>();

export function InboxBridge(): null {
  const client = useClient();
  const cards = useHostSelector((s) => s.state.cards, Object.is);
  const connected = useHostSelector((s) => s.connection === "open", Object.is);
  const waiting = useMemo(
    () => Object.values(cards).filter(waitsOnPerson).sort((a, b) => a.updatedAt.localeCompare(b.updatedAt)).slice(0, INBOX_WATCH_LIMIT).map((c) => c.id),
    [cards],
  );
  const key = waiting.join("\n");
  useEffect(() => {
    const stops = key ? key.split("\n").map((id) => client.watchThread(id)) : [];
    return () => { for (const stop of stops) stop(); };
  }, [client, key]);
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
    setGoat2InboxSource({ connected, cards, threads });
  }, [connected, cards, views, waiting]);
  useEffect(() => installGoat2InboxPort({
    resolve: async (body) => {
      const r = await client.command({ type: "resolve_request", ...body } as Parameters<typeof client.command>[0]);
      return r.ok ? { ok: true } : { ok: false, message: r.error?.message ?? "The host did not take this answer." };
    },
  }), [client]);
  return null;
}

// What a dock that lists its requests remembers between renders: which request is open in it, which ones it has shown, and
// which arrived while another was open and were not opened yet. Pure, so a render can step it and stop when nothing moved.

export interface PendingArrivals {
  /** The thread (and machine) this is about; another one starts over. */
  readonly scope: string | null;
  /** The requests last seen, in list order. Null until the first live list: that one is where the person starts. */
  readonly known: ReadonlyArray<string> | null;
  /** Arrived after the person started here and not opened yet, newest last. */
  readonly fresh: ReadonlyArray<string>;
  /** The arrival to announce: the last one, until it is opened or closed. An older one is never announced again. */
  readonly latest: string | null;
  /** The request open in the dock. An arrival never changes it, so an answer being typed keeps the composer. */
  readonly activeId: string | null;
}

export const NO_ARRIVALS: PendingArrivals = { scope: null, known: null, fresh: [], latest: null, activeId: null };

const same = (a: ReadonlyArray<string> | null, b: ReadonlyArray<string>) => a !== null && a.length === b.length && a.every((id, index) => id === b[index]);

export function nextArrivals(
  before: PendingArrivals,
  now: {
    readonly scope: string | null;
    readonly ids: ReadonlyArray<string>;
    /** The host is not live: an empty list says nothing about the requests. */
    readonly paused: boolean;
    /** The dock is folded: the request behind the fold is not being looked at. */
    readonly deferred: boolean;
  },
): PendingArrivals {
  const { scope, ids } = now;
  const prev = before.scope === scope ? before : { ...NO_ARRIVALS, scope };
  if (now.paused && ids.length === 0) return prev;
  const { known } = prev;
  // With nothing open before, a request opens by itself and is no news; one that took the place of another is dropped
  // below unless the dock is folded over it.
  const arrived = known?.length ? ids.filter((id) => !known.includes(id)) : [];
  // When the open request closes, the one that takes its place in the list is next.
  const place = Math.max(0, known?.indexOf(prev.activeId ?? "") ?? 0);
  const activeId = prev.activeId !== null && ids.includes(prev.activeId) ? prev.activeId : (ids[Math.min(place, ids.length - 1)] ?? null);
  const fresh = [...prev.fresh, ...arrived].filter((id) => ids.includes(id) && (now.deferred || id !== activeId));
  const announced = [prev.latest, ...arrived].filter((id) => id !== null && fresh.includes(id)).at(-1) ?? null;
  if (same(known, ids) && same(prev.fresh, fresh) && prev.latest === announced && prev.activeId === activeId) return prev;
  return { scope, known: ids, fresh, latest: announced, activeId };
}

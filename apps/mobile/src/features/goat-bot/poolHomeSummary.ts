import { RegistryContext, useAtomValue } from "@effect/atom-react";
import type { ConnectionCatalogEntry } from "@goat2/client-runtime/connection";
import type { BotProfile, EnvironmentId } from "@goat2/contracts";
import { Atom, type AtomRegistry } from "effect/reactivity";
import { useContext, useEffect, useSyncExternalStore } from "react";

import { environmentCatalog } from "../../connection/catalog";
import { useDeadlinePassed } from "../../lib/clock";
import { useDisplayGenerations } from "../../persistence/pairedDisplayCache";
import { samePairings } from "./keptAnswerWrites";
import {
  connectionRefusedAtom,
  getKeptSummaryPersistence,
  keptSummaryChangeAtom,
  onKeptSummaryInstall,
  onKeptSummaryPurge,
  staleAtom,
} from "./keptPerComputerStore";
import { KEPT_SUMMARY_TTL, summarize } from "./keptSummaryStore";
import { poolOwnerSnapshot, subscribePoolOwners, type MobilePoolRoute } from "./mobilePoolOwner";

type Registry = AtomRegistry.AtomRegistry;

/** A pooled Home's last verified roster: display rows only, never a destination or a grant. */
export interface PoolHomeRows {
  readonly rows: ReturnType<typeof summarize.bots>;
  readonly readAt: number;
  /** The computer that answered; Home is reachable only while it is too. */
  readonly destination: EnvironmentId;
}
interface Held extends PoolHomeRows {
  readonly clusterId: string;
  readonly account: string | null;
  readonly source: ConnectionCatalogEntry;
  readonly target: ConnectionCatalogEntry | undefined;
  /** The prepared pairing fingerprints the rows were proven with; null when none was prepared. */
  readonly sourceRoute: string | null;
  readonly targetRoute: string | null;
  /** Both computers' purge leases. */
  readonly current: () => boolean;
}

// The rows live for this process only, per registry, so a remount, a tab switch, a dropped or
// waiting route and a resumed session repaint in the same frame. Nothing is written to disk.
const held = new WeakMap<Registry, Map<EnvironmentId, Held>>();
// The Home computer that resolved live last, Pool or standalone. When it drops and nothing connected
// or picked resolves a Home, Bot Home still knows whose rows (if any are held) to show.
const lastHome = new WeakMap<Registry, EnvironmentId>();
// The last answer accepted per Home under one identity, so an older one cannot replace it and the
// same one is not applied twice. Retiring a Home forgets it; the identity gate does the rest.
interface Settlement {
  readonly readAt: number;
  readonly identity: string;
  /** The rows the answer showed, so an answer at the same instant with other rows still counts. */
  readonly bots: string;
}
const accepted = new WeakMap<Registry, Map<EnvironmentId, Settlement>>();
// Each computer's identity generation moves on a purge (null: every computer, as on sign-out or an
// account switch) or when a prepared pairing is replaced by another. A cache admits an answer only
// when a mounted reader saw its request start under the current generations of both computers,
// so a reply requested for an earlier identity never becomes kept rows, mounted or idle.
const generations = new WeakMap<Registry, { all: number; ids: Map<EnvironmentId, number> }>();
const identityOf = (registry: Registry, ids: readonly EnvironmentId[]) => {
  const marks = generations.get(registry);
  return JSON.stringify([marks?.all ?? 0, ...ids.map((id) => marks?.ids.get(id) ?? 0)]);
};
// Mounted owner-qualified roster reads, counted per reader, with the computers each one answers for.
const ownerReads = new WeakMap<Registry, Map<Atom.Atom<unknown>, { count: number; ids: readonly EnvironmentId[] }>>();
// The identity each read was last seen starting under; kept while the read idles without readers.
const started = new WeakMap<Registry, WeakMap<Atom.Atom<unknown>, string>>();
function identityChanged(registry: Registry, id: EnvironmentId | null) {
  let marks = generations.get(registry);
  if (!marks) generations.set(registry, (marks = { all: 0, ids: new Map() }));
  if (id === null) marks.all += 1;
  else marks.ids.set(id, (marks.ids.get(id) ?? 0) + 1);
  // Restart the affected mounted reads so a reply still in flight is cancelled; a settled refusal
  // keeps its failure. Either way their next request runs under the new identity. A read with no
  // reader keeps its earlier identity and is restarted when a reader returns.
  for (const [read, { ids }] of ownerReads.get(registry) ?? []) {
    if (id !== null && !ids.includes(id)) continue;
    const value = registry.get(read) as { readonly _tag: string; readonly waiting: boolean };
    if (value._tag !== "Failure" || value.waiting) registry.refresh(read);
    noteStart(registry, read, identityOf(registry, ids));
  }
  notify();
}
function noteStart(registry: Registry, read: Atom.Atom<unknown>, identity: string) {
  let map = started.get(registry);
  if (!map) started.set(registry, (map = new WeakMap()));
  map.set(read, identity);
}
/**
 * Whether this read's answer belongs to the current identity: a mounted reader saw its request start
 * under it, or no request was seen and neither computer's identity has changed in this registry.
 */
export function requestedUnderCurrentIdentity(registry: Registry, read: Atom.Atom<unknown>, ids: readonly EnvironmentId[]) {
  const noted = started.get(registry)?.get(read);
  const identity = identityOf(registry, ids);
  return noted === undefined ? identity === JSON.stringify([0, ...ids.map(() => 0)]) : noted === identity;
}
/** Register a mounted owner-qualified roster read and note the identity its requests start under. */
export function useOwnerQualifiedRead(read: Atom.Atom<unknown> | null, ids: readonly EnvironmentId[], pending: boolean) {
  const registry = useContext(RegistryContext);
  const key = JSON.stringify(ids);
  const identity = useSyncExternalStore(subscribe, () => (read ? identityOf(registry, ids) : ""));
  // oxlint-disable-next-line goat/react-effect-budget -- Count this reader of the owner-qualified read; the last reader to unmount removes it.
  useEffect(() => {
    if (!read) return;
    let reads = ownerReads.get(registry);
    if (!reads) ownerReads.set(registry, (reads = new Map()));
    const entry = reads.get(read) ?? { count: 0, ids: JSON.parse(key) as EnvironmentId[] };
    reads.set(read, { ...entry, count: entry.count + 1 });
    return () => {
      const current = reads.get(read);
      if (!current) return;
      if (current.count <= 1) reads.delete(read);
      else reads.set(read, { ...current, count: current.count - 1 });
    };
  }, [registry, read, key]);
  // A pending request not proven to belong to the current identity is an earlier one: noted under an
  // earlier identity (a reader returned before it answered), or started before any reader noted it
  // while an identity changed. Restart it, so only a request under the current identity can answer.
  // oxlint-disable-next-line goat/react-effect-budget -- Note the identity a new pending request runs under; restart one from an earlier identity.
  useEffect(() => {
    if (!read || !pending || started.get(registry)?.get(read) === identity) return;
    if (!requestedUnderCurrentIdentity(registry, read, JSON.parse(key) as EnvironmentId[])) registry.refresh(read);
    noteStart(registry, read, identity);
  }, [registry, read, pending, identity, key]);
}

const listeners = new Set<() => void>();
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
const notify = () => {
  for (const listener of listeners) listener();
};

/** Drop the rows held for these Homes and forget their settlements. */
function retireHeld(registry: Registry, homes: Iterable<EnvironmentId>) {
  const map = held.get(registry);
  let changed = false;
  for (const home of homes) {
    changed = (map?.delete(home) ?? false) || changed;
    accepted.get(registry)?.delete(home);
    if (lastHome.get(registry) === home) lastHome.delete(registry);
  }
  if (changed) notify();
}

// The last fleet each computer confirmed in this process (null: an applied standalone status).
// A waiting or closed reading confirms nothing, so a drop cannot bring an earlier fleet back.
type Fleets = ReadonlyMap<string, string | null>;
let confirmed: Fleets = new Map();
subscribePoolOwners(() => {
  let next: Map<string, string | null> | undefined;
  for (const [id, reading] of poolOwnerSnapshot()) {
    if (reading.value === null) continue;
    const fleet = reading.value === undefined ? null : reading.value.owner.clusterId;
    if (!confirmed.has(id) || confirmed.get(id) !== fleet) (next ??= new Map(confirmed)).set(id, fleet);
  }
  if (!next) return;
  confirmed = next;
  notify();
});
function incompatible(fleets: Fleets, id: EnvironmentId, entry: Pick<Held, "destination" | "clusterId">) {
  return [id, entry.destination].some((endpoint) =>
    fleets.has(endpoint) && fleets.get(endpoint) !== entry.clusterId);
}

const mismatched = (expected: string | null, prepared: string | null) =>
  expected !== null && prepared !== null && expected !== prepared;

// While persistence is installed, this follower drops held rows for good, mounted Bot Home or not,
// when a paired computer confirms another fleet or a standalone status, or a prepared pairing is
// replaced by another. It checks the current state at once, so a late install catches up.
onKeptSummaryInstall((registry, persistence) => {
  const retireIf = (rule: (home: EnvironmentId, entry: Held) => boolean) =>
    retireHeld(registry, [...(held.get(registry) ?? [])].filter(([home, entry]) => rule(home, entry)).map(([home]) => home));
  const lastPrepared = new Map<EnvironmentId, string>();
  const replaced = (id: EnvironmentId, prepared: string | null) => {
    if (prepared === null) return;
    const last = lastPrepared.get(id);
    lastPrepared.set(id, prepared);
    if (last !== undefined && last !== prepared) identityChanged(registry, id);
    retireIf((home, entry) => (home === id && mismatched(entry.sourceRoute, prepared)) ||
      (entry.destination === id && entry.destination !== home && mismatched(entry.targetRoute, prepared)));
  };
  const stopReadings = subscribePoolOwners(() => retireIf((home, entry) => incompatible(confirmed, home, entry)));
  let stopPairings: Array<() => void> = [];
  const stopCatalog = registry.subscribe(
    environmentCatalog.catalogValueAtom,
    (catalog) => {
      for (const stop of stopPairings) stop();
      stopPairings = [];
      for (const id of catalog.entries.keys()) {
        const atom = persistence.pairingAtom?.(id);
        if (atom) stopPairings.push(registry.subscribe(atom, (prepared) => replaced(id, prepared), { immediate: true }));
      }
      retireIf((home, entry) => incompatible(confirmed, home, entry));
    },
    { immediate: true },
  );
  return () => {
    stopReadings();
    stopCatalog();
    for (const stop of stopPairings) stop();
  };
});

// A purge of either computer drops every Home naming it and ends its settlement.
onKeptSummaryPurge((registry, purged) => {
  identityChanged(registry, purged);
  retireHeld(registry, [...(held.get(registry) ?? [])]
    .filter(([id, entry]) => purged === null || id === purged || entry.destination === purged)
    .map(([id]) => id));
});

interface Fence {
  readonly entries: ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>;
  readonly fleets: Fleets;
  readonly account: string | null;
  readonly sourcePairing: string | null;
  readonly targetPairing: string | null;
  /** Purge revision and display generations: when a lease can stop being current. */
  readonly revision: string;
}

// Account, both pairings, refusals, read restarts and purge leases fence the rows. Owner elections
// and roster revisions do not: only the next verified answer replaces or removes a bot.
function usable(registry: Registry, id: EnvironmentId, entry: Held, fence: Fence) {
  const { entries, account } = fence;
  const target = entry.destination;
  if (entry.account !== account || !entry.current()) return false;
  if (mismatched(entry.sourceRoute, fence.sourcePairing) ||
    (target !== id && mismatched(entry.targetRoute, fence.targetPairing))) return false;
  if (!samePairings(entry.source, entries.get(id))) return false;
  if (target !== id && !samePairings(entry.target, entries.get(target))) return false;
  for (const endpoint of target === id ? [id] : [id, target]) {
    if (registry.get(connectionRefusedAtom(endpoint)) || registry.get(staleAtom("bots", endpoint)) !== null) return false;
  }
  return !incompatible(fence.fleets, id, entry);
}

/** Hold a complete, settled Pool roster as the Home's display rows for the rest of this process. */
export function rememberPoolHome(
  registry: Registry,
  route: MobilePoolRoute,
  profiles: ReadonlyArray<BotProfile>,
  readAt: number,
  read: Atom.Atom<unknown>,
): void {
  const persistence = getKeptSummaryPersistence(registry);
  if (!persistence) return;
  const { sourceId, environmentId: destination } = route;
  const direct = destination === sourceId;
  const entries = registry.get(environmentCatalog.catalogValueAtom).entries;
  const source = entries.get(sourceId);
  const target = direct ? undefined : entries.get(destination);
  if (!source?.enabled || (!direct && !target?.enabled)) return;
  const sourcePairing = persistence.pairingAtom?.(sourceId);
  const targetPairing = direct ? undefined : persistence.pairingAtom?.(destination);
  const sourceRoute = sourcePairing ? registry.get(sourcePairing) : null;
  const targetRoute = targetPairing ? registry.get(targetPairing) : sourceRoute;
  if ((sourcePairing && !sourceRoute) || (targetPairing && !targetRoute)) return;
  const ids = [destination, sourceId];
  const clusterId = route.owner.clusterId;
  if (!requestedUnderCurrentIdentity(registry, read, ids) || incompatible(confirmed, sourceId, { destination, clusterId })) return;
  let settlements = accepted.get(registry);
  if (!settlements) accepted.set(registry, (settlements = new Map()));
  const identity = identityOf(registry, ids) + JSON.stringify([sourceRoute, targetRoute]);
  const rows = summarize.bots({ bots: profiles });
  const bots = JSON.stringify(rows);
  const first = settlements.get(sourceId);
  if (first?.identity === identity && (first.readAt > readAt ||
    (first.readAt === readAt && first.bots === bots && held.get(registry)?.has(sourceId)))) return;
  settlements.set(sourceId, { readAt, identity, bots });
  const sourceLease = persistence.store.lease(sourceId);
  const targetLease = direct ? sourceLease : persistence.store.lease(destination);
  let map = held.get(registry);
  if (!map) held.set(registry, (map = new Map()));
  map.set(sourceId, {
    rows, readAt, destination, clusterId,
    account: registry.get(persistence.accountAtom), source, target, sourceRoute, targetRoute,
    current: () => persistence.store.isCurrent(sourceLease) && persistence.store.isCurrent(targetLease),
  });
  notify();
}

/**
 * Note the Home that resolves live now, and return the one that resolved live last, for when no Home
 * resolves (its computer dropped and none is picked). Only its held Pool rows, if any, are shown.
 */
export function useLastLiveHome(live: EnvironmentId | null): EnvironmentId | null {
  const registry = useContext(RegistryContext);
  // oxlint-disable-next-line goat/react-effect-budget -- Remember the Home that resolved live last; a drop keeps it.
  useEffect(() => {
    if (live === null || lastHome.get(registry) === live) return;
    lastHome.set(registry, live);
    notify();
  }, [registry, live]);
  return useSyncExternalStore(subscribe, () => lastHome.get(registry) ?? null);
}

const NO_ACCOUNT = Atom.make<string | null>(null);
const NO_PAIRING = Atom.make<string | null>(null);
const NOT_REFUSED = Atom.make(false);
const NO_RESTART = Atom.make<{ readonly route: string | null } | null>(null);
const NO_REVISION = Atom.make(0);
const NO_CATALOG = Atom.make({ isReady: false, entries: new Map<EnvironmentId, ConnectionCatalogEntry>() });
const NO_IDS: readonly string[] = [];

/** The Home computer's last verified Pool roster from this process, while every fence still holds. */
export function usePoolHomeRows(sourceId: EnvironmentId | null): PoolHomeRows | null {
  const registry = useContext(RegistryContext);
  const persistence = sourceId === null ? undefined : getKeptSummaryPersistence(registry);
  const id = persistence === undefined ? null : sourceId;
  const entry = useSyncExternalStore(subscribe, () => (id === null ? undefined : held.get(registry)?.get(id)));
  const target = entry?.destination ?? null;
  const account = useAtomValue(persistence?.accountAtom ?? NO_ACCOUNT);
  const catalog = useAtomValue(id === null ? NO_CATALOG : environmentCatalog.catalogValueAtom);
  const revision = useAtomValue(id === null ? NO_REVISION : keptSummaryChangeAtom);
  const generations = useDisplayGenerations(id === null ? NO_IDS : target === null ? [id] : [id, target]);
  const fleets = useSyncExternalStore(subscribe, () => confirmed);
  const sourcePairing = useAtomValue((id !== null && persistence?.pairingAtom?.(id)) || NO_PAIRING);
  const targetPairing = useAtomValue((target !== null && persistence?.pairingAtom?.(target)) || NO_PAIRING);
  const sourceRefused = useAtomValue(id === null ? NOT_REFUSED : connectionRefusedAtom(id));
  const targetRefused = useAtomValue(target === null ? NOT_REFUSED : connectionRefusedAtom(target));
  const sourceRestart = useAtomValue(id === null ? NO_RESTART : staleAtom("bots", id));
  const targetRestart = useAtomValue(target === null ? NO_RESTART : staleAtom("bots", target));
  const valid = id !== null && entry !== undefined && !sourceRefused && !targetRefused &&
    sourceRestart === null && targetRestart === null &&
    usable(registry, id, entry, {
      entries: catalog.entries, fleets, account, sourcePairing, targetPairing,
      revision: revision + generations,
    });
  const expired = useDeadlinePassed(valid ? entry.readAt + KEPT_SUMMARY_TTL : null);
  return valid && !expired ? entry : null;
}

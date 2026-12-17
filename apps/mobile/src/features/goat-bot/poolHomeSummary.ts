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
// Each settled answer stays bound to the pairings that first accepted it. A purge or a replaced
// pairing ends it: only a newer answer is accepted after that.
interface Settlement {
  readonly readAt: number;
  readonly routes: string;
  /** The rows the answer showed, so an answer at the same instant with other rows still counts. */
  readonly bots: string;
  readonly ended: boolean;
}
const accepted = new WeakMap<Registry, Map<EnvironmentId, Settlement>>();
// When each computer's identity last changed: a purge (null: every computer, as on sign-out or an
// account switch) or a prepared pairing replaced by another. An answer settled at or before that
// moment proves nothing for the new identity, in either in-memory cache.
const changed = new WeakMap<Registry, { all: number; ids: Map<EnvironmentId, number> }>();
function identityChanged(registry: Registry, id: EnvironmentId | null) {
  let marks = changed.get(registry);
  if (!marks) changed.set(registry, (marks = { all: -1, ids: new Map() }));
  if (id === null) marks.all = Date.now();
  else marks.ids.set(id, Date.now());
}
/** Whether an answer settled at `readAt` predates the current identity of any of these computers. */
export function settledBeforeIdentity(registry: Registry, ids: readonly EnvironmentId[], readAt: number) {
  const marks = changed.get(registry);
  return readAt <= Math.max(marks?.all ?? -1, ...ids.map((id) => marks?.ids.get(id) ?? -1));
}
// Mounted owner-qualified roster reads. An identity change refreshes them, so a reply still in
// flight for the earlier identity never lands and only a fresh read can answer.
const ownerReads = new WeakMap<Registry, Set<Atom.Atom<unknown>>>();
function refreshOwnerReads(registry: Registry) {
  for (const read of ownerReads.get(registry) ?? []) registry.refresh(read);
}
/** Register the mounted owner-qualified roster read so an identity change can restart it. */
export function useOwnerQualifiedRead(read: Atom.Atom<unknown> | null) {
  const registry = useContext(RegistryContext);
  // oxlint-disable-next-line goat/react-effect-budget -- Track the mounted owner-qualified read for identity changes; removed on unmount.
  useEffect(() => {
    if (!read) return;
    let reads = ownerReads.get(registry);
    if (!reads) ownerReads.set(registry, (reads = new Set()));
    reads.add(read);
    return () => {
      reads.delete(read);
    };
  }, [registry, read]);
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

/** Drop the rows held for these Homes and end their settlements. */
function retireHeld(registry: Registry, homes: Iterable<EnvironmentId>) {
  const map = held.get(registry);
  const settlements = accepted.get(registry);
  let changed = false;
  for (const home of homes) {
    changed = (map?.delete(home) ?? false) || changed;
    const settlement = settlements?.get(home);
    if (settlement) settlements!.set(home, { ...settlement, ended: true });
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
    if (last !== undefined && last !== prepared) {
      identityChanged(registry, id);
      refreshOwnerReads(registry);
    }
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
  refreshOwnerReads(registry);
  retireHeld(registry, [...(held.get(registry) ?? [])]
    .filter(([id, entry]) => purged === null || id === purged || entry.destination === purged)
    .map(([id]) => id));
  const settlements = accepted.get(registry);
  for (const [id, settlement] of settlements ?? []) {
    if (purged === null || id === purged) settlements!.set(id, { ...settlement, ended: true });
  }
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
  if (settledBeforeIdentity(registry, direct ? [sourceId] : [sourceId, destination], readAt)) return;
  let settlements = accepted.get(registry);
  if (!settlements) accepted.set(registry, (settlements = new Map()));
  const routes = JSON.stringify([sourceRoute, targetRoute, destination]);
  const rows = summarize.bots({ bots: profiles });
  const bots = JSON.stringify(rows);
  const first = settlements.get(sourceId);
  if (first && (first.readAt > readAt || (first.readAt === readAt && (first.ended || first.routes !== routes)))) return;
  if (first && first.readAt === readAt && first.bots === bots && held.get(registry)?.has(sourceId)) return;
  settlements.set(sourceId, { readAt, routes, bots, ended: false });
  const sourceLease = persistence.store.lease(sourceId);
  const targetLease = direct ? sourceLease : persistence.store.lease(destination);
  let map = held.get(registry);
  if (!map) held.set(registry, (map = new Map()));
  map.set(sourceId, {
    rows, readAt, destination, clusterId: route.owner.clusterId,
    account: registry.get(persistence.accountAtom), source, target, sourceRoute, targetRoute,
    current: () => persistence.store.isCurrent(sourceLease) && persistence.store.isCurrent(targetLease),
  });
  notify();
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

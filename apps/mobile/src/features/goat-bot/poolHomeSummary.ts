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
  onKeptSummaryPurge,
  staleAtom,
} from "./keptPerComputerStore";
import { KEPT_SUMMARY_TTL, summarize, type KeptSummary } from "./keptSummaryStore";
import { poolOwnerSnapshot, subscribePoolOwners, type MobilePoolRoute } from "./mobilePoolOwner";

type Persistence = NonNullable<ReturnType<typeof getKeptSummaryPersistence>>;
type Registry = AtomRegistry.AtomRegistry;

/** A pooled Home's last verified roster: display rows only, never a destination or a grant. */
export interface PoolHomeRows {
  readonly rows: KeptSummary<"home">["data"]["bots"];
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

// Held per registry so a remount, a tab switch or a dropped route repaints in the same frame.
const held = new WeakMap<Registry, Map<EnvironmentId, Held>>();
const restoring = new WeakMap<Registry, Map<EnvironmentId, string>>();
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

function heldMap(registry: Registry) {
  let map = held.get(registry);
  if (!map) held.set(registry, (map = new Map()));
  return map;
}

const warn = (action: string) => () => console.warn("Could not " + action + " the Bot Home summary.");

/** Remove a Home's kept projection from disk, optionally only the one naming a given computer. */
async function forgetHome(
  registry: Registry,
  persistence: Persistence,
  id: EnvironmentId,
  matches: (destination: EnvironmentId) => boolean = () => true,
) {
  const lease = persistence.store.lease(id);
  for (const scope of await persistence.scopes(registry, id, false)) {
    const kept = await persistence.store.restore<"home">(lease, "home", [scope], Date.now());
    if (kept && matches(kept.data.destination)) await persistence.store.forget(id, "home", scope);
  }
}

function retire(registry: Registry, id: EnvironmentId) {
  if (!held.get(registry)?.delete(id)) return;
  notify();
  const persistence = getKeptSummaryPersistence(registry);
  if (persistence) void forgetHome(registry, persistence, id).catch(warn("update"));
}

// A purge of either computer retires every Home that names it, in memory and on disk. A purge of
// the Home itself already deletes its record with the rest of its summaries.
onKeptSummaryPurge((registry, purged) => {
  const map = held.get(registry);
  if (purged === null) {
    if (map?.size) {
      map.clear();
      notify();
    }
    return;
  }
  let changed = false;
  for (const [id, entry] of map ?? []) {
    if (id === purged || entry.destination === purged) changed = map!.delete(id) || changed;
  }
  if (changed) notify();
  const persistence = getKeptSummaryPersistence(registry);
  if (!persistence) return;
  for (const id of registry.get(environmentCatalog.catalogValueAtom).entries.keys()) {
    if (id !== purged) void forgetHome(registry, persistence, id, (destination) => destination === purged).catch(warn("update"));
  }
});

// The last fleet each computer confirmed in this process (null: an applied standalone status).
// A waiting or closed reading confirms nothing, so a drop cannot bring an earlier fleet back.
type Fleets = ReadonlyMap<string, string | null>;
let confirmed: Fleets = new Map();
subscribePoolOwners(() => {
  let next: Map<string, string | null> | undefined;
  for (const [id, reading] of poolOwnerSnapshot()) {
    if (reading.value === null) continue;
    const fleet = reading.value === undefined ? null : reading.value.owner.clusterId;
    if (confirmed.get(id) !== fleet || !confirmed.has(id)) (next ??= new Map(confirmed)).set(id, fleet);
  }
  if (!next) return;
  confirmed = next;
  notify();
});
function incompatible(fleets: Fleets, id: EnvironmentId, entry: Held) {
  return [id, entry.destination].some((endpoint) =>
    fleets.has(endpoint) && fleets.get(endpoint) !== entry.clusterId);
}

interface Fence {
  readonly entries: ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>;
  readonly fleets: Fleets;
  readonly account: string | null;
  readonly sourcePairing: string | null;
  readonly targetPairing: string | null;
  /** Purge revision and display generations: when a lease can stop being current. */
  readonly revision: string;
}
const pairingOf = (registry: Registry, persistence: Persistence, id: EnvironmentId) => {
  const atom = persistence.pairingAtom?.(id);
  return atom ? registry.get(atom) : null;
};
const fenceOf = (registry: Registry, persistence: Persistence, id: EnvironmentId, entry: Held): Fence => ({
  entries: registry.get(environmentCatalog.catalogValueAtom).entries,
  fleets: confirmed,
  account: registry.get(persistence.accountAtom),
  sourcePairing: pairingOf(registry, persistence, id),
  targetPairing: pairingOf(registry, persistence, entry.destination),
  revision: "",
});
// A prepared route that is not the one the rows were proven with replaces them. No preparation
// (a drop or cold start) keeps them.
const sameRoute = (expected: string | null, prepared: string | null) =>
  expected === null || prepared === null || expected === prepared;

// Account, both pairings, refusals, read restarts and purge leases fence the rows. Owner elections
// and roster revisions do not: only the next verified answer replaces or removes a bot.
function usable(registry: Registry, id: EnvironmentId, entry: Held, fence: Fence) {
  const { entries, account } = fence;
  const target = entry.destination;
  if (entry.account !== account || !entry.current()) return false;
  if (!samePairings(entry.source, entries.get(id))) return false;
  if (target !== id && !samePairings(entry.target, entries.get(target))) return false;
  if (!sameRoute(entry.sourceRoute, fence.sourcePairing) ||
    (target !== id && !sameRoute(entry.targetRoute, fence.targetPairing))) return false;
  for (const endpoint of target === id ? [id] : [id, target]) {
    if (registry.get(connectionRefusedAtom(endpoint)) || registry.get(staleAtom("bots", endpoint)) !== null) return false;
  }
  return !incompatible(fence.fleets, id, entry);
}

/** Keep a complete, settled Pool roster as the Home's display rows, in memory now and on disk next. */
export function rememberPoolHome(
  registry: Registry,
  route: MobilePoolRoute,
  profiles: ReadonlyArray<BotProfile>,
  readAt: number,
): void {
  const persistence = getKeptSummaryPersistence(registry);
  if (!persistence) return;
  const { sourceId, environmentId: destination } = route;
  const entries = registry.get(environmentCatalog.catalogValueAtom).entries;
  const source = entries.get(sourceId);
  const target = destination === sourceId ? undefined : entries.get(destination);
  if (!source?.enabled || (destination !== sourceId && !target?.enabled)) return;
  // Capture both proven identities before any wait, as the per-computer summary does.
  const sourcePairing = persistence.pairingAtom?.(sourceId);
  const targetPairing = destination === sourceId ? undefined : persistence.pairingAtom?.(destination);
  const sourceRoute = sourcePairing ? registry.get(sourcePairing) : null;
  const targetRoute = targetPairing ? registry.get(targetPairing) : sourceRoute;
  if ((sourcePairing && !sourceRoute) || (targetPairing && !targetRoute)) return;
  const map = heldMap(registry);
  const prior = map.get(sourceId);
  if (prior && prior.readAt > readAt && usable(registry, sourceId, prior, fenceOf(registry, persistence, sourceId, prior))) return;
  const account = registry.get(persistence.accountAtom);
  const sourceLease = persistence.store.lease(sourceId);
  const targetLease = destination === sourceId ? sourceLease : persistence.store.lease(destination);
  const current = () => persistence.store.isCurrent(sourceLease) && persistence.store.isCurrent(targetLease);
  const clusterId = route.owner.clusterId;
  const rows = summarize.home({ destination, destinationScope: "", clusterId, bots: profiles }).bots;
  map.set(sourceId, { rows, readAt, destination, clusterId, account, source, target, sourceRoute, targetRoute, current });
  notify();
  const unchanged = () => {
    const now = registry.get(environmentCatalog.catalogValueAtom).entries;
    return current() && registry.get(persistence.accountAtom) === account &&
      samePairings(source, now.get(sourceId)) && (target === undefined || samePairings(target, now.get(destination))) &&
      (!sourcePairing || registry.get(sourcePairing) === sourceRoute) &&
      (!targetPairing || registry.get(targetPairing) === targetRoute) &&
      !registry.get(connectionRefusedAtom(sourceId)) && !registry.get(connectionRefusedAtom(destination));
  };
  const proof = async (id: EnvironmentId, route: string | null) => {
    const [scope] = await persistence.scopes(registry, id, true);
    return scope !== undefined && (route === null || scope.split(".", 1)[0] === route) ? scope : undefined;
  };
  void (async () => {
    const [sourceScope, destinationScope] = await Promise.all([
      proof(sourceId, sourceRoute),
      destination === sourceId ? undefined : proof(destination, targetRoute),
    ]);
    const boundScope = destination === sourceId ? sourceScope : destinationScope;
    if (sourceScope === undefined || boundScope === undefined || !unchanged()) return;
    try {
      await persistence.store.keep(sourceLease, "home", sourceScope, readAt, {
        destination, destinationScope: boundScope, clusterId, bots: profiles,
      });
    } catch (error) {
      // A failed replacement must not leave an older roster to restore a removed bot next launch.
      await persistence.store.forget(sourceId, "home", sourceScope);
      throw error;
    }
  })().catch(warn("update"));
}

async function restorePoolHome(registry: Registry, persistence: Persistence, id: EnvironmentId) {
  const catalog = () => registry.get(environmentCatalog.catalogValueAtom).entries;
  const source = catalog().get(id);
  const account = registry.get(persistence.accountAtom);
  if (!source?.enabled || registry.get(connectionRefusedAtom(id))) return;
  const sourcePairing = persistence.pairingAtom?.(id);
  const prepared = sourcePairing ? registry.get(sourcePairing) : null;
  const lease = persistence.store.lease(id);
  const verified = await persistence.scopes(registry, id, false);
  // Another prepared route rules out the scopes of every other pairing.
  const scopes = prepared === null ? verified : verified.filter((scope) => scope.split(".", 1)[0] === prepared);
  const kept = await persistence.store.restore<"home">(lease, "home", scopes, Date.now());
  if (!kept) return;
  const { destination, destinationScope, clusterId, bots } = kept.data;
  const sourceRoute = kept.scope.split(".", 1)[0] ?? null;
  const targetRoute = destinationScope.split(".", 1)[0] ?? null;
  let target: ConnectionCatalogEntry | undefined;
  let targetLease = lease;
  if (destination !== id) {
    target = catalog().get(destination);
    // A Hub reached through its own pairing must still be paired the same way.
    if (!target?.enabled || registry.get(connectionRefusedAtom(destination))) return;
    targetLease = persistence.store.lease(destination);
    const preparedTarget = pairingOf(registry, persistence, destination);
    if (!sameRoute(targetRoute, preparedTarget) ||
      !(await persistence.scopes(registry, destination, false)).includes(destinationScope)) return;
  }
  const current = () => persistence.store.isCurrent(lease) && persistence.store.isCurrent(targetLease);
  if (registry.get(persistence.accountAtom) !== account || catalog().get(id) !== source ||
    (target !== undefined && catalog().get(destination) !== target) || !current() ||
    (sourcePairing && registry.get(sourcePairing) !== prepared)) return;
  const entry: Held = { rows: bots, readAt: kept.readAt, destination, clusterId, account, source, target, sourceRoute, targetRoute, current };
  const map = heldMap(registry);
  const prior = map.get(id);
  if (prior && prior.readAt >= kept.readAt && usable(registry, id, prior, fenceOf(registry, persistence, id, prior))) return;
  if (incompatible(confirmed, id, entry)) return void forgetHome(registry, persistence, id).catch(warn("update"));
  map.set(id, entry);
  notify();
}

const NO_ACCOUNT = Atom.make<string | null>(null);
const NO_PAIRING = Atom.make<string | null>(null);
const NOT_REFUSED = Atom.make(false);
const NO_RESTART = Atom.make<{ readonly route: string | null } | null>(null);
const NO_REVISION = Atom.make(0);
const NO_CATALOG = Atom.make({ isReady: false, entries: new Map<EnvironmentId, ConnectionCatalogEntry>() });
const NO_IDS: readonly string[] = [];

/** The Home computer's last verified Pool roster, restored from the phone before any socket connects. */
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
  const retired = id !== null && entry !== undefined && incompatible(fleets, id, entry);
  // oxlint-disable-next-line goat/react-effect-budget -- Retire another fleet's roster, else restore the kept one once per account, pairing, purge revision and display generation.
  useEffect(() => {
    if (id === null || persistence === undefined) return;
    if (retired) return retire(registry, id);
    if (!catalog.isReady || valid) return;
    const key = JSON.stringify([account, revision, generations, sourcePairing]);
    let map = restoring.get(registry);
    if (!map) restoring.set(registry, (map = new Map()));
    if (map.get(id) === key) return;
    map.set(id, key);
    const flights = map;
    void restorePoolHome(registry, persistence, id)
      .catch(warn("read"))
      .finally(() => {
        if (flights.get(id) === key) flights.delete(id);
      });
  }, [registry, persistence, id, catalog, account, revision, generations, sourcePairing, valid, retired]);
  return valid && !expired ? entry : null;
}

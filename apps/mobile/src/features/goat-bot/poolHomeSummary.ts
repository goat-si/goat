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
import { isPoolHomeRecord, KEPT_SUMMARY_TTL, rosterRows, type PoolHomeState } from "./keptSummaryStore";
import { poolOwnerSnapshot, subscribePoolOwners, type MobilePoolRoute } from "./mobilePoolOwner";

type Persistence = NonNullable<ReturnType<typeof getKeptSummaryPersistence>>;
type Registry = AtomRegistry.AtomRegistry;

/** A pooled Home's last verified roster: display rows only, never a destination or a grant. */
export interface PoolHomeRows {
  readonly rows: ReturnType<typeof rosterRows>;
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

// Held per registry so a remount, a tab switch or a dropped route repaints in the same frame. On
// disk each computer has one Pool Home state (keptSummaryStore): a roster only when its Pool answers
// through that computer itself, and a timestamped tombstone for every retirement. A Home on a
// secondary with a directly paired Hub lives for the process.
const held = new WeakMap<Registry, Map<EnvironmentId, Held>>();
const restoring = new WeakMap<Registry, Map<EnvironmentId, string>>();
// Each settled answer stays bound to the pairings that first accepted it. A purge or a replaced
// pairing ends it: only a newer answer is accepted after that.
interface Settlement {
  readonly readAt: number;
  readonly routes: string;
  readonly bots: string;
  readonly ended: boolean;
}
const accepted = new WeakMap<Registry, Map<EnvironmentId, Settlement>>();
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
const warn = (action: string) => () => console.warn("Could not " + action + " the Bot Home summary.");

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

/** Retire the computer's kept roster on disk now; only an answer newer than this replaces it. */
function tombstone(registry: Registry, id: EnvironmentId, replaces?: (stored: PoolHomeState | null) => boolean) {
  const persistence = getKeptSummaryPersistence(registry);
  if (!persistence) return;
  void persistence.store
    .writePoolHome(persistence.store.lease(id), { retiredAt: Date.now() }, replaces)
    .catch(warn("update"));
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
const routeOf = (scope: string) => scope.split(".", 1)[0] ?? scope;

// While persistence is installed, this follower keeps every Pool Home state in step with what each
// paired computer confirms, mounted Bot Home or not, and reconciles at once so a late install
// catches up. Another fleet or a standalone status, or a pairing replaced by another prepared one,
// retires the rows in memory and tombstones a roster on disk that it rules out.
onKeptSummaryInstall((registry, persistence) => {
  const reconciled = new Map<string, string | null>();
  const reconcile = () => {
    const paired = registry.get(environmentCatalog.catalogValueAtom).entries;
    for (const [key, fleet] of confirmed) {
      const id = key as EnvironmentId;
      if (!paired.has(id) || (reconciled.has(key) && reconciled.get(key) === fleet)) continue;
      reconciled.set(key, fleet);
      const homes = [...(held.get(registry) ?? [])].filter(([home, entry]) => incompatible(confirmed, home, entry));
      retireHeld(registry, homes.map(([home]) => home));
      tombstone(registry, id, (stored) => isPoolHomeRecord(stored) && stored.data.clusterId !== fleet);
    }
  };
  const replaced = (id: EnvironmentId, prepared: string | null) => {
    if (prepared === null) return;
    const homes = [...(held.get(registry) ?? [])].filter(([home, entry]) =>
      (home === id && mismatched(entry.sourceRoute, prepared)) ||
      (entry.destination === id && entry.destination !== home && mismatched(entry.targetRoute, prepared)));
    retireHeld(registry, homes.map(([home]) => home));
    tombstone(registry, id, (stored) => isPoolHomeRecord(stored) && routeOf(stored.scope) !== prepared);
  };
  const stopReadings = subscribePoolOwners(reconcile);
  let stopPairings: Array<() => void> = [];
  const stopCatalog = registry.subscribe(
    environmentCatalog.catalogValueAtom,
    (catalog) => {
      for (const stop of stopPairings) stop();
      stopPairings = [];
      for (const id of catalog.entries.keys()) {
        const atom = persistence.pairingAtom?.(id);
        if (atom) stopPairings.push(registry.subscribe(atom, (prepared) => replaced(id, prepared)));
      }
      reconcile();
    },
    { immediate: true },
  );
  return () => {
    stopReadings();
    stopCatalog();
    for (const stop of stopPairings) stop();
  };
});

// A purge of either computer drops every Home naming it and ends its settlement. The purge itself
// deletes the purged computer's state from disk, the only state that can name it.
onKeptSummaryPurge((registry, purged) => {
  retireHeld(registry, [...(held.get(registry) ?? [])]
    .filter(([id, entry]) => purged === null || id === purged || entry.destination === purged)
    .map(([id]) => id));
  if (purged === null) {
    for (const [id, settlement] of accepted.get(registry) ?? []) accepted.get(registry)!.set(id, { ...settlement, ended: true });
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
function routeChanged(id: EnvironmentId, entry: Held, fence: Pick<Fence, "sourcePairing" | "targetPairing">) {
  return mismatched(entry.sourceRoute, fence.sourcePairing) ||
    (entry.destination !== id && mismatched(entry.targetRoute, fence.targetPairing));
}

// Account, both pairings, refusals, read restarts and purge leases fence the rows. Owner elections
// and roster revisions do not: only the next verified answer replaces or removes a bot.
function usable(registry: Registry, id: EnvironmentId, entry: Held, fence: Fence) {
  const { entries, account } = fence;
  const target = entry.destination;
  if (entry.account !== account || !entry.current() || routeChanged(id, entry, fence)) return false;
  if (!samePairings(entry.source, entries.get(id))) return false;
  if (target !== id && !samePairings(entry.target, entries.get(target))) return false;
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
  const direct = destination === sourceId;
  const entries = registry.get(environmentCatalog.catalogValueAtom).entries;
  const source = entries.get(sourceId);
  const target = direct ? undefined : entries.get(destination);
  if (!source?.enabled || (!direct && !target?.enabled)) return;
  // Capture both proven identities before any wait, as the per-computer summary does.
  const sourcePairing = persistence.pairingAtom?.(sourceId);
  const targetPairing = direct ? undefined : persistence.pairingAtom?.(destination);
  const sourceRoute = sourcePairing ? registry.get(sourcePairing) : null;
  const targetRoute = targetPairing ? registry.get(targetPairing) : sourceRoute;
  if ((sourcePairing && !sourceRoute) || (targetPairing && !targetRoute)) return;
  let settlements = accepted.get(registry);
  if (!settlements) accepted.set(registry, (settlements = new Map()));
  const routes = JSON.stringify([sourceRoute, targetRoute, destination]);
  const bots = JSON.stringify(profiles.map((bot) => bot.botId));
  const first = settlements.get(sourceId);
  if (first && (first.readAt > readAt || (first.readAt === readAt && (first.ended || first.routes !== routes)))) return;
  if (first && first.readAt === readAt && first.bots === bots && held.get(registry)?.has(sourceId)) return;
  settlements.set(sourceId, { readAt, routes, bots, ended: false });
  const account = registry.get(persistence.accountAtom);
  const sourceLease = persistence.store.lease(sourceId);
  const targetLease = direct ? sourceLease : persistence.store.lease(destination);
  const current = () => persistence.store.isCurrent(sourceLease) && persistence.store.isCurrent(targetLease);
  const clusterId = route.owner.clusterId;
  let map = held.get(registry);
  if (!map) held.set(registry, (map = new Map()));
  map.set(sourceId, {
    rows: rosterRows(profiles), readAt, destination, clusterId, account, source, target, sourceRoute, targetRoute, current,
  });
  notify();
  // Whatever the Home kept before this answer is superseded, written or not: a Hub answering
  // through its own pairing, or a write that cannot be proven or fails, leaves a tombstone.
  const supersede = () => persistence.store.writePoolHome(sourceLease, { retiredAt: readAt });
  if (!direct) return void supersede().catch(warn("update"));
  void (async () => {
    try {
      const [scope] = await persistence.scopes(registry, sourceId, true);
      if (scope === undefined || (sourceRoute !== null && routeOf(scope) !== sourceRoute) || !current() ||
        registry.get(persistence.accountAtom) !== account ||
        !samePairings(source, registry.get(environmentCatalog.catalogValueAtom).entries.get(sourceId)) ||
        (sourcePairing && registry.get(sourcePairing) !== sourceRoute) || registry.get(connectionRefusedAtom(sourceId)) ||
        incompatible(confirmed, sourceId, { destination, clusterId })) return await supersede();
      await persistence.store.writePoolHome(sourceLease, { scope, readAt, clusterId, bots: profiles });
    } catch (error) {
      await supersede();
      throw error;
    }
  })().catch(warn("update"));
}

async function restorePoolHome(registry: Registry, persistence: Persistence, id: EnvironmentId) {
  const catalog = () => registry.get(environmentCatalog.catalogValueAtom).entries;
  const source = catalog().get(id);
  const account = registry.get(persistence.accountAtom);
  if (!source?.enabled || registry.get(connectionRefusedAtom(id)) || registry.get(staleAtom("bots", id)) !== null) return;
  // Everything the restore relies on is captured before the first wait and checked after the last.
  const revision = registry.get(keptSummaryChangeAtom);
  const sourcePairing = persistence.pairingAtom?.(id);
  const prepared = sourcePairing ? registry.get(sourcePairing) : null;
  const lease = persistence.store.lease(id);
  const [scopes, state] = await Promise.all([
    persistence.scopes(registry, id, false),
    persistence.store.readPoolHome(lease, Date.now()),
  ]);
  // The roster must come through a pairing the phone still holds, and the prepared one if any.
  if (!isPoolHomeRecord(state) || !scopes.includes(state.scope) || (prepared !== null && routeOf(state.scope) !== prepared)) return;
  const current = () => persistence.store.isCurrent(lease);
  if (registry.get(keptSummaryChangeAtom) !== revision || registry.get(persistence.accountAtom) !== account ||
    catalog().get(id) !== source || !current() || (sourcePairing && registry.get(sourcePairing) !== prepared) ||
    registry.get(connectionRefusedAtom(id)) || registry.get(staleAtom("bots", id)) !== null) return;
  const { clusterId, bots } = state.data;
  const first = accepted.get(registry)?.get(id);
  if (incompatible(confirmed, id, { destination: id, clusterId }) || (first !== undefined && first.readAt >= state.readAt)) return;
  const route = routeOf(state.scope);
  const map = held.get(registry) ?? new Map<EnvironmentId, Held>();
  if (!held.has(registry)) held.set(registry, map);
  map.set(id, {
    rows: bots, readAt: state.readAt, destination: id, clusterId, account, source, target: undefined,
    sourceRoute: route, targetRoute: route, current,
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
  // oxlint-disable-next-line goat/react-effect-budget -- Restore the kept roster once per account, pairing, purge revision and display generation.
  useEffect(() => {
    if (id === null || persistence === undefined || !catalog.isReady || valid) return;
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
  }, [registry, persistence, id, catalog, account, revision, generations, sourcePairing, valid]);
  return valid && !expired ? entry : null;
}

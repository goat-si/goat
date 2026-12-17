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
import { KEPT_SUMMARY_TTL, summarize, type KeptSummary } from "./keptSummaryStore";
import { poolOwnerSnapshot, subscribePoolOwners, type MobilePoolRoute } from "./mobilePoolOwner";

type Persistence = NonNullable<ReturnType<typeof getKeptSummaryPersistence>>;
type Registry = AtomRegistry.AtomRegistry;
type Kept = KeptSummary<"home">;

/** A pooled Home's last verified roster: display rows only, never a destination or a grant. */
export interface PoolHomeRows {
  readonly rows: Kept["data"]["bots"];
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

// Held per registry so a remount, a tab switch or a dropped route repaints in the same frame. Only a
// Home whose Pool answers through the Home computer itself is kept on disk: every purge, refusal and
// re-pair of that one computer already retires its records durably. A Home on a secondary with a
// directly paired Hub is kept for this process only.
const held = new WeakMap<Registry, Map<EnvironmentId, Held>>();
const restoring = new WeakMap<Registry, Map<EnvironmentId, string>>();
// Each settled answer stays bound to the pairings that first accepted it. Offered again after a
// pairing changed, it is ignored: only a fresh answer through the new pairing can replace the rows.
const accepted = new WeakMap<Registry, Map<EnvironmentId, {
  readonly readAt: number;
  readonly routes: string;
  /** Which bots the answer listed, so an answer at the same instant with another roster still counts. */
  readonly bots: string;
}>>();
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
function drop(registry: Registry, id: EnvironmentId) {
  if (held.get(registry)?.delete(id)) notify();
}
const warn = (action: string) => () => console.warn("Could not " + action + " the Bot Home summary.");

// Disk retirements wait in a queue per computer until one pass over the computer's stored pairing
// proofs completes. A proof that cannot be read now (secure storage busy, a pairing being prepared)
// is retried on the next status, catalog or pairing change, and a restore meanwhile rejects every
// record a queued retirement covers.
type Retirement = (kept: Kept) => boolean;
const queued = new WeakMap<Registry, Map<EnvironmentId, Retirement[]>>();
const kicks = new WeakMap<Registry, () => void>();
function retireOnDisk(registry: Registry, id: EnvironmentId, matches: Retirement) {
  let map = queued.get(registry);
  if (!map) queued.set(registry, (map = new Map()));
  map.set(id, [...(map.get(id) ?? []), matches]);
  kicks.get(registry)?.();
}
const retiredOnDisk = (registry: Registry, id: EnvironmentId, kept: Kept) =>
  queued.get(registry)?.get(id)?.some((matches) => matches(kept)) === true;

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

// While persistence is installed, this follower keeps the kept projections in step with what each
// computer confirms, mounted Bot Home or not: another fleet or a standalone status retires them in
// memory and queues their removal on disk; a pairing replaced by another prepared one drops the
// rows proven through it. It reconciles at once, so a late install catches up.
onKeptSummaryInstall((registry, persistence) => {
  const reconciled = new Map<string, string | null>();
  const running = new Set<EnvironmentId>();
  const tried = new Map<EnvironmentId, number>();
  const drain = (id: EnvironmentId) => {
    const pending = queued.get(registry)?.get(id);
    if (!pending?.length || running.has(id) || Date.now() - (tried.get(id) ?? -Infinity) < 5_000) return;
    running.add(id);
    tried.set(id, Date.now());
    void (async () => {
      const scopes = await persistence.scopes(registry, id, false);
      // No stored proof at all: nothing could be restored through it either, so keep the queue.
      if (scopes.length === 0) return;
      for (const scope of scopes) {
        await persistence.store.forget(id, "home", scope, (kept) => pending.some((matches) => matches(kept)));
      }
      const map = queued.get(registry);
      const left = (map?.get(id) ?? []).filter((matches) => !pending.includes(matches));
      if (left.length) map!.set(id, left);
      else map?.delete(id);
      tried.delete(id);
    })().catch(warn("update")).finally(() => running.delete(id));
  };
  const reconcile = () => {
    // Only a paired computer can hold a kept record.
    const paired = registry.get(environmentCatalog.catalogValueAtom).entries;
    for (const [id, fleet] of confirmed) {
      if (!paired.has(id as EnvironmentId) || (reconciled.has(id) && reconciled.get(id) === fleet)) continue;
      reconciled.set(id, fleet);
      for (const [home, entry] of held.get(registry) ?? []) {
        if (incompatible(confirmed, home, entry)) drop(registry, home);
      }
      retireOnDisk(registry, id as EnvironmentId, (kept) => kept.data.clusterId !== fleet);
    }
    for (const id of queued.get(registry)?.keys() ?? []) if (paired.has(id)) drain(id);
  };
  kicks.set(registry, reconcile);
  const stopReadings = subscribePoolOwners(reconcile);
  let stopPairings: Array<() => void> = [];
  const stopCatalog = registry.subscribe(
    environmentCatalog.catalogValueAtom,
    (catalog) => {
      for (const stop of stopPairings) stop();
      stopPairings = [];
      for (const id of catalog.entries.keys()) {
        const atom = persistence.pairingAtom?.(id);
        if (atom) stopPairings.push(registry.subscribe(atom, (prepared) => {
          dropReplaced(registry, id, prepared);
          reconcile();
        }));
      }
      reconcile();
    },
    { immediate: true },
  );
  return () => {
    stopReadings();
    stopCatalog();
    for (const stop of stopPairings) stop();
    if (kicks.get(registry) === reconcile) kicks.delete(registry);
  };
});

// A purge of either computer drops every Home that names it. The purge itself removes the records
// kept under that computer, the only ones on disk that can name it.
onKeptSummaryPurge((registry, purged) => {
  const map = held.get(registry);
  if (!map) return;
  let changed = false;
  for (const [id, entry] of map) {
    if (purged === null || id === purged || entry.destination === purged) {
      changed = map.delete(id) || changed;
    }
  }
  if (changed) notify();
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
// A prepared route other than the one the rows were proven with ends them. No preparation (a drop
// or cold start) keeps them.
const mismatched = (expected: string | null, prepared: string | null) =>
  expected !== null && prepared !== null && expected !== prepared;
function routeChanged(id: EnvironmentId, entry: Held, fence: Pick<Fence, "sourcePairing" | "targetPairing">) {
  return mismatched(entry.sourceRoute, fence.sourcePairing) ||
    (entry.destination !== id && mismatched(entry.targetRoute, fence.targetPairing));
}

/** Drop, for good, the rows proven through a pairing that another prepared one replaced. */
function dropReplaced(registry: Registry, id: EnvironmentId, prepared: string | null) {
  if (prepared === null) return;
  const map = held.get(registry);
  let changed = false;
  for (const [home, entry] of map ?? []) {
    const replaced = (home === id && mismatched(entry.sourceRoute, prepared)) ||
      (entry.destination === id && entry.destination !== home && mismatched(entry.targetRoute, prepared));
    if (!replaced) continue;
    // The answer keeps its binding, so it cannot come back under the replacing pairing.
    changed = map!.delete(home) || changed;
  }
  if (changed) notify();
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
  const first = settlements.get(sourceId);
  if (first && (first.readAt > readAt || (first.readAt === readAt && first.routes !== routes))) return;
  const bots = JSON.stringify(profiles.map((bot) => bot.botId));
  if (first?.bots === bots && first.routes === routes && first.readAt === readAt && held.get(registry)?.has(sourceId)) return;
  settlements.set(sourceId, { readAt, routes, bots });
  const account = registry.get(persistence.accountAtom);
  const sourceLease = persistence.store.lease(sourceId);
  const targetLease = direct ? sourceLease : persistence.store.lease(destination);
  const current = () => persistence.store.isCurrent(sourceLease) && persistence.store.isCurrent(targetLease);
  const clusterId = route.owner.clusterId;
  const rows = summarize.home({ destination, destinationScope: "", clusterId, bots: profiles }).bots;
  heldMap(registry).set(sourceId, { rows, readAt, destination, clusterId, account, source, target, sourceRoute, targetRoute, current });
  notify();
  // Anything older kept under the Home is superseded, also when this answer is not written itself:
  // a Hub answering through its own pairing, or a write that cannot be proven or fails.
  const superseded: Retirement = (kept) => kept.readAt < readAt;
  if (!direct) return retireOnDisk(registry, sourceId, superseded);
  void (async () => {
    const [scope] = await persistence.scopes(registry, sourceId, true);
    if (scope === undefined || (sourceRoute !== null && scope.split(".", 1)[0] !== sourceRoute)) {
      return retireOnDisk(registry, sourceId, superseded);
    }
    if (!current() || registry.get(persistence.accountAtom) !== account ||
      !samePairings(source, registry.get(environmentCatalog.catalogValueAtom).entries.get(sourceId)) ||
      (sourcePairing && registry.get(sourcePairing) !== sourceRoute) ||
      registry.get(connectionRefusedAtom(sourceId)) || incompatible(confirmed, sourceId, { destination, clusterId })) return;
    try {
      await persistence.store.keep(sourceLease, "home", scope, readAt, {
        destination, destinationScope: scope, clusterId, bots: profiles,
      });
    } catch (error) {
      // A failed replacement must not leave an older roster to restore a removed bot next launch.
      retireOnDisk(registry, sourceId, superseded);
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
  const verified = await persistence.scopes(registry, id, false);
  // A prepared route rules out the scopes of every other pairing.
  const scopes = prepared === null ? verified : verified.filter((scope) => scope.split(".", 1)[0] === prepared);
  const kept = await persistence.store.restore<"home">(lease, "home", scopes, Date.now());
  if (!kept || kept.data.destination !== id || kept.data.destinationScope !== kept.scope) return;
  const current = () => persistence.store.isCurrent(lease);
  if (registry.get(keptSummaryChangeAtom) !== revision || registry.get(persistence.accountAtom) !== account ||
    catalog().get(id) !== source || !current() || (sourcePairing && registry.get(sourcePairing) !== prepared) ||
    registry.get(connectionRefusedAtom(id)) || registry.get(staleAtom("bots", id)) !== null) return;
  const { clusterId, bots } = kept.data;
  if (incompatible(confirmed, id, { destination: id, clusterId }) || retiredOnDisk(registry, id, kept) ||
    (accepted.get(registry)?.get(id)?.readAt ?? -1) > kept.readAt) return;
  const route = kept.scope.split(".", 1)[0] ?? null;
  const entry: Held = {
    rows: bots, readAt: kept.readAt, destination: id, clusterId, account, source, target: undefined,
    sourceRoute: route, targetRoute: route, current,
  };
  const map = heldMap(registry);
  const prior = map.get(id);
  if (prior && prior.readAt >= kept.readAt && usable(registry, id, prior, fenceOf(registry, persistence, id, prior))) return;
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
  // Rows proven through another pairing or for another fleet are dropped, not just hidden, so
  // clearing a preparation or a later drop cannot show them again.
  const stale = id !== null && entry !== undefined &&
    (routeChanged(id, entry, { sourcePairing, targetPairing }) || incompatible(fleets, id, entry));
  // oxlint-disable-next-line goat/react-effect-budget -- Drop rows another pairing or fleet replaced, else restore the kept ones once per account, pairing, purge revision and display generation.
  useEffect(() => {
    if (id === null || persistence === undefined) return;
    if (stale) return drop(registry, id);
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
  }, [registry, persistence, id, catalog, account, revision, generations, sourcePairing, valid, stale]);
  return valid && !expired ? entry : null;
}

import { RegistryContext, useAtomValue } from "@effect/atom-react";
import type { ConnectionCatalogEntry } from "@goat2/client-runtime/connection";
import type { BotProfile, EnvironmentId } from "@goat2/contracts";
import { Atom, type AtomRegistry } from "effect/reactivity";
import { useContext, useEffect, useSyncExternalStore } from "react";

import { environmentCatalog } from "../../connection/catalog";
import { useDeadlinePassed } from "../../lib/clock";
import { samePairings } from "./keptAnswerWrites";
import {
  connectionRefusedAtom,
  getKeptSummaryPersistence,
  keptSummaryChangeAtom,
} from "./keptPerComputerStore";
import { KEPT_SUMMARY_TTL, summarize, type KeptSummary } from "./keptSummaryStore";
import { poolOwnerSnapshot, subscribePoolOwners, type MobilePoolRoute } from "./mobilePoolOwner";

type Persistence = NonNullable<ReturnType<typeof getKeptSummaryPersistence>>;
type Registry = AtomRegistry.AtomRegistry;

/** A pooled Home's last verified roster: display rows only, never a destination or a grant. */
export interface PoolHomeRows {
  readonly rows: KeptSummary<"home">["data"]["bots"];
  readonly readAt: number;
}
interface Held extends PoolHomeRows {
  readonly destination: EnvironmentId;
  readonly clusterId: string;
  readonly account: string | null;
  readonly source: ConnectionCatalogEntry;
  readonly target: ConnectionCatalogEntry | undefined;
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

function hold(registry: Registry, id: EnvironmentId, entry: Held) {
  let map = held.get(registry);
  if (!map) held.set(registry, (map = new Map()));
  map.set(id, entry);
  for (const notify of listeners) notify();
}

interface Fence {
  readonly entries: ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>;
  readonly readings: ReturnType<typeof poolOwnerSnapshot>;
  readonly account: string | null;
  readonly revision: number;
}
const fenceOf = (registry: Registry, persistence: Persistence): Fence => ({
  entries: registry.get(environmentCatalog.catalogValueAtom).entries,
  readings: poolOwnerSnapshot(),
  account: registry.get(persistence.accountAtom),
  revision: registry.get(keptSummaryChangeAtom),
});

// Account, both pairings, refusal and purge leases fence the rows. Owner elections and roster
// revisions do not: only the next verified answer replaces or removes a bot. `revision` moves
// on every purge, which is when `current` can change.
function usable(registry: Registry, id: EnvironmentId, entry: Held, { entries, readings, account }: Fence) {
  if (entry.account !== account || !entry.current()) return false;
  if (!samePairings(entry.source, entries.get(id))) return false;
  if (entry.destination !== id && !samePairings(entry.target, entries.get(entry.destination))) return false;
  if (registry.get(connectionRefusedAtom(id)) || registry.get(connectionRefusedAtom(entry.destination))) return false;
  const reading = readings.get(id)?.value;
  return !reading || reading.owner.clusterId === entry.clusterId;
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
  const prior = held.get(registry)?.get(sourceId);
  if (prior && prior.readAt > readAt && usable(registry, sourceId, prior, fenceOf(registry, persistence))) return;
  const account = registry.get(persistence.accountAtom);
  const lease = persistence.store.lease(sourceId);
  const clusterId = route.owner.clusterId;
  const rows = summarize.home({ destination, destinationScope: "", clusterId, bots: profiles }).bots;
  hold(registry, sourceId, {
    rows, readAt, destination, clusterId, account, source, target,
    current: () => persistence.store.isCurrent(lease),
  });
  void (async () => {
    // Bind the write to the pairing that answered, as the per-computer summary does.
    const proof = async (id: EnvironmentId) => {
      const pairing = persistence.pairingAtom?.(id);
      const prepared = pairing ? registry.get(pairing) : null;
      if (pairing && !prepared) return undefined;
      const [scope] = await persistence.scopes(registry, id, true);
      if (scope === undefined || (pairing && registry.get(pairing) !== prepared) ||
        (prepared !== null && scope.split(".", 1)[0] !== prepared)) return undefined;
      return scope;
    };
    const sourceScope = await proof(sourceId);
    const destinationScope = destination === sourceId ? sourceScope : await proof(destination);
    if (sourceScope === undefined || destinationScope === undefined ||
      registry.get(persistence.accountAtom) !== account || !persistence.store.isCurrent(lease) ||
      registry.get(connectionRefusedAtom(sourceId)) || registry.get(connectionRefusedAtom(destination))) return;
    await persistence.store.keep(lease, "home", sourceScope, readAt, {
      destination, destinationScope, clusterId, bots: profiles,
    });
  })().catch(() => console.warn("Could not update the Bot Home summary."));
}

async function restorePoolHome(registry: Registry, persistence: Persistence, id: EnvironmentId) {
  const catalog = () => registry.get(environmentCatalog.catalogValueAtom).entries;
  const source = catalog().get(id);
  const account = registry.get(persistence.accountAtom);
  if (!source?.enabled || registry.get(connectionRefusedAtom(id))) return;
  const lease = persistence.store.lease(id);
  const scopes = await persistence.scopes(registry, id, false);
  const kept = await persistence.store.restore<"home">(lease, "home", scopes, Date.now());
  if (!kept) return;
  const { destination, destinationScope, clusterId, bots } = kept.data;
  const target = destination === id ? undefined : catalog().get(destination);
  if (destination !== id) {
    // A Hub reached through its own pairing must still be paired the same way.
    if (!target?.enabled || registry.get(connectionRefusedAtom(destination))) return;
    if (!(await persistence.scopes(registry, destination, false)).includes(destinationScope)) return;
  }
  if (registry.get(persistence.accountAtom) !== account || catalog().get(id) !== source ||
    (target !== undefined && catalog().get(destination) !== target) || !persistence.store.isCurrent(lease)) return;
  const prior = held.get(registry)?.get(id);
  if (prior && prior.readAt >= kept.readAt && usable(registry, id, prior, fenceOf(registry, persistence))) return;
  hold(registry, id, {
    rows: bots, readAt: kept.readAt, destination, clusterId, account, source, target,
    current: () => persistence.store.isCurrent(lease),
  });
}

const NO_ACCOUNT = Atom.make<string | null>(null);
const NOT_REFUSED = Atom.make(false);
const NO_REVISION = Atom.make(0);
const NO_CATALOG = Atom.make({ isReady: false, entries: new Map<EnvironmentId, ConnectionCatalogEntry>() });

/** The Home computer's last verified Pool roster, restored from the phone before any socket connects. */
export function usePoolHomeRows(sourceId: EnvironmentId | null): PoolHomeRows | null {
  const registry = useContext(RegistryContext);
  const persistence = sourceId === null ? undefined : getKeptSummaryPersistence(registry);
  const id = persistence === undefined ? null : sourceId;
  const account = useAtomValue(persistence?.accountAtom ?? NO_ACCOUNT);
  const catalog = useAtomValue(id === null ? NO_CATALOG : environmentCatalog.catalogValueAtom);
  const revision = useAtomValue(id === null ? NO_REVISION : keptSummaryChangeAtom);
  const entry = useSyncExternalStore(subscribe, () => (id === null ? undefined : held.get(registry)?.get(id)));
  const readings = useSyncExternalStore(subscribePoolOwners, poolOwnerSnapshot);
  const sourceRefused = useAtomValue(id === null ? NOT_REFUSED : connectionRefusedAtom(id));
  const targetRefused = useAtomValue(entry && id !== null ? connectionRefusedAtom(entry.destination) : NOT_REFUSED);
  const valid = id !== null && entry !== undefined && !sourceRefused && !targetRefused &&
    usable(registry, id, entry, { entries: catalog.entries, readings, account, revision });
  const expired = useDeadlinePassed(valid ? entry.readAt + KEPT_SUMMARY_TTL : null);
  // oxlint-disable-next-line goat/react-effect-budget -- Restore the Home's kept roster once per account and purge revision.
  useEffect(() => {
    if (id === null || persistence === undefined || !catalog.isReady || valid) return;
    const key = JSON.stringify([account, revision]);
    let map = restoring.get(registry);
    if (!map) restoring.set(registry, (map = new Map()));
    if (map.get(id) === key) return;
    map.set(id, key);
    const flights = map;
    void restorePoolHome(registry, persistence, id)
      .catch(() => console.warn("Could not read the Bot Home summary."))
      .finally(() => {
        if (flights.get(id) === key) flights.delete(id);
      });
  }, [registry, persistence, id, catalog, account, revision, valid]);
  return valid && !expired ? entry : null;
}


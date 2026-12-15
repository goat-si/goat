import { RegistryContext, useAtomValue } from "@effect/atom-react";
import type { ConnectionCatalogEntry } from "@goat2/client-runtime/connection";
import type { EnvironmentId } from "@goat2/contracts";
import * as Equal from "effect/Equal";
import { Atom, type AtomRegistry } from "effect/reactivity";
import { useContext, useEffect, useState } from "react";

import { samePairings } from "./keptAnswerWrites";
import { environmentCatalog } from "../../connection/catalog";
import { useAppActive } from "../../lib/appState";
import { useDeadlinePassed } from "../../lib/clock";
import { environmentPresentations } from "../../state/presentation";
import {
  getKeptSummaryPersistence,
  keptSummaryChangeAtom,
  staleAtom,
} from "./keptPerComputerStore";
import { KEPT_SUMMARY_TTL, type KeptSummary } from "./keptSummaryStore";
import { isComputerReadable, useComputerReadable } from "./useKeptPerComputer";

const connectedComputersAtom = Atom.make(
  (get) =>
    new Set(
      [...get(environmentPresentations.presentationsAtom)]
        .filter(([, presentation]) => presentation.connection.phase === "connected")
        .map(([id]) => id),
    ),
).pipe(Atom.withEquality(Equal.equals));

const environmentConnectedAtom = Atom.family((id: EnvironmentId) =>
  Atom.make(
    (get) =>
      get(environmentPresentations.presentationsAtom).get(id)?.connection.phase === "connected",
  ),
);

interface CatalogEntrySnapshot {
  readonly isReady: boolean;
  readonly entry: ConnectionCatalogEntry | undefined;
}

const catalogEntryAtom = Atom.family((id: EnvironmentId) =>
  Atom.make((get): CatalogEntrySnapshot => {
    const catalog = get(environmentCatalog.catalogValueAtom);
    return { isReady: catalog.isReady, entry: catalog.entries.get(id) };
  }).pipe(
    Atom.withEquality(
      (left: CatalogEntrySnapshot, right: CatalogEntrySnapshot) =>
        left.isReady === right.isReady && left.entry === right.entry,
    ),
  ),
);

const NO_CONNECTED_SET = Atom.make(new Set<EnvironmentId>());
const NOT_CONNECTED = Atom.make(false);
const NO_CATALOG = Atom.make<{
  readonly isReady: boolean;
  readonly entries: ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>;
}>({ isReady: false, entries: new Map() });
const NO_CATALOG_ENTRY = Atom.make<CatalogEntrySnapshot>({ isReady: false, entry: undefined });
const NO_RESTART = Atom.make(null);
const NO_ACCOUNT = Atom.make<string | null>(null);
const NO_REVISION = Atom.make(0);

export interface OfflineBotSummary {
  readonly environmentId: EnvironmentId;
  readonly bots: KeptSummary<"bots"> | null;
  readonly asks: KeptSummary<"asks"> | null;
}

interface InFlightSelectedRestore {
  readonly persistence: NonNullable<ReturnType<typeof getKeptSummaryPersistence>>;
  readonly entry: ConnectionCatalogEntry | undefined;
  readonly restart: { readonly route: string | null } | null;
  readonly botsListeners: Set<
    (update: { readonly summary: OfflineBotSummary; readonly valid: () => boolean }) => void
  >;
  earlyBots: { readonly summary: OfflineBotSummary; readonly valid: () => boolean } | null;
  readonly promise: Promise<{
    readonly summary: OfflineBotSummary | null;
    readonly valid: () => boolean;
  }>;
}

// Deduplicate only concurrent in-flight restores for the exact same proven scope.
// Entries are removed on settlement so later mounts always run full keychain/account/grant checks.
const inFlightSelectedRestores = new WeakMap<
  AtomRegistry.AtomRegistry,
  Map<string, InFlightSelectedRestore>
>();

function getInFlightMap(registry: AtomRegistry.AtomRegistry) {
  let map = inFlightSelectedRestores.get(registry);
  if (map === undefined) {
    map = new Map();
    inFlightSelectedRestores.set(registry, map);
  }
  return map;
}

async function restoreEnvironmentPair(
  persistence: NonNullable<ReturnType<typeof getKeptSummaryPersistence>>,
  lease: ReturnType<NonNullable<ReturnType<typeof getKeptSummaryPersistence>>["store"]["lease"]>,
  scopes: ReadonlyArray<string>,
  now: number,
  onBots?: (bots: KeptSummary<"bots">) => void,
): Promise<{
  readonly bots: KeptSummary<"bots"> | null;
  readonly asks: KeptSummary<"asks"> | null;
}> {
  if ("restorePair" in persistence.store && typeof persistence.store.restorePair === "function") {
    return persistence.store.restorePair(lease, scopes, now, onBots ? { onBots } : undefined);
  }
  const botsPromise = persistence.store.restore(lease, "bots", scopes, now).then((bots) => {
    if (bots !== null && persistence.store.isCurrent(lease)) onBots?.(bots);
    return bots;
  });
  const asksPromise = persistence.store.restore(lease, "asks", scopes, now);
  let [bots, asks] = await Promise.all([botsPromise, asksPromise]);
  if (!persistence.store.isCurrent(lease)) return { bots: null, asks: null };
  if (bots !== null && asks !== null && bots.scope !== asks.scope) {
    if (bots.readAt >= asks.readAt)
      asks = await persistence.store.restore(lease, "asks", [bots.scope], now);
    else bots = await persistence.store.restore(lease, "bots", [asks.scope], now);
  }
  return persistence.store.isCurrent(lease) ? { bots, asks } : { bots: null, asks: null };
}

export function useOfflineBotSummary(
  environmentId: EnvironmentId | null,
  visible: boolean,
): OfflineBotSummary | null {
  return useKeptBotSummary(environmentId, visible, false) ?? null;
}

// Only the selected computer may carry its verified projection across a reconnect.
// undefined means its local read is in progress. null means there is no usable summary.
export function useKeptBotSummary(
  environmentId: EnvironmentId | null,
  visible: boolean,
  throughReconnect: boolean,
): OfflineBotSummary | null | undefined {
  const registry = useContext(RegistryContext);
  const persistence = getKeptSummaryPersistence(registry);
  const activeId = visible ? environmentId : null;
  const selected = throughReconnect && environmentId !== null;
  const activeSelected = visible && selected;
  const accountAtom = persistence?.accountAtom ?? NO_ACCOUNT;
  const account = useAtomValue(visible ? accountAtom : NO_ACCOUNT);
  const connectedSet = useAtomValue(
    visible && !selected ? connectedComputersAtom : NO_CONNECTED_SET,
  );
  const selectedConnected = useAtomValue(
    activeSelected ? environmentConnectedAtom(environmentId) : NOT_CONNECTED,
  );
  const restart = useAtomValue(activeId === null ? NO_RESTART : staleAtom("bots", activeId));
  const live = activeSelected && selectedConnected;
  const routeAtom = activeSelected ? persistence?.pairingAtom?.(environmentId) : undefined;
  const route = useAtomValue(routeAtom ?? NO_ACCOUNT);
  const switching = live && !!route && restart?.route === route;
  const readableNow =
    useComputerReadable(activeId, switching) && (restart === null || switching);
  const catalog = useAtomValue(
    visible && !selected ? environmentCatalog.catalogValueAtom : NO_CATALOG,
  );
  const selectedCatalog = useAtomValue(
    activeSelected ? catalogEntryAtom(environmentId) : NO_CATALOG_ENTRY,
  );
  const catalogReady = selected ? selectedCatalog.isReady : catalog.isReady;
  const currentEntry = selected ? selectedCatalog.entry : undefined;
  const revision = useAtomValue(visible ? keptSummaryChangeAtom : NO_REVISION);
  const active = useAppActive();
  const [held, setHeld] = useState<{
    readonly account: typeof account;
    readonly catalog: typeof catalog | null;
    readonly entry: ConnectionCatalogEntry | undefined;
    readonly revision: number;
    readonly route: string | null;
    readonly valid: () => boolean;
    readonly selected: EnvironmentId | null;
    readonly summary: OfflineBotSummary;
  } | null>();

  const scope = held?.summary.bots?.scope ?? held?.summary.asks?.scope;
  const sameRoute = routeAtom === undefined || route === null || route === scope?.split(".", 1)[0];
  // Drop held state when invisible (atoms are unsubscribed so route/pairing changes are unseen)
  // and on A -> B -> unprepared so A is never resurrected while B's verification is pending.
  if (
    held !== undefined &&
    (!visible || (held !== null && selected && (!sameRoute || held.selected !== environmentId)))
  )
    setHeld(undefined);
  const allowed =
    visible &&
    held != null &&
    held.valid() &&
    (selected ? readableNow : !connectedSet.has(held.summary.environmentId)) &&
    sameRoute &&
    held.selected === environmentId &&
    (selected || held.revision === revision) &&
    (selected ? samePairings(held.entry, currentEntry) : held.catalog === catalog) &&
    held.account === account;
  const bots = allowed ? held.summary.bots : null;
  const asks = allowed ? held.summary.asks : null;
  const botsExpiry = bots === null ? null : bots.readAt + KEPT_SUMMARY_TTL;
  const asksExpiry = asks === null ? null : asks.readAt + KEPT_SUMMARY_TTL;
  const botsExpired = useDeadlinePassed(botsExpiry);
  const asksExpired = useDeadlinePassed(asksExpiry);
  const expiredAt = Math.max(
    botsExpired ? (botsExpiry ?? 0) : 0,
    asksExpired ? (asksExpiry ?? 0) : 0,
  );
  // oxlint-disable-next-line goat/react-effect-budget -- Restore only the summary authorized for the current pairing.
  useEffect(() => {
    if (!visible || !active || !catalogReady || persistence === undefined) return;
    if (selected && !readableNow) return;
    // No prepared connection yet. Keep only an already verified projection.
    // A prepared but unauthorized route has an explicit non-matching fingerprint.
    if (live && routeAtom && route === null) return;
    let current = true;
    const readable = (id: EnvironmentId) => {
      const presentation = registry.get(environmentPresentations.presentationsAtom).get(id);
      return (
        isComputerReadable(registry, id, switching) &&
        registry.get(staleAtom("bots", id)) === (switching ? restart : null) &&
        presentation?.serverConfig?.environment.capabilities.goatBotProfiles !== false &&
        (presentation?.connection.phase === "connected") === live
      );
    };
    const commitIfCurrent = (
      latest: OfflineBotSummary | null,
      valid: () => boolean,
      preserveExistingAsks = false,
    ) => {
      if (
        !current ||
        registry.get(keptSummaryChangeAtom) !== revision ||
        (routeAtom && registry.get(routeAtom) !== route) ||
        registry.get(accountAtom) !== account ||
        (selected
          ? !samePairings(
              currentEntry,
              registry.get(environmentCatalog.catalogValueAtom).entries.get(environmentId),
            )
          : registry.get(environmentCatalog.catalogValueAtom) !== catalog)
      )
        return;
      setHeld((previous) => {
        if (latest === null) return null;
        const keepAsks =
          preserveExistingAsks &&
          latest.asks === null &&
          previous != null &&
          previous.selected === environmentId &&
          previous.summary.environmentId === latest.environmentId &&
          previous.summary.asks !== null &&
          previous.summary.bots?.scope === latest.bots?.scope &&
          previous.account === account &&
          previous.route === route &&
          samePairings(previous.entry, currentEntry) &&
          previous.valid();
        return {
          account,
          catalog: selected ? null : catalog,
          entry: currentEntry,
          revision,
          route,
          valid,
          selected: environmentId,
          summary: keepAsks ? { ...latest, asks: previous.summary.asks } : latest,
        };
      });
    };

    if (selected) {
      const dedupeKey = JSON.stringify([
        environmentId,
        live,
        route,
        account,
        revision,
        expiredAt,
        switching ? (restart?.route ?? "") : null,
      ]);
      const inFlightMap = getInFlightMap(registry);
      const existing = inFlightMap.get(dedupeKey);
      let flight: InFlightSelectedRestore;
      if (
        existing !== undefined &&
        existing.persistence === persistence &&
        existing.restart === restart &&
        samePairings(existing.entry, currentEntry)
      ) {
        flight = existing;
      } else {
        const botsListeners = new Set<
          (update: { readonly summary: OfflineBotSummary; readonly valid: () => boolean }) => void
        >();
        const promise = (async () => {
          if (!readable(environmentId)) return { summary: null, valid: () => false };
          const lease = persistence.store.lease(environmentId);
          const verified = await persistence.scopes(registry, environmentId, live);
          const scopes =
            route === null
              ? verified
              : verified.filter((scope) => scope.split(".", 1)[0] === route);
          const now = Math.max(Date.now(), expiredAt);
          const valid = () => persistence.store.isCurrent(lease);
          const { bots: restoredBots, asks: restoredAsks } = await restoreEnvironmentPair(
            persistence,
            lease,
            scopes,
            now,
            (early) => {
              if (!readable(environmentId)) return;
              const update = {
                summary: { environmentId, bots: early, asks: null },
                valid,
              };
              flight.earlyBots = update;
              for (const listener of botsListeners) listener(update);
            },
          );
          if (!persistence.store.isCurrent(lease) || !readable(environmentId)) {
            return { summary: null, valid: () => false };
          }
          const readAt = Math.max(restoredBots?.readAt ?? 0, restoredAsks?.readAt ?? 0);
          return readAt > 0
            ? {
                summary: { environmentId, bots: restoredBots, asks: restoredAsks },
                valid,
              }
            : { summary: null, valid: () => false };
        })().finally(() => {
          if (inFlightMap.get(dedupeKey) === flight) inFlightMap.delete(dedupeKey);
        });
        flight = {
          persistence,
          entry: currentEntry,
          restart,
          botsListeners,
          earlyBots: null,
          promise,
        };
        inFlightMap.set(dedupeKey, flight);
      }
      const onEarlyBots = (update: {
        readonly summary: OfflineBotSummary;
        readonly valid: () => boolean;
      }) => {
        commitIfCurrent(update.summary, update.valid, true);
      };
      flight.botsListeners.add(onEarlyBots);
      if (flight.earlyBots !== null) onEarlyBots(flight.earlyBots);
      void flight.promise.then(
        ({ summary, valid }) => {
          commitIfCurrent(summary, valid, false);
        },
        () => {
          if (current) setHeld(null);
          console.warn("Could not read the offline bot summary.");
        },
      );
      return () => {
        current = false;
        flight.botsListeners.delete(onEarlyBots);
        if (flight.botsListeners.size === 0 && inFlightMap.get(dedupeKey) === flight) {
          inFlightMap.delete(dedupeKey);
        }
      };
    }

    const ids = (environmentId === null ? [...catalog.entries.keys()] : [environmentId]).filter(
      (id) => !connectedSet.has(id),
    );
    const restore = async () => {
      let latest: OfflineBotSummary | null = null;
      let latestAt = 0;
      let valid = () => false;
      for (const id of ids) {
        if (!readable(id)) continue;
        const lease = persistence.store.lease(id);
        const verified = await persistence.scopes(registry, id, live);
        const scopes =
          route === null ? verified : verified.filter((scope) => scope.split(".", 1)[0] === route);
        if (!current) return;
        const now = Math.max(Date.now(), expiredAt);
        const { bots: restoredBots, asks: restoredAsks } = await restoreEnvironmentPair(
          persistence,
          lease,
          scopes,
          now,
        );
        if (!current) return;
        if (!persistence.store.isCurrent(lease) || !readable(id)) continue;
        const readAt = Math.max(restoredBots?.readAt ?? 0, restoredAsks?.readAt ?? 0);
        if (readAt > latestAt) {
          latestAt = readAt;
          valid = () => persistence.store.isCurrent(lease);
          latest = { environmentId: id, bots: restoredBots, asks: restoredAsks };
        }
      }
      commitIfCurrent(latest, valid, false);
    };
    void restore().catch(() => {
      if (current) setHeld(null);
      console.warn("Could not read the offline bot summary.");
    });
    return () => {
      current = false;
    };
  }, [
    registry,
    persistence,
    catalog,
    catalogReady,
    currentEntry,
    connectedSet,
    environmentId,
    visible,
    active,
    accountAtom,
    account,
    revision,
    expiredAt,
    readableNow,
    restart,
    switching,
    selected,
    live,
    route,
    routeAtom,
  ]);
  if (selected && visible && readableNow && persistence && held === undefined) return undefined;
  if (!allowed) return null;
  if ((bots === null || botsExpired) && (asks === null || asksExpired)) return null;
  return {
    environmentId: held.summary.environmentId,
    bots: botsExpired ? null : bots,
    asks: asksExpired ? null : asks,
  };
}

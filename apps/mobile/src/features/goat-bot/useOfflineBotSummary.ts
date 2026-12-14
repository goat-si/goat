import { RegistryContext, useAtomValue } from "@effect/atom-react";
import type { EnvironmentId } from "@goat2/contracts";
import * as Equal from "effect/Equal";
import { Atom } from "effect/reactivity";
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

const NO_RESTART = Atom.make(null);
const NO_ACCOUNT = Atom.make<string | null>(null);
export interface OfflineBotSummary {
  readonly environmentId: EnvironmentId;
  readonly bots: KeptSummary<"bots"> | null;
  readonly asks: KeptSummary<"asks"> | null;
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
  const accountAtom = persistence?.accountAtom ?? NO_ACCOUNT;
  const account = useAtomValue(accountAtom);
  const connected = useAtomValue(connectedComputersAtom);
  const restart = useAtomValue(
    environmentId === null ? NO_RESTART : staleAtom("bots", environmentId),
  );
  const selected = throughReconnect && environmentId !== null;
  const live = selected && connected.has(environmentId);
  const routeAtom = selected ? persistence?.pairingAtom?.(environmentId) : undefined;
  const route = useAtomValue(routeAtom ?? NO_ACCOUNT);
  const switching = live && !!route && restart?.route === route;
  const readableNow =
    useComputerReadable(environmentId, switching) && (restart === null || switching);
  const catalog = useAtomValue(environmentCatalog.catalogValueAtom);
  const revision = useAtomValue(keptSummaryChangeAtom);
  const active = useAppActive();
  const [held, setHeld] = useState<{
    readonly account: typeof account;
    readonly catalog: typeof catalog;
    readonly revision: number;
    readonly valid: () => boolean;
    readonly selected: EnvironmentId | null;
    readonly summary: OfflineBotSummary;
  } | null>();

  const scope = held?.summary.bots?.scope ?? held?.summary.asks?.scope;
  const sameRoute = routeAtom === undefined || route === null || route === scope?.split(".", 1)[0];
  // A -> B -> unprepared must not resurrect A while B's verification is pending.
  if (held && selected && (!sameRoute || held.selected !== environmentId)) setHeld(undefined);
  const allowed =
    visible &&
    held != null &&
    held.valid() &&
    (selected ? readableNow : !connected.has(held.summary.environmentId)) &&
    sameRoute &&
    held.selected === environmentId &&
    (selected || held.revision === revision) &&
    (selected
      ? samePairings(held.catalog.entries.get(environmentId), catalog.entries.get(environmentId))
      : held.catalog === catalog) &&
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
    if (!visible || !active || !catalog.isReady || persistence === undefined) return;
    if (selected && !readableNow) return;
    // No prepared connection yet. Keep only an already verified projection.
    // A prepared but unauthorized route has an explicit non-matching fingerprint.
    if (live && routeAtom && route === null) return;
    let current = true;
    const ids = (environmentId === null ? [...catalog.entries.keys()] : [environmentId]).filter(
      (id) => selected || !connected.has(id),
    );
    const readable = (id: EnvironmentId) => {
      const presentation = registry.get(environmentPresentations.presentationsAtom).get(id);
      return (
        isComputerReadable(registry, id, switching) &&
        registry.get(staleAtom("bots", id)) === (switching ? restart : null) &&
        presentation?.serverConfig?.environment.capabilities.goatBotProfiles !== false &&
        (presentation?.connection.phase === "connected") === live
      );
    };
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
        let [bots, asks] = await Promise.all([
          persistence.store.restore(lease, "bots", scopes, now),
          persistence.store.restore(lease, "asks", scopes, now),
        ]);
        if (!current) return;
        if (bots !== null && asks !== null && bots.scope !== asks.scope) {
          if (bots.readAt >= asks.readAt)
            asks = await persistence.store.restore(lease, "asks", [bots.scope], now);
          else bots = await persistence.store.restore(lease, "bots", [asks.scope], now);
        }
        if (!current) return;
        if (!persistence.store.isCurrent(lease) || !readable(id)) continue;
        const readAt = Math.max(bots?.readAt ?? 0, asks?.readAt ?? 0);
        if (readAt > latestAt) {
          latestAt = readAt;
          valid = () => persistence.store.isCurrent(lease);
          latest = { environmentId: id, bots, asks };
        }
      }
      if (
        current &&
        registry.get(keptSummaryChangeAtom) === revision &&
        (!routeAtom || registry.get(routeAtom) === route) &&
        registry.get(accountAtom) === account &&
        registry.get(environmentCatalog.catalogValueAtom) === catalog
      )
        setHeld(
          latest === null
            ? null
            : { account, catalog, revision, valid, selected: environmentId, summary: latest },
        );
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
    connected,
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

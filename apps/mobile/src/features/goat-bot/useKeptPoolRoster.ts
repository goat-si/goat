import { RegistryContext, useAtomValue } from "@effect/atom-react";
import type { ConnectionCatalogEntry } from "@goat2/client-runtime/connection";
import type { BotProfile, EnvironmentId } from "@goat2/contracts";
import { Atom, type AtomRegistry } from "effect/reactivity";
import { useContext, useEffect } from "react";
import { environmentCatalog } from "../../connection/catalog";
import { useDeadlinePassed } from "../../lib/clock";
import { samePairings } from "./keptAnswerWrites";
import {
  connectionRefusedAtom, getKeptSummaryPersistence, keptReadEpochAtom, onKeptSummaryPurge, staleAtom,
} from "./keptPerComputerStore";
import { KEPT_SUMMARY_TTL } from "./keptSummaryStore";
import { isComputerReadable, useComputerReadable, useComputerRefused } from "./useKeptPerComputer";
import type { MobilePoolRoute } from "./mobilePoolOwner";
import { rememberPoolHome } from "./poolHomeSummary";

const none = Atom.make<string | null>(null);
const zero = Atom.make(0);
const noRestart = Atom.make(null);
type Entry = {
  key: string; sourceId: EnvironmentId; rows: readonly BotProfile[]; expires: number; epoch: number; sourceEpoch: number;
  account: string | null; pairing: string | null; sourcePairing: string | null;
  source: ConnectionCatalogEntry | undefined; destination: ConnectionCatalogEntry | undefined;
  homeCurrent: () => boolean;
};
const rosters = new WeakMap<AtomRegistry.AtomRegistry, Map<EnvironmentId, Entry>>();
// A purge of either computer forgets the rows it proved. An answer settled before a purge, or
// before its pairing was replaced, is never kept again; only a later answer is.
const retired = new WeakMap<AtomRegistry.AtomRegistry, { all: number; ids: Map<EnvironmentId, number> }>();
function retire(registry: AtomRegistry.AtomRegistry, id: EnvironmentId | null) {
  let marks = retired.get(registry);
  if (!marks) retired.set(registry, (marks = { all: -1, ids: new Map() }));
  if (id === null) marks.all = Date.now();
  else marks.ids.set(id, Date.now());
}
const retiredAt = (registry: AtomRegistry.AtomRegistry, ids: readonly EnvironmentId[]) => {
  const marks = retired.get(registry);
  return Math.max(marks?.all ?? -1, ...ids.map((id) => marks?.ids.get(id) ?? -1));
};
onKeptSummaryPurge((registry, purged) => {
  retire(registry, purged);
  const map = rosters.get(registry);
  for (const [id, entry] of map ?? []) {
    if (purged === null || id === purged || entry.sourceId === purged) map!.delete(id);
  }
});

/** In-memory, display-only rows. The complete owner key and both connection identities fence reuse. */
export function useKeptPoolRoster(
  route: MobilePoolRoute | null | undefined, key: string, rows: readonly BotProfile[] | undefined,
  readAt: number | undefined, homeCurrent: () => boolean,
) {
  const registry = useContext(RegistryContext);
  const id = route?.environmentId ?? null;
  const sourceId = route?.sourceId ?? null;
  const persistence = getKeptSummaryPersistence(registry);
  const catalog = useAtomValue(environmentCatalog.catalogValueAtom);
  const epoch = useAtomValue(id === null ? zero : keptReadEpochAtom(id));
  const sourceEpoch = useAtomValue(sourceId === null ? zero : keptReadEpochAtom(sourceId));
  const restart = useAtomValue(id === null ? noRestart : staleAtom("bots", id));
  const sourceRestart = useAtomValue(sourceId === null ? noRestart : staleAtom("bots", sourceId));
  const pairingAtom = id === null ? undefined : persistence?.pairingAtom?.(id);
  const sourcePairingAtom = sourceId === null ? undefined : persistence?.pairingAtom?.(sourceId);
  const pairing = useAtomValue(pairingAtom ?? none);
  const sourcePairing = useAtomValue(sourcePairingAtom ?? none);
  const account = useAtomValue(persistence?.accountAtom ?? none);
  const readable = useComputerReadable(id, false, route?.owner);
  const sourceRefused = useComputerRefused(sourceId);
  const source = sourceId === null ? undefined : catalog.entries.get(sourceId);
  const destination = id === null ? undefined : catalog.entries.get(id);
  const allowed = id !== null && sourceId !== null && readable && !sourceRefused && !restart && !sourceRestart &&
    !!source && !!destination && (!pairingAtom || !!pairing) && (!sourcePairingAtom || !!sourcePairing);
  // Only a complete settled answer is supplied here; cache never grants permission to act. The
  // same answer becomes the Home's display rows for the next drop or resumed session.
  // oxlint-disable-next-line goat/react-effect-budget -- Retain a verified owner-qualified display across tab unmounts.
  useEffect(() => {
    if (!allowed || !route || id === null || sourceId === null || !rows || readAt === undefined ||
      readAt <= retiredAt(registry, [id, sourceId]) || !homeCurrent() ||
      !isComputerReadable(registry, id, false, route?.owner) || registry.get(connectionRefusedAtom(sourceId)) ||
      registry.get(keptReadEpochAtom(id)) !== epoch || registry.get(keptReadEpochAtom(sourceId)) !== sourceEpoch ||
      (pairingAtom && registry.get(pairingAtom) !== pairing) ||
      (sourcePairingAtom && registry.get(sourcePairingAtom) !== sourcePairing) ||
      (persistence && registry.get(persistence.accountAtom) !== account) ||
      !samePairings(source, registry.get(environmentCatalog.catalogValueAtom).entries.get(sourceId)) ||
      !samePairings(destination, registry.get(environmentCatalog.catalogValueAtom).entries.get(id))) return;
    let map = rosters.get(registry);
    if (!map) rosters.set(registry, (map = new Map()));
    // The same answer offered again under another pairing is not proof for it, now or later.
    const prior = map.get(id);
    if (prior?.expires === readAt + KEPT_SUMMARY_TTL && (prior.pairing !== pairing || prior.sourcePairing !== sourcePairing)) {
      retire(registry, id);
      map.delete(id);
      return;
    }
    map.set(id, { key, sourceId, rows, expires: readAt + KEPT_SUMMARY_TTL, epoch, sourceEpoch, account,
      pairing, sourcePairing, source, destination, homeCurrent });
    rememberPoolHome(registry, route, rows, readAt);
  }, [allowed, id, sourceId, route, rows, readAt, homeCurrent, registry, key, epoch, sourceEpoch, account, pairingAtom, sourcePairingAtom, persistence,
    pairing, sourcePairing, source, destination]);
  const saved = id === null ? undefined : rosters.get(registry)?.get(id);
  const expired = useDeadlinePassed(saved?.expires ?? null);
  return allowed && saved && saved.key === key && !expired &&
    saved.epoch === epoch && saved.sourceEpoch === sourceEpoch && saved.account === account &&
    saved.pairing === pairing && saved.sourcePairing === sourcePairing &&
    samePairings(saved.source, source) && samePairings(saved.destination, destination) &&
    saved.homeCurrent() && homeCurrent()
    ? saved.rows : undefined;
}

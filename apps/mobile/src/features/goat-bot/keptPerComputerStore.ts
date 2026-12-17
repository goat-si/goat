import { forgetNewBotEnvironment } from "@goat2/client-runtime/goatBot";
import { connectionRoutes, removedWithRelay } from "@goat2/client-runtime/connection";
import type { EnvironmentId } from "@goat2/contracts";
import { createAnswerWrites, type AnswerPersistence } from "./keptAnswerWrites";
import * as Equal from "effect/Equal";
import { Atom, type AtomRegistry } from "effect/reactivity";

import { retireLocalDrafts } from "../../persistence/pairedDisplayCache";
import { environmentCatalog } from "../../connection/catalog";
import { KEPT_KINDS, type KeptKind } from "./keptSummaryStore";

export { KEPT_KINDS, type KeptKind } from "./keptSummaryStore";

type Persistence = AnswerPersistence & {
  readonly followPairings?: (
    registry: AtomRegistry.AtomRegistry,
    invalidate: (id: EnvironmentId) => void,
  ) => () => void;
  readonly observeAccount?: (accountId: string | null) => Promise<void>;
  readonly startMaintenance?: (onChange: () => void, onFailure: () => void) => () => void;
};
const installed = new WeakMap<AtomRegistry.AtomRegistry, Persistence>();
export const getKeptSummaryPersistence = (registry: AtomRegistry.AtomRegistry) =>
  installed.get(registry);
type InstallListener = (registry: AtomRegistry.AtomRegistry, persistence: Persistence) => () => void;
const installListeners = new Set<InstallListener>();
const followers = new Map<AtomRegistry.AtomRegistry, Array<() => void>>();
/** Run alongside every installed persistence, already installed ones included, until it is uninstalled. */
export function onKeptSummaryInstall(listener: InstallListener): void {
  installListeners.add(listener);
  for (const [registry, stops] of followers) {
    const persistence = installed.get(registry);
    if (persistence) stops.push(listener(registry, persistence));
  }
}
export const keptSummaryChangeAtom = Atom.make(0).pipe(Atom.keepAlive);
const writes = new WeakMap<AtomRegistry.AtomRegistry, ReturnType<typeof createAnswerWrites>>();
const noteSummaryChange = (registry: AtomRegistry.AtomRegistry) =>
  registry.update(keptSummaryChangeAtom, (value) => value + 1);
const reportStorageFailure = () => console.warn("Could not update the offline bot summary.");

interface PenAccount {
  readonly phoneKeyRef: string;
  readonly session: {
    subscribe(listener: () => void): () => void;
    getSnapshot(): {
      readonly account: {
        readonly accountId: string;
        readonly machines: readonly { readonly nodeId: string; readonly revokedAt?: number }[];
      } | null;
    };
  };
}

// Account-approved Pen machines use a separate phone identity from the managed relay.
// Its sign-out removes the keychain record before the catalog necessarily changes.
function followPenAccount(
  registry: AtomRegistry.AtomRegistry,
  { session, phoneKeyRef }: PenAccount,
) {
  let previous = session.getSnapshot().account;
  return session.subscribe(() => {
    const account = session.getSnapshot().account;
    if (account === previous) return;
    const switched = previous !== null && previous.accountId !== account?.accountId;
    previous = account;
    const revoked = new Set(
      account?.machines
        .filter((machine) => machine.revokedAt !== undefined)
        .map((machine) => machine.nodeId),
    );
    if (!switched && revoked.size === 0) return;
    for (const [id, entry] of registry.get(environmentCatalog.catalogValueAtom).entries) {
      if (
        connectionRoutes(entry).some(
          ({ target }) =>
            target._tag === "Goat2PenConnectionTarget" &&
            target.phoneKeyRef === phoneKeyRef &&
            (switched || revoked.has(target.nodeId)),
        )
      )
        refuseConnection(registry, id);
    }
  });
}

export function installKeptSummaryPersistence(
  registry: AtomRegistry.AtomRegistry,
  persistence: Persistence,
  penAccount?: PenAccount,
): () => void {
  installed.set(registry, persistence);
  const writer = createAnswerWrites(
    registry,
    persistence,
    () => noteSummaryChange(registry),
    reportStorageFailure,
  );
  writes.set(registry, writer);
  // A temporary Clerk detach also sets null. Keep the last identity for comparison on
  // reattach. Explicit sign-out already purges summaries and refuses relay-only machines.
  let account = registry.get(persistence.accountAtom);
  const stopAccount = registry.subscribe(persistence.accountAtom, (next) => {
    if (next === null || account === next) return writer.retry();
    const switched = account !== null;
    account = next;
    if (!switched) return writer.retry();
    for (const id of registry.get(environmentCatalog.catalogValueAtom).entries.keys())
      for (const kind of KEPT_KINDS) startOver(registry, id, kind, false);
    purgeKeptSummaries(registry);
  });
  const stopPairings = persistence.followPairings?.(registry, (id) => {
    if (registry.get(connectionRefusedAtom(id))) retireLocalDrafts(id);
    else refuseConnection(registry, id);
  });
  const stopPen = penAccount && followPenAccount(registry, penAccount);
  const stopMaintenance = persistence.startMaintenance?.(() => {
    writer.retry();
    noteSummaryChange(registry);
  }, reportStorageFailure);
  const stopFollowers = [...installListeners].map((listener) => listener(registry, persistence));
  followers.set(registry, stopFollowers);
  return () => {
    for (const stop of stopFollowers) stop();
    followers.delete(registry);
    stopAccount();
    stopPen?.();
    stopPairings?.();
    stopMaintenance?.();
    writer.stop();
    writes.delete(registry);
    installed.delete(registry);
  };
}

export async function observeKeptSummaryAccount(
  registry: AtomRegistry.AtomRegistry,
  accountId: string | null,
): Promise<void> {
  const observe = installed.get(registry)?.observeAccount;
  if (observe === undefined) return;
  const work = observe(accountId);
  noteSummaryChange(registry);
  await work;
  writes.get(registry)?.retry();
  noteSummaryChange(registry);
}

export function rememberKeptAnswer(
  registry: AtomRegistry.AtomRegistry,
  id: EnvironmentId,
  kind: KeptKind,
  answer: { readonly timestamp: number; readonly value: unknown },
): void {
  writes.get(registry)?.remember(id, kind, answer);
}

type PurgeListener = (registry: AtomRegistry.AtomRegistry, environmentId: EnvironmentId | null) => void;
const purgeListeners = new Set<PurgeListener>();
/** Follow summary purges (null: every computer), for projections kept under another computer. */
export function onKeptSummaryPurge(listener: PurgeListener): () => void {
  purgeListeners.add(listener);
  return () => {
    purgeListeners.delete(listener);
  };
}

export function purgeKeptSummary(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
): void {
  const persistence = installed.get(registry);
  if (persistence === undefined) return;
  for (const kind of KEPT_KINDS) writes.get(registry)?.cancel(environmentId, kind);
  void persistence.store.purge(environmentId).catch(reportStorageFailure);
  for (const listener of purgeListeners) listener(registry, environmentId);
  noteSummaryChange(registry);
}

export function purgeKeptSummaries(registry: AtomRegistry.AtomRegistry): void {
  const persistence = installed.get(registry);
  if (persistence === undefined) return;
  writes.get(registry)?.stop();
  void persistence.store.purgeAll().catch(reportStorageFailure);
  for (const listener of purgeListeners) listener(registry, null);
  // Direct pairings remain signed in. Refresh their queries to fence earlier answers while
  // retaining their in-memory profiles for the screens that can still read those computers.
  const refresh = refreshers.get(registry);
  for (const id of registry.get(environmentCatalog.catalogValueAtom).entries.keys()) {
    registry.set(keptReadEpochAtom(id), ++restarts);
    for (const kind of KEPT_KINDS) refresh?.(id, kind);
  }
  noteSummaryChange(registry);
}

let generation = 0;
const keptFamily = Atom.family((_key: string) => Atom.make<unknown>(null).pipe(Atom.keepAlive));
export const keptBotStampAtom = Atom.family((_id: EnvironmentId) =>
  Atom.make<{ readonly expires: number; readonly scope: string | null } | null>(null).pipe(
    Atom.keepAlive,
  ),
);
const flagFamily = Atom.family((_key: string) => Atom.make(false).pipe(Atom.keepAlive));
const restartFamily = Atom.family((_key: string) =>
  Atom.make<{ readonly route: string | null } | null>(null).pipe(Atom.keepAlive),
);
const epochFamily = Atom.family((_key: string) => Atom.make(0).pipe(Atom.keepAlive));
let restarts = 0;
/** Keys one computer in this generation. */
export const computerKey = (environmentId: EnvironmentId) => `${generation}:${environmentId}`;
export const keptReadEpochAtom = (environmentId: EnvironmentId) =>
  epochFamily(computerKey(environmentId));
export const keptAtom = (kind: KeptKind, environmentId: EnvironmentId) =>
  keptFamily(`${kind}:${computerKey(environmentId)}`);
// The restart a refusal or removal began, null when fresh: the read shows and keeps nothing until
// an answer settles during that same restart.
export const staleAtom = (kind: KeptKind, environmentId: EnvironmentId) =>
  restartFamily(`${kind}:${computerKey(environmentId)}`);
// Refused by the computer's connection, or its account signed out; reaching "connected" clears it.
export const connectionRefusedAtom = (environmentId: EnvironmentId) =>
  flagFamily(`connection:${computerKey(environmentId)}`);
/** The listed computers this phone counts as refusing it; an unlisted one never is. */
export const refusedComputersAtom = Atom.make((get) => {
  const refused = new Set<EnvironmentId>();
  for (const environmentId of get(environmentCatalog.catalogValueAtom).entries.keys())
    if (get(connectionRefusedAtom(environmentId))) refused.add(environmentId);
  return refused;
}).pipe(Atom.withEquality(Equal.equals));
// The follower's way to interrupt a computer's reads, so nothing in flight lands afterwards.
const refreshers = new WeakMap<
  AtomRegistry.AtomRegistry,
  (environmentId: EnvironmentId, kind: KeptKind) => void
>();
export const setReadRefresher = (
  registry: AtomRegistry.AtomRegistry,
  refresh: (environmentId: EnvironmentId, kind: KeptKind) => void,
) => refreshers.set(registry, refresh);

export function resetKeptPerComputerForTests() {
  generation += 1;
}

/** Fence the old result before refreshing the query so an earlier answer cannot be kept. */
export function startOver(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
  kind: KeptKind,
  refresh = true,
  route: string | null = null,
) {
  writes.get(registry)?.cancel(environmentId, kind);
  const restart = ++restarts;
  registry.set(keptReadEpochAtom(environmentId), restart);
  registry.set(staleAtom(kind, environmentId), { route });
  registry.set(keptAtom(kind, environmentId), null);
  if (kind === "bots") registry.set(keptBotStampAtom(environmentId), null);
  if (refresh) refreshers.get(registry)?.(environmentId, kind);
}

/** The connection refused this phone, or the account that reached the computer signed out. */
export function refuseConnection(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
  reason: "removed" | "temporary" = "removed",
) {
  if (reason === "removed") retireLocalDrafts(environmentId);
  registry.set(connectionRefusedAtom(environmentId), true);
  purgeKeptSummary(registry, environmentId);
  for (const kind of KEPT_KINDS) startOver(registry, environmentId, kind);
  forgetNewBotEnvironment(environmentId);
}

/**
 * One read refused this pairing. A sibling that answered before the refusal must be read again.
 * The refusing query keeps its failure, so observing the same refusal cannot cause a retry loop.
 */
export function refuseKeptRead(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
  refusedKind: KeptKind,
) {
  // A route change fences full answers but may still show that route's own
  // summary. A refusal must revoke that exception as well.
  const freshKinds = KEPT_KINDS.filter((kind) => {
    const restart = registry.get(staleAtom(kind, environmentId));
    return restart === null || restart.route !== null;
  });
  if (freshKinds.length === 0) return;
  purgeKeptSummary(registry, environmentId);
  for (const kind of freshKinds) startOver(registry, environmentId, kind, kind !== refusedKind);
  forgetNewBotEnvironment(environmentId);
}

/**
 * On sign-out: a computer this phone reaches only through the relay reads as refused until it
 * connects again; one with another route stays readable.
 */
export function refuseRelayOnlyComputers(registry: AtomRegistry.AtomRegistry): void {
  for (const [environmentId, entry] of registry.get(environmentCatalog.catalogValueAtom).entries)
    if (removedWithRelay(entry)) refuseConnection(registry, environmentId);
}

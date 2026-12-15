import { deadlineStore } from "@goat2/client/clock";
import { useAtomSet, useAtomValue, RegistryContext } from "@effect/atom-react";
import type { ConnectionCatalogEntry } from "@goat2/client-runtime/connection";
import type { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { Atom, type AtomRegistry } from "effect/reactivity";
import { useContext, useEffect, useSyncExternalStore } from "react";

import { environmentCatalog } from "../../connection/catalog";
import { retireLocalDrafts } from "../../persistence/pairedDisplayCache";
import { queryDenied } from "../../persistence/queryDenied";
import { samePairings } from "./keptAnswerWrites";
import { channelEnvironment } from "../../state/channels";
import { environmentPresentations } from "../../state/presentation";
import type { EnvironmentQueryView } from "../../state/query";
import {
  KEPT_KINDS,
  computerKey,
  connectionRefusedAtom,
  keptAtom,
  keptBotStampAtom,
  getKeptSummaryPersistence,
  keptReadEpochAtom,
  refuseConnection,
  refuseKeptRead,
  purgeKeptSummary,
  rememberKeptAnswer,
  setReadRefresher,
  staleAtom,
  startOver,
  type KeptKind,
} from "./keptPerComputerStore";
import { expectedOwner, type ExpectedPoolOwner } from "./mobilePoolOwner";
import { KEPT_SUMMARY_TTL } from "./keptSummaryStore";
import { openAsks } from "./openAsksRead";

export { resetKeptPerComputerForTests } from "./keptPerComputerStore";

const NO_STAMP = Atom.make(null);
const NO_KEPT = Atom.make<unknown>(null);
const NO_EPOCH = Atom.make(0);
const NOT_STALE = Atom.make(null);
const NOT_READABLE = Atom.make(false);
const NOT_STARTING_OVER = Atom.make(false);
const NOT_REFUSED = Atom.make(false);
// The bot list the roster reads, shared by every reader of a computer.
const botListOf = (
  environmentId: EnvironmentId,
  members: boolean,
  owner?: ExpectedPoolOwner,
) =>
  channelEnvironment.listBots({
    environmentId,
    input: {
      ...(members ? { includeDeleted: true } : {}),
      ...(owner ? { expectedPoolOwner: expectedOwner(owner) } : {}),
    },
  });

function parseScopedKey(key: string): {
  readonly displayOnly: boolean;
  readonly environmentId: EnvironmentId;
  readonly owner: ExpectedPoolOwner | undefined;
} {
  const [displayOnly, computer, owner] = JSON.parse(key) as [
    boolean,
    string,
    ExpectedPoolOwner | null,
  ];
  return {
    displayOnly,
    environmentId: computer.slice(computer.indexOf(":") + 1) as EnvironmentId,
    owner: owner ?? undefined,
  };
}

function scopedReadKey(
  environmentId: EnvironmentId,
  displayOnly: boolean,
  owner?: ExpectedPoolOwner,
): string {
  return JSON.stringify([
    displayOnly,
    computerKey(environmentId),
    owner === undefined ? null : expectedOwner(owner),
  ]);
}

// Derived in the same pass as the roster's own read, so no reader shows a line after a refusal.
const readableAtom = Atom.family((key: string) => {
  const { displayOnly, environmentId, owner } = parseScopedKey(key);
  return Atom.make((get) => {
    if (!get(environmentCatalog.catalogValueAtom).entries.has(environmentId)) return false;
    if (get(connectionRefusedAtom(environmentId))) return false;
    const presentation = get(environmentPresentations.presentationsAtom).get(environmentId);
    const restart = get(staleAtom("bots", environmentId));
    const restarting = restart !== null && !(displayOnly && restart.route);
    // Its config not loaded (a re-add, a cold start), whether it lists bots is unknown.
    const capabilities = presentation?.serverConfig?.environment.capabilities;
    if (capabilities === undefined) return !restarting;
    // A server known to list no bots has no bot-list read to wait for.
    if (capabilities.goatBotProfiles !== true) return true;
    if (restarting) return false;
    if (presentation?.connection.phase !== "connected") return true;
    // Refused in the render the answer arrives.
    const list = get(botListOf(environmentId, capabilities.goatBotMembers === true, owner));
    return !(list._tag === "Failure" && queryDenied(Cause.squash(list.cause)));
  });
});
// Unreadable only because a restart's fresh bot list has not answered: nothing refuses it now.
const startingOverAtom = Atom.family((key: string) => {
  const { environmentId, owner } = parseScopedKey(key);
  return Atom.make((get) => {
    if (get(staleAtom("bots", environmentId)) === null) return false;
    if (!get(environmentCatalog.catalogValueAtom).entries.has(environmentId)) return false;
    if (get(connectionRefusedAtom(environmentId))) return false;
    const capabilities = get(environmentPresentations.presentationsAtom).get(environmentId)
      ?.serverConfig?.environment.capabilities;
    if (capabilities?.goatBotProfiles !== true) return true;
    const list = get(botListOf(environmentId, capabilities.goatBotMembers === true, owner));
    return !(list._tag === "Failure" && !list.waiting && queryDenied(Cause.squash(list.cause)));
  });
});
// An unlisted computer is never refused, whatever its flag says.
const refusedAtom = Atom.family((key: string) => {
  const environmentId = key.slice(key.indexOf(":") + 1) as EnvironmentId;
  return Atom.make(
    (get) =>
      get(environmentCatalog.catalogValueAtom).entries.has(environmentId) &&
      get(connectionRefusedAtom(environmentId)),
  );
});

// The reads of each kind; a refresh replaces whatever request of theirs is in flight.
const readsOf = (
  environmentId: EnvironmentId,
  kind: KeptKind,
): ReadonlyArray<Atom.Atom<unknown>> =>
  kind === "asks"
    ? [openAsks({ environmentId, input: {} })]
    : [
        channelEnvironment.listBots({ environmentId, input: {} }),
        channelEnvironment.listBots({ environmentId, input: { includeDeleted: true } }),
      ];

/**
 * Installed once with the app's registry: a computer that leaves the catalog, or whose connection
 * refuses this phone, starts its reads over; a refused connection holds until it next connects.
 * Returns the way to stop following.
 */
export function followKeptPerComputerCatalog(registry: AtomRegistry.AtomRegistry): () => void {
  setReadRefresher(registry, (environmentId, kind) => {
    for (const read of readsOf(environmentId, kind)) registry.refresh(read);
  });
  let known = new Map<EnvironmentId, ConnectionCatalogEntry>();
  const stopCatalog = registry.subscribe(
    environmentCatalog.catalogValueAtom,
    (catalog) => {
      const before = known;
      known = new Map(catalog.entries);
      for (const [environmentId, previous] of before) {
        const current = known.get(environmentId);
        if (!current) {
          retireLocalDrafts(environmentId);
          purgeKeptSummary(registry, environmentId);
          registry.set(connectionRefusedAtom(environmentId), false);
          for (const kind of KEPT_KINDS) startOver(registry, environmentId, kind);
          continue;
        }
        // A bearer re-registration can reuse the URL and environment ID while
        // preparation is absent. Fence warm readers even with no mounted roster.
        if (samePairings(previous, current)) continue;
        retireLocalDrafts(environmentId);
        const stamp = registry.get(keptBotStampAtom(environmentId));
        if (stamp === null && registry.get(keptAtom("bots", environmentId)) === null) continue;
        const pairing = getKeptSummaryPersistence(registry)?.pairingAtom?.(environmentId);
        const route = pairing ? registry.get(pairing) : null;
        // The old prepared connection may also lag behind the new registration.
        // Its projection must not be restored while the replacement is pending.
        startOver(registry, environmentId, "bots", true, route === stamp?.scope ? null : route);
        startOver(registry, environmentId, "asks");
      }
    },
    { immediate: true },
  );
  const connected = new Set<EnvironmentId>();
  const unsupported = new Set<EnvironmentId>();
  const stopConnections = registry.subscribe(
    environmentPresentations.presentationsAtom,
    (presentations) => {
      for (const [environmentId, { connection, serverConfig }] of presentations) {
        if (serverConfig?.environment.capabilities.goatBotProfiles === false) {
          if (!unsupported.has(environmentId)) {
            unsupported.add(environmentId);
            startOver(registry, environmentId, "bots");
            purgeKeptSummary(registry, environmentId);
          }
        } else unsupported.delete(environmentId);
        const refused = connectionRefusedAtom(environmentId);
        if (connection.phase === "connected") {
          if (!connected.has(environmentId) && registry.get(refused)) registry.set(refused, false);
          connected.add(environmentId);
          continue;
        }
        connected.delete(environmentId);
        const reason = "failure" in connection ? connection.failure?.reason : null;
        if ((reason === "authentication" || reason === "permission") && !registry.get(refused))
          refuseConnection(registry, environmentId, "temporary");
      }
    },
    { immediate: true },
  );
  return () => {
    stopCatalog();
    stopConnections();
  };
}

/**
 * The live answer while the computer is connected; offline, the live answer if any, else the last
 * successful one this phone read from that computer. Nothing while the computer is unreadable, this
 * read is refused, or it is starting over. A success still marked waiting (a refresh in flight) is
 * kept too: its value is the server's last answer, and a refresh that never finishes keeps it.
 */
export function useKeptPerComputer<A>(
  kind: KeptKind,
  environmentId: EnvironmentId | null,
  live: EnvironmentQueryView<A>,
  offline: boolean,
  keepInMemory = true,
): A | null {
  return useKeptRead(kind, environmentId, live, offline, keepInMemory ? "normal" : "disk-only").data;
}

export function useKeptRead<A>(
  kind: KeptKind,
  environmentId: EnvironmentId | null,
  live: EnvironmentQueryView<A>,
  offline: boolean,
  retention: "normal" | "disk-only" | "live-only" = "normal",
  poolOwner?: ExpectedPoolOwner,
) {
  const registry = useContext(RegistryContext);
  const readable = useComputerReadable(environmentId, false, poolOwner);
  const atom =
    environmentId === null || retention === "live-only"
      ? NO_KEPT
      : keptAtom(kind, environmentId);
  const stored = useAtomValue(atom) as A | null;
  const store = useAtomSet(atom as Atom.Writable<unknown>);
  const restart = useAtomValue(environmentId === null ? NOT_STALE : staleAtom(kind, environmentId));
  const readEpochAtom = environmentId === null ? NO_EPOCH : keptReadEpochAtom(environmentId);
  const readEpoch = useAtomValue(readEpochAtom);
  const botComputer = kind === "bots" ? environmentId : null;
  const stamp = useAtomValue(botComputer === null ? NO_STAMP : keptBotStampAtom(botComputer));
  const pairingAtom =
    botComputer === null
      ? undefined
      : getKeptSummaryPersistence(registry)?.pairingAtom?.(botComputer);
  const pairing = useAtomValue(pairingAtom ?? NO_STAMP);
  const answer = live.successResult;
  const readAt = answer?.timestamp;
  const expiry = readAt === undefined ? stamp?.expires : readAt + KEPT_SUMMARY_TTL;
  const deadline = deadlineStore(botComputer === null ? null : (expiry ?? null));
  const expired = useSyncExternalStore(
    deadline.subscribe,
    deadline.getSnapshot,
    deadline.getSnapshot,
  );
  const switched = stamp?.scope != null && pairing !== null && stamp.scope !== pairing;
  const stale = restart !== null;
  // Starting over, only a settled answer seen during this restart ends it.
  const answered = stale && answer != null && !expired;
  const settled = live.isSuccess ? live.data : null;
  const denied = queryDenied(live.cause);
  // oxlint-disable-next-line goat/react-effect-budget -- Remember each computer's last answer so it still reads after that computer drops.
  useEffect(() => {
    if (environmentId === null || registry.get(readEpochAtom) !== readEpoch) return;
    if (denied) {
      refuseKeptRead(registry, environmentId, kind);
      return;
    }
    if (expired || switched) {
      if (!stale)
        startOver(registry, environmentId, kind, true, switched && !expired ? pairing : null);
      return;
    }
    if (answered) {
      // A newer restart since this render is not ended by this answer.
      const flag = staleAtom(kind, environmentId);
      if (registry.get(flag) === restart) registry.set(flag, null);
      return;
    }
    if (stale || denied || !readable) {
      if (stored !== null) store(null);
      return;
    }
    // The computer may have left the catalog or refused this phone since this render.
    const unchanged =
      registry.get(environmentCatalog.catalogValueAtom).entries.has(environmentId) &&
      registry.get(staleAtom(kind, environmentId)) === null &&
      !registry.get(connectionRefusedAtom(environmentId));
    if (!unchanged) return;
    if (pairingAtom && registry.get(pairingAtom) !== pairing) return;
    if (retention === "normal" && settled !== null) {
      // A temporary detach does not invalidate a previously bound answer. A
      // new answer without a prepared credential cannot become a cached profile.
      const unbound =
        pairingAtom &&
        !pairing &&
        (stamp?.scope === "" || stamp?.expires !== expiry || settled !== stored);
      const scope = unbound ? "" : (pairing ?? stamp?.scope ?? null);
      if (
        botComputer !== null &&
        readAt !== undefined &&
        (stamp?.expires !== expiry || stamp?.scope !== scope)
      )
        registry.set(keptBotStampAtom(botComputer), {
          expires: readAt + KEPT_SUMMARY_TTL,
          // The sentinel forces a fresh read when a route appears, even after remount.
          scope,
        });
      const cached = unbound ? null : settled;
      if (cached !== stored) store(cached);
    }
    if (retention !== "live-only" && answer !== null && !offline) rememberKeptAnswer(registry, environmentId, kind, answer);
  }, [
    registry,
    environmentId,
    kind,
    settled,
    answer,
    offline,
    retention,
    readEpochAtom,
    readEpoch,
    botComputer,
    expired,
    switched,
    stamp,
    expiry,
    readAt,
    pairing,
    pairingAtom,
    stored,
    stale,
    restart,
    answered,
    denied,
    readable,
    store,
  ]);
  if (stale || denied || !readable || expired || switched) return { data: null, display: null };
  // A failed query can still expose its previous success through AsyncResult.value.
  if (live.data !== null && (kind !== "bots" || live.error === null))
    return { data: live.data, display: null };
  if (retention === "live-only") return { data: null, display: null };
  if (offline || live.isDisabled || (live.isPending && live.error === null))
    return { data: stored, display: null };
  // A failed read must not grant actions from an old profile. Only the roster
  // projects this timestamped answer to the same display fields as SQLite.
  const display =
    stamp && stored && live.error !== null
      ? { value: stored, readAt: stamp.expires - KEPT_SUMMARY_TTL, scope: stamp.scope ?? "" }
      : null;
  return { data: null, display };
}

/**
 * Whether this phone may still read the computer: it is in the app's catalog, its connection has
 * not been refused since it last connected, and its bot list is not refused or starting over.
 * Kept answers and cached messages from it show only while this holds.
 */
function readGate(
  environmentId: EnvironmentId,
  displayOnly: boolean,
  poolOwner?: ExpectedPoolOwner,
) {
  return readableAtom(scopedReadKey(environmentId, displayOnly, poolOwner));
}

export function useComputerReadable(
  environmentId: EnvironmentId | null,
  displayOnly = false,
  poolOwner?: ExpectedPoolOwner,
): boolean {
  return useAtomValue(
    environmentId === null ? NOT_READABLE : readGate(environmentId, displayOnly, poolOwner),
  );
}

/** The same check, read from the store when a callback acts, ahead of the next render. */
export function isComputerReadable(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
  displayOnly = false,
  poolOwner?: ExpectedPoolOwner,
): boolean {
  return registry.get(readGate(environmentId, displayOnly, poolOwner));
}

/**
 * Unreadable while a refusal or removal starts the computer over, but only until its fresh bot
 * list answers: the connection is not refused and the list is not a settled refusal.
 */
export function useComputerStartingOver(
  environmentId: EnvironmentId | null,
  poolOwner?: ExpectedPoolOwner,
): boolean {
  return useAtomValue(
    environmentId === null
      ? NOT_STARTING_OVER
      : startingOverAtom(scopedReadKey(environmentId, false, poolOwner)),
  );
}

/**
 * Whether this phone counts the computer as refusing it: a connection to it was blocked for
 * authentication or permission, or a sign-out left it reachable only through the relay. Holds until
 * it next connects, and only while it is listed; after a removal and re-add, the removed
 * connection's last state can set it again.
 */
export function useComputerRefused(environmentId: EnvironmentId | null): boolean {
  return useAtomValue(
    environmentId === null ? NOT_REFUSED : refusedAtom(computerKey(environmentId)),
  );
}

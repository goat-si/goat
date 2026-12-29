// Which store card a turn's thread card names (TurnThreadCards): a thread on this machine, or a thread on another
// machine whose card the host relays under its machine-scoped key (L1 S2). A host label resolves the way the host
// resolves a host argument (extra_dispatch.rs select_ssh_host_match): an exact node id, else one machine by name in any
// case; a name two machines share resolves to none.
import { createContext, useContext, useRef, useSyncExternalStore } from "react";
import type { FleetSnapshot, MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { EnvironmentId, type ScopedThreadRef, ThreadId } from "@goat2/contracts";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { findThreadCard, machineForNode, resolveThreadOpenKey, threadKey } from "../host/threadIdentity.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { useMachineInterest, useOptionalHostClient } from "../host/HostProvider.tsx";
import { readFleetSnapshot, watchFleetSnapshot } from "./fleetSnapshot.ts";

/** Where a turn's tool call said a thread runs: no host for this machine, else the host label and the peer's node id. */
export interface TurnThreadPlace {
  readonly threadId: string;
  readonly host: string | null;
  readonly nodeId: string | null;
}

/** The card a place names: its store key (null when this app holds none) and the other machine it runs on. */
export interface TurnThreadCardLookup {
  readonly key: string | null;
  readonly machine: MachineRef | null;
  /** The host label names more than one machine here, so the card names none of them. */
  readonly ambiguous: boolean;
}

type Cards = Readonly<Record<string, ThreadCard>>;

/** Known machines from the fleet, including this host's local node id (matching mobile turnThreadCards.logic.ts). */
export interface KnownMachines {
  readonly localNodeId: string | null;
  readonly machines: ReadonlyArray<MachineRef>;
}

const NONE: TurnThreadCardLookup = { key: null, machine: null, ambiguous: false };

const cardMachinesCache = new WeakMap<Cards, ReadonlyMap<string, MachineRef>>();

function cardMachinesByNode(cards: Cards): ReadonlyMap<string, MachineRef> {
  const cached = cardMachinesCache.get(cards);
  if (cached !== undefined) return cached;
  const byNode = new Map<string, MachineRef>();
  for (const key in cards) {
    const machine = cards[key]?.machine;
    if (machine && !byNode.has(machine.nodeId)) byNode.set(machine.nodeId, machine);
  }
  cardMachinesCache.set(cards, byNode);
  return byNode;
}

function findMachineByNode(cardByNode: ReadonlyMap<string, MachineRef>, known: KnownMachines | undefined, nodeId: string): MachineRef | undefined {
  if (known !== undefined) {
    for (const machine of known.machines) {
      if (machine.nodeId === nodeId) return machine;
    }
  }
  return cardByNode.get(nodeId);
}

function findMachineByName(
  cardByNode: ReadonlyMap<string, MachineRef>,
  known: KnownMachines | undefined,
  wanted: string,
): MachineRef | "ambiguous" | null {
  let match: MachineRef | null = null;
  let knownIds: Set<string> | null = null;
  if (known !== undefined && known.machines.length > 0) {
    knownIds = new Set<string>();
    for (const machine of known.machines) {
      if (knownIds.has(machine.nodeId)) continue;
      knownIds.add(machine.nodeId);
      if (machine.name.trim().toLowerCase() === wanted) {
        if (match !== null) return "ambiguous";
        match = machine;
      }
    }
  }
  for (const [nodeId, machine] of cardByNode) {
    if (knownIds !== null && knownIds.has(nodeId)) continue;
    if (machine.name.trim().toLowerCase() === wanted) {
      if (match !== null) return "ambiguous";
      match = machine;
    }
  }
  return match;
}

/** The machine a place names, as the fleet and cards this app holds know it (`"local"` when it names this host). */
function placeMachine(
  cards: Cards,
  place: TurnThreadPlace,
  known?: KnownMachines,
): MachineRef | "local" | "ambiguous" | null {
  const cardByNode = cardMachinesByNode(cards);
  const classify = (machine: MachineRef): MachineRef | "local" =>
    known?.localNodeId != null && machine.nodeId === known.localNodeId ? "local" : machine;
  if (place.nodeId !== null) {
    if (known?.localNodeId != null && place.nodeId === known.localNodeId) return "local";
    const exactNode = findMachineByNode(cardByNode, known, place.nodeId);
    if (exactNode) return classify(exactNode);
    // A launch names its peer by Pen 2 node id; cards may hold that machine under another id. The host label then
    // names it, if exactly one machine has that name (field P0, 2026-12-06).
    const wanted = place.host?.trim().toLowerCase() || null;
    if (wanted !== null) {
      const named = findMachineByName(cardByNode, known, wanted);
      if (named === "ambiguous") return "ambiguous";
      if (named !== null) return classify(named);
    }
    return { nodeId: place.nodeId, name: place.host?.trim() || place.nodeId };
  }
  if (place.host === null) return null;
  if (known?.localNodeId != null && place.host === known.localNodeId) return "local";
  const exact = findMachineByNode(cardByNode, known, place.host);
  if (exact) return classify(exact);
  const wanted = place.host.trim().toLowerCase() || null;
  if (wanted === null) return null;
  const named = findMachineByName(cardByNode, known, wanted);
  if (named === "ambiguous") return "ambiguous";
  return named !== null ? classify(named) : null;
}

export function lookupTurnThreadCard(
  cards: Cards,
  place: TurnThreadPlace,
  contextNodeId: string | null = null,
  known?: KnownMachines,
): TurnThreadCardLookup {
  if (place.host === null && place.nodeId === null) {
    if (contextNodeId === null) {
      const card = findThreadCard(cards, place.threadId);
      return card ? { key: threadKey(card.id, card.machine), machine: card.machine ?? null, ambiguous: false } : NONE;
    }
    // A turn of a thread on another machine started or messaged this thread there (task.create, thread.send without a
    // host): its own machine first, else the one other machine holding the id, else that machine, so the card links it
    // and the card can arrive (owner bug 2026-12-04, depth 2+).
    const resolved = resolveThreadOpenKey(cards, place.threadId, contextNodeId);
    if (resolved.ambiguous) return { key: null, machine: null, ambiguous: true };
    const card = cards[resolved.key];
    const machine = card ? card.machine ?? null : machineForNode(cards, contextNodeId);
    return { key: resolved.held ? resolved.key : null, machine, ambiguous: false };
  }
  // A place on another machine resolves on that machine only: never to a same-id card here,
  // unless the place itself resolves to this local host.
  const machine = placeMachine(cards, place, known);
  if (machine === "ambiguous") return { key: null, machine: null, ambiguous: true };
  if (machine === "local") {
    const key = place.threadId;
    return { key: cards[key] ? key : null, machine: null, ambiguous: false };
  }
  if (machine === null) return NONE;
  const key = threadKey(place.threadId, machine);
  return { key: cards[key] ? key : null, machine, ambiguous: false };
}

const NO_SUBSCRIBE = () => () => {};

/** The machine of the thread whose timeline draws the turn cards (null: this machine). The lifted timeline names every
 * thread's environment as this host's, so the seam timeline provides it: a turn of a thread on another machine then
 * names a thread on that machine first (lookupTurnThreadCard), never a same-id thread here. */
export const TurnThreadContextNode = createContext<string | null>(null);

const knownMachinesCache = new WeakMap<FleetSnapshot, KnownMachines>();

function knownMachinesOfFleet(snapshot: FleetSnapshot | null): KnownMachines | undefined {
  if (snapshot === null) return undefined;
  const cached = knownMachinesCache.get(snapshot);
  if (cached !== undefined) return cached;
  const local = findLocalFleetMachine(snapshot);
  const built: KnownMachines = {
    localNodeId: local?.status.machine.nodeId ?? null,
    machines: snapshot.machines.map((machine) => machine.status.machine),
  };
  knownMachinesCache.set(snapshot, built);
  return built;
}

function lookupEqual(a: TurnThreadCardLookup, b: TurnThreadCardLookup): boolean {
  return (
    a.key === b.key &&
    a.ambiguous === b.ambiguous &&
    (a.machine === b.machine ||
      (a.machine !== null &&
        b.machine !== null &&
        a.machine.nodeId === b.machine.nodeId &&
        a.machine.name === b.machine.name))
  );
}

const READ_NONE = () => NONE;

export interface TurnThreadCardPlace extends TurnThreadCardLookup {
  /** The ref useQuietThreadShell reads, or null when this app holds no card for the thread. */
  readonly ref: ScopedThreadRef | null;
}

/** `place` null: no place to look up (a card whose machine is still being read), so no card and no interest. */
export function useTurnThreadCardPlace(place: TurnThreadPlace | null, localEnvironmentId: EnvironmentId): TurnThreadCardPlace {
  const client = useOptionalHostClient();
  const threadId = place?.threadId ?? "";
  const host = place?.host ?? null;
  const nodeId = place?.nodeId ?? null;
  const present = place !== null;
  // The timeline's own environment: a thread on another machine when it is not this one.
  const timelineNodeId = useContext(TurnThreadContextNode);
  const contextNodeId = localEnvironmentId === GOAT2_ENVIRONMENT_ID ? timelineNodeId : String(localEnvironmentId);
  const needsFleet = present && (host !== null || nodeId !== null) && client !== null && typeof client.watchFleet === "function";
  const fleetSnapshot = useSyncExternalStore(
    needsFleet ? watchFleetSnapshot(client) : NO_SUBSCRIBE,
    () => (needsFleet ? readFleetSnapshot(client) : null),
    () => null,
  );
  const known = knownMachinesOfFleet(fleetSnapshot);
  const lookupCacheRef = useRef<TurnThreadCardLookup>(NONE);
  // Reference-stable snapshot: the card re-renders only when its resolved key, machine, or ambiguity changes.
  const lookup = useSyncExternalStore(
    client && present ? cardsSubscribeOf(client) : NO_SUBSCRIBE,
    () => {
      if (!client || !present) return NONE;
      const next = lookupTurnThreadCard(client.getSnapshot().state.cards, { threadId, host, nodeId }, contextNodeId, known);
      if (lookupEqual(lookupCacheRef.current, next)) return lookupCacheRef.current;
      lookupCacheRef.current = next;
      return next;
    },
    READ_NONE,
  );
  // Another machine's card stays live only while this connection holds interest in it: at summary the host drops the
  // link (pen_links.rs), so hold it while the card is shown, and while it has not arrived so the host links it.
  useMachineInterest(lookup.machine, "visible", { open: true });
  const ref =
    lookup.key === null
      ? null
      : scopeThreadRef(lookup.machine !== null ? EnvironmentId.make(lookup.machine.nodeId) : GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
  return { ...lookup, ref };
}

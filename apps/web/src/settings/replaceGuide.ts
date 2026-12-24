// What signing out of this computer would break, and how far a move to a new one is. The warning before signing out and the
// replacement guide read the same facts, so the guide never calls a step safe that the warning would stop.
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import type { HubOwner } from "../fleet/hubOwner.ts";
import { machineOnline } from "../fleet/machineState.ts";

export interface FleetView {
  /** null while it is not here, and while the connection to the host is down: an old answer says nothing about now. */
  readonly fleet: FleetSnapshot | null;
  readonly localNodeId: string | undefined;
  readonly owner: HubOwner;
}

export interface SignOutRisk {
  /** moving: the Hub is being set up or moved, and this computer may still be part of that. */
  readonly hub: "here" | "moving" | "elsewhere" | "none";
  /** last: no other computer is on to approve a new one. unknown: the fleet is not here, so GOAT cannot tell. */
  readonly approver: "other" | "last" | "unknown";
}

const idOf = (m: FleetMachine): string => m.status.machine.nodeId;
const otherOnline = ({ fleet, localNodeId }: FleetView): FleetMachine[] =>
  (fleet?.machines ?? []).filter((m) => idOf(m) !== localNodeId && machineOnline(m.status));

export function signOutRisk(view: FleetView): SignOutRisk {
  const { fleet, localNodeId, owner } = view;
  const hubId = owner.phase === "ready" ? owner.nodeId : (fleet?.home?.nodeId ?? null);
  const hub = owner.phase === "preparing" ? "moving" : hubId === null ? "none" : hubId === localNodeId ? "here" : "elsewhere";
  if (fleet === null || localNodeId === undefined) return { hub, approver: "unknown" };
  return { hub, approver: otherOnline(view).length > 0 ? "other" : "last" };
}

export const needsSignOutWarning = (risk: SignOutRisk): boolean => risk.hub === "here" || risk.hub === "moving" || risk.approver !== "other";

export const fleetNodeIds = (fleet: FleetSnapshot): ReadonlySet<string> => new Set(fleet.machines.map(idOf));

/** The control record keeps a majority without this computer (the host's rule for removing one, account_replace_http.rs). */
function recordHoldsWithout(fleet: FleetSnapshot, nodeId: string | undefined): boolean {
  const record = fleet.controlPlane;
  if (!record || record.state !== "healthy" || record.superseded === true || record.hasQuorum === false) return false;
  const others = record.voterNodeIds.filter((id) => id !== nodeId).length;
  return others > Math.floor(record.voterNodeIds.length / 2);
}

export interface ReplaceGuide {
  /** The other computers that are on. */
  readonly others: ReadonlyArray<FleetMachine>;
  /** The one the person moves to. */
  readonly target: FleetMachine | null;
  /** It joined after the guide opened. */
  readonly targetIsNew: boolean;
  /** target / third: up and running there. unseen: no Hub that answers, so nothing is known to be safe. */
  readonly hub: "here" | "moving" | "target" | "third" | "unseen";
  readonly hubName: string | null;
  readonly canSignOut: boolean;
}

/** known: the computers in the fleet when the guide first saw it. picked: the person's own choice, which wins while it is on. */
export function replaceGuide(view: FleetView, known: ReadonlySet<string> | null, picked: string | null): ReplaceGuide {
  const { fleet, owner, localNodeId } = view;
  const others = otherOnline(view);
  const joined = known === null ? [] : others.filter((m) => !known.has(idOf(m)));
  const risk = signOutRisk(view);
  const hubId = owner.phase === "ready" ? owner.nodeId : null;
  const target =
    others.find((m) => idOf(m) === picked) ??
    joined.find((m) => idOf(m) === hubId) ??
    joined[0] ??
    others.find((m) => idOf(m) === hubId) ??
    (others.length === 1 ? others[0] : undefined) ??
    null;
  const hub =
    risk.hub === "here" || risk.hub === "moving" ? risk.hub
    : hubId === null || !others.some((m) => idOf(m) === hubId) ? "unseen"
    : target !== null && idOf(target) === hubId ? "target"
    : "third";
  return {
    others,
    target,
    targetIsNew: target !== null && joined.includes(target),
    hub,
    hubName: others.find((m) => idOf(m) === hubId)?.status.machine.name ?? null,
    canSignOut: target !== null && (hub === "target" || hub === "third") && fleet !== null && recordHoldsWithout(fleet, localNodeId),
  };
}

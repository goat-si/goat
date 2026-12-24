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
  /**
   * moving: the Hub is being set up or moved, and this computer may still be part of that. unconfirmed: the record names
   * another computer, but the Hub does not answer there.
   */
  readonly hub: "here" | "moving" | "unconfirmed" | "elsewhere" | "none";
  /** last: no other computer is on to approve a new one. unknown: the fleet is not here, so GOAT cannot tell. */
  readonly approver: "other" | "last" | "unknown";
  /** The shared control record. needs_this: without this computer's vote it loses its majority. unhealthy: it does not work now. */
  readonly record: "fine" | "needs_this" | "unhealthy";
}

const idOf = (m: FleetMachine): string => m.status.machine.nodeId;
const otherOnline = ({ fleet, localNodeId }: FleetView): FleetMachine[] =>
  (fleet?.machines ?? []).filter((m) => idOf(m) !== localNodeId && machineOnline(m.status));

/** Votes of computers that are on, so this is stricter than the host's rule for removing one (account_replace_http.rs). */
function recordRisk(view: FleetView): SignOutRisk["record"] {
  const record = view.fleet?.controlPlane;
  if (!record) return "fine";
  if (record.state !== "healthy" || record.superseded === true || record.hasQuorum === false) return "unhealthy";
  if (!record.voterNodeIds.some((id) => id === view.localNodeId)) return "fine";
  const on = new Set(otherOnline(view).map(idOf));
  return record.voterNodeIds.filter((id) => on.has(id)).length > Math.floor(record.voterNodeIds.length / 2) ? "fine" : "needs_this";
}

export function signOutRisk(view: FleetView): SignOutRisk {
  const { fleet, localNodeId, owner } = view;
  const named = fleet?.home?.nodeId ?? null;
  const hubId = owner.phase === "ready" ? owner.nodeId : named;
  const hub =
    owner.phase === "preparing" ? "moving"
    : hubId !== null && hubId === localNodeId ? "here"
    : owner.phase === "unavailable" ? "unconfirmed"
    : hubId === null ? "none"
    : "elsewhere";
  const approver = fleet === null || localNodeId === undefined ? "unknown" : otherOnline(view).length > 0 ? "other" : "last";
  return { hub, approver, record: recordRisk(view) };
}

export const needsSignOutWarning = (risk: SignOutRisk): boolean =>
  risk.approver !== "other" || risk.record !== "fine" || risk.hub === "here" || risk.hub === "moving" || risk.hub === "unconfirmed";

export const fleetNodeIds = (fleet: FleetSnapshot): ReadonlySet<string> => new Set(fleet.machines.map(idOf));

export interface ReplaceGuide {
  /** The other computers that are on. */
  readonly others: ReadonlyArray<FleetMachine>;
  /** The one the person moves to. */
  readonly target: FleetMachine | null;
  /** Chosen by the person, or joined after the guide opened. Otherwise it is only the likely one. */
  readonly confirmed: boolean;
  readonly joinedNow: boolean;
  /** The chosen computer while it is off. No other one takes its place by itself. */
  readonly away: string | null;
  /** target / third: up and running there. none: these computers share no Hub. unseen: it does not answer. */
  readonly hub: "here" | "moving" | "target" | "third" | "none" | "unseen";
  readonly hubName: string | null;
  readonly canSignOut: boolean;
}

/** known: the computers in the fleet when the guide first saw it. picked: the person's own choice, which always wins. */
export function replaceGuide(view: FleetView, known: ReadonlySet<string> | null, picked: string | null): ReplaceGuide {
  const { fleet, owner, localNodeId } = view;
  const others = otherOnline(view);
  const all = (fleet?.machines ?? []).filter((m) => idOf(m) !== localNodeId);
  const joined = known === null ? [] : all.filter((m) => !known.has(idOf(m)));
  const hubId = owner.phase === "ready" ? owner.nodeId : null;
  const chosen =
    all.find((m) => idOf(m) === picked) ??
    joined.find((m) => idOf(m) === hubId) ??
    joined.find((m) => others.includes(m)) ??
    joined[0] ??
    null;
  const likely = others.find((m) => idOf(m) === hubId) ?? (others.length === 1 ? others[0] : undefined) ?? null;
  const target = chosen === null ? likely : others.includes(chosen) ? chosen : null;
  const joinedNow = target !== null && joined.includes(target);
  const risk = signOutRisk(view);
  const hub =
    risk.hub === "here" || risk.hub === "moving" ? risk.hub
    // Right after a computer joined, a missing Hub may only not be set up yet.
    : risk.hub === "none" && !fleet?.controlPlane && !joinedNow ? "none"
    : hubId === null || !others.some((m) => idOf(m) === hubId) ? "unseen"
    : target !== null && idOf(target) === hubId ? "target"
    : "third";
  return {
    others,
    target,
    confirmed: target !== null && target === chosen,
    joinedNow,
    away: chosen !== null && target === null ? chosen.status.machine.name : null,
    hub,
    hubName: others.find((m) => idOf(m) === hubId)?.status.machine.name ?? null,
    canSignOut: target !== null && (hub === "target" || hub === "third" || hub === "none") && risk.record === "fine",
  };
}

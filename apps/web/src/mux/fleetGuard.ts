// Which Space panes restart reconcile may judge (MUX-2). A remote thread's card can be missing only because its
// machine is offline or not heard from yet, so a remote pane counts as prunable only once the fleet feed has answered
// and lists its machine online; until then it is kept (shown as offline when the fleet says so). Pure.
export interface FleetMachines {
  /** The fleet feed has answered at least once. */
  readonly known: boolean;
  readonly online: ReadonlySet<string>;
  readonly offline: ReadonlySet<string>;
}

export const UNKNOWN_FLEET: FleetMachines = { known: false, online: new Set(), offline: new Set() };

/** True when reconcile must keep the pane whatever its card or terminal list says. nodeId null: this machine. */
export function paneProtectedFromPrune(nodeId: string | null, fleet: FleetMachines): boolean {
  return nodeId !== null && !(fleet.known && fleet.online.has(nodeId));
}


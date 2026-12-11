import {
  AuthHubProxyScope,
  sessionGrantsScope,
  type AuthSessionState,
  type EnvironmentId,
  type HubNode,
} from "@goat2/contracts";
import type { HubDeviceAccess } from "@goat2/client/hub-nodes";

// Moved to @goat2/client (Cut 3C); v1 callers keep this path. hubDeviceAccess stays here: it reads
// the pairing's scopes with @goat2/contracts' sessionGrantsScope. disposableRouteRefusal stays too: only
// v1's tests call it.
export * from "@goat2/client/hub-nodes";

export function hubDeviceAccess(input: {
  readonly hubEnabled: boolean;
  readonly hubProxySupported: boolean;
  readonly session: AuthSessionState;
}): HubDeviceAccess {
  if (!input.hubProxySupported) return "update-hub";
  // A pairing that already has hub access keeps it while the hub is off.
  if (input.session.authenticated && sessionGrantsScope(input.session, AuthHubProxyScope))
    return "ready";
  if (!input.hubEnabled) return "hub-off";
  return "no-access";
}

const disposableRefusal = (label: string) =>
  `${label} is a disposable machine: GOAT reaches it only through its own Pen route, so no other route may name it. Detach it in Settings → Hub on web or desktop first.`;

/**
 * Why a person may not add another route to a saved environment: the hub reaches it as a disposable
 * machine, only through its own Pen route (design section 6). Undefined for a kept machine.
 */
export function disposableRouteRefusal(
  nodes: ReadonlyArray<Pick<HubNode, "environmentId" | "label" | "machineClass">>,
  environmentId: EnvironmentId,
): string | undefined {
  const node = nodes.find(
    (entry) => entry.environmentId === environmentId && entry.machineClass !== undefined,
  );
  return node === undefined ? undefined : disposableRefusal(node.label);
}

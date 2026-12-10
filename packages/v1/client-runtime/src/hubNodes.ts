import { AuthHubProxyScope, sessionGrantsScope, type AuthSessionState } from "@goat/contracts";
import type { HubDeviceAccess } from "@goat2/client/hub-nodes";

// Moved to @goat2/client (Cut 3C); v1 callers keep this path. hubDeviceAccess stays here: it reads
// the pairing's scopes with @goat/contracts' sessionGrantsScope.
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

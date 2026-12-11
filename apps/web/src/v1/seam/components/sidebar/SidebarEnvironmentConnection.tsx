// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/components/sidebar/SidebarEnvironmentConnection.tsx @916b5cc. GOAT 2 has one host on this machine; its connection state is the thread sidebar's Updating line, so a row draws no per-environment dot or status (v1's "connected, nothing to say" answer).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat2/contracts";

export function SidebarEnvironmentConnectionDot(_props: { environmentId: EnvironmentId }): null {
  return null;
}

export function SidebarEnvironmentConnectionStatus(_props: { environmentId: EnvironmentId }): null {
  return null;
}

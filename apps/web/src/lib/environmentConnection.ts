// Seam for v1 packages/client-runtime/src/connection (goat 916b5ccc1b2). v1's connection catalog (SSH, relay, hub
// proxy routes, credential profiles) is not carried: GOAT 2 has one local host, which v1 calls the primary target,
// with no profile and no extra routes. Type shapes follow v1 model.ts/catalog.ts; connectionStatusTitle keeps v1's
// phase wording (presentation.ts:17-24).
import type { DesktopSshEnvironmentTarget } from "@goat2/contracts";
import type * as Option from "effect/Option";
import type { EnvironmentConnectionPhase } from "@goat2/client/connection-phase";

export type { EnvironmentConnectionPhase } from "@goat2/client/connection-phase";

export interface EnvironmentConnectionPresentation {
  readonly phase: EnvironmentConnectionPhase;
  readonly error: string | null;
  readonly traceId: string | null;
  readonly unreachable?: boolean;
}

export type ConnectionTarget =
  | { readonly _tag: "PrimaryConnectionTarget"; readonly label: string }
  | { readonly _tag: "RelayConnectionTarget"; readonly label: string }
  | { readonly _tag: "SshConnectionTarget"; readonly label: string; readonly connectionId: string }
  | { readonly _tag: "HubProxyConnectionTarget"; readonly label: string };

export type ConnectionProfile =
  | { readonly _tag: "BearerConnectionProfile"; readonly authorization: string }
  | { readonly _tag: "SshConnectionProfile"; readonly target: DesktopSshEnvironmentTarget };

export interface ConnectionCatalogEntry {
  readonly target: ConnectionTarget;
  readonly profile: Option.Option<ConnectionProfile>;
  readonly enabled: boolean;
}

const PHASE_TEXT: Record<EnvironmentConnectionPhase, string> = {
  available: "Available",
  offline: "Offline",
  connecting: "Connecting...",
  reconnecting: "Reconnecting...",
  connected: "Connected",
  error: "Failed to connect",
  unsupported: "Unsupported",
};

export function connectionStatusTitle(connection: EnvironmentConnectionPresentation): string {
  return connection.phase === "error" && connection.error ? connection.error : PHASE_TEXT[connection.phase];
}

export function connectionStatusText(connection: EnvironmentConnectionPresentation): string {
  return connectionStatusTitle(connection);
}


// Seam for v1 apps/web/src/state/environments.ts (goat 916b5ccc1b2): the one GOAT 2 environment, the local host this
// app's desktop shell started (v1's primary target), connected once the host has sent its provider list.
import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId, ServerProvider } from "@goat/contracts";
import type { ConnectionCatalogEntry, EnvironmentConnectionPresentation } from "@goat/client-runtime/connection";
import * as Option from "effect/Option";

import { GOAT2_ENVIRONMENT_ID, GOAT2_ENVIRONMENT_LABEL } from "../goat2/environment";
import { serverEnvironment, type Goat2ServerConfig } from "./server";
import { hostHttpBase } from "../goat2/timeline/assetUrl.ts";
import { usePalettePort } from "../goat2/palette/palettePort";

export interface EnvironmentPresentation {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly displayUrl: string | null;
  readonly relayManaged: boolean;
  readonly entry: ConnectionCatalogEntry;
  readonly connection: EnvironmentConnectionPresentation;
  readonly serverConfig: Goat2ServerConfig | null;
}

const ENTRY: ConnectionCatalogEntry = {
  target: { _tag: "PrimaryConnectionTarget", label: GOAT2_ENVIRONMENT_LABEL },
  profile: Option.none(),
  enabled: true,
};

function presentation(
  serverConfig: Goat2ServerConfig | null,
  connectedOverride: boolean | null,
): EnvironmentPresentation {
  const phase =
    connectedOverride !== null
      ? connectedOverride
        ? "connected"
        : "offline"
      : serverConfig
        ? "connected"
        : "connecting";
  return {
    environmentId: GOAT2_ENVIRONMENT_ID,
    label: GOAT2_ENVIRONMENT_LABEL,
    displayUrl: null,
    relayManaged: false,
    entry: ENTRY,
    connection: { phase, error: null, traceId: null },
    serverConfig,
  };
}

function useLocal(): EnvironmentPresentation {
  const serverConfig = useAtomValue(serverEnvironment.configValueAtom(GOAT2_ENVIRONMENT_ID));
  const palettePort = usePalettePort();
  return presentation(serverConfig, palettePort === null ? null : palettePort.connected);
}

export function useEnvironments() {
  const local = useLocal();
  return {
    isReady: true,
    networkStatus: "online" as const,
    environments: [local],
    presentationById: new Map([[local.environmentId, local]]),
  };
}

export function usePrimaryEnvironmentId(): EnvironmentId | null {
  return GOAT2_ENVIRONMENT_ID;
}

/** v1 environments.ts:48-50 (providersByEnvironmentAtom): the one environment's provider list. */
export function useEnvironmentProviders(): ReadonlyMap<EnvironmentId, ReadonlyArray<ServerProvider>> {
  const providers = useAtomValue(serverEnvironment.providersValueAtom(GOAT2_ENVIRONMENT_ID));
  return new Map(providers ? [[GOAT2_ENVIRONMENT_ID, providers]] : []);
}

export function readPrimaryEnvironmentId(): EnvironmentId | null {
  return GOAT2_ENVIRONMENT_ID;
}

export function useEnvironment(environmentId: EnvironmentId | null): EnvironmentPresentation | null {
  const local = useLocal();
  return environmentId === GOAT2_ENVIRONMENT_ID ? local : null;
}

export function usePrimaryEnvironment(): EnvironmentPresentation | null {
  return useLocal();
}

/** wp7: GOAT 2's one environment is connected while the host is. */
export function useConnectedEnvironmentIds(): ReadonlyArray<EnvironmentId> {
  const id = usePrimaryEnvironmentId();
  return id === null ? [] : [id];
}

/** P3-F (lifted FilePreviewPanel "Open in browser"): the host's HTTP origin for GOAT 2's environment (v1
 * useEnvironmentHttpBaseUrl, state/environments.ts:81-84). */
export function useEnvironmentHttpBaseUrl(environmentId: EnvironmentId | null): string | null {
  return environmentId === GOAT2_ENVIRONMENT_ID ? (hostHttpBase() ?? window.location.origin) : null;
}

/** v1 environments.ts: one identity for the local GOAT 2 host. */
export function useEnvironmentIdentities() {
  return [{ environmentId: GOAT2_ENVIRONMENT_ID, label: GOAT2_ENVIRONMENT_LABEL }];
}

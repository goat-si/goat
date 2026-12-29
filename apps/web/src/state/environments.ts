// Seam for v1 apps/web/src/state/environments.ts (goat 916b5ccc1b2): the one GOAT 2 environment, the local host this
// app's desktop shell started (v1's primary target), connected once the host has sent its provider list.
import { useContext, useSyncExternalStore } from "react";
import { useAtomValue } from "@effect/atom-react";
import { Atom } from "effect/reactivity";
import { EnvironmentId, type ServerProvider } from "@goat2/contracts";
import type {
  ConnectionCatalogEntry,
  EnvironmentConnectionPresentation,
} from "../lib/environmentConnection.ts";
import * as Option from "effect/Option";
import type { ThreadCard } from "@goat2/contracts-rs";

import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { useOptionalFleetFeed } from "../fleet/fleetFeedStore.ts";
import { GOAT2_ENVIRONMENT_ID, localMachineLabel } from "../environment";
import { serverEnvironment, type Goat2ServerConfig } from "./server";
import { hostHttpBase } from "../timeline/assetUrl.ts";
import { usePalettePort } from "../palette/palettePort";
import { InCommandPalette } from "../palette/inCommandPalette.ts";
import { InNewThreadHero } from "../inNewThreadHero";
import { readNewThreadDraft, subscribeNewThreadDraft } from "../newThreadDraft";
import { newThreadMachineRows, readMachineProjects, subscribeMachineProjects } from "../newThreadMachines";
import { addProjectMachineFor, cachedRemoteAddProjectCapability, machineLabel } from "../palette/addProjectTarget";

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
  target: {
    _tag: "PrimaryConnectionTarget",
    // A getter: this entry is built once at import, before the chosen language loads.
    get label() {
      return localMachineLabel();
    },
  },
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
    label: localMachineLabel(),
    displayUrl: null,
    relayManaged: false,
    entry: ENTRY,
    connection: { phase, error: null, traceId: null },
    serverConfig,
  };
}

function useLocal(enabled = true): EnvironmentPresentation {
  const serverConfig = useAtomValue(
    serverEnvironment.configValueAtom(enabled ? GOAT2_ENVIRONMENT_ID : null),
  );
  const palettePort = usePalettePort();
  const connectedOverride = palettePort === null ? null : palettePort.connected;
  return presentation(serverConfig, connectedOverride);
}

const CONNECTED_LOCAL_ENVIRONMENT_IDS: ReadonlyArray<EnvironmentId> = [GOAT2_ENVIRONMENT_ID];
const EMPTY_PROVIDERS_MAP: ReadonlyMap<EnvironmentId, ReadonlyArray<ServerProvider>> = new Map();
const environmentProvidersMapAtom: Atom.Atom<
  ReadonlyMap<EnvironmentId, ReadonlyArray<ServerProvider>>
> = Atom.make((get) => {
  const providers = get(serverEnvironment.providersIgnoringCheckedAtAtom(GOAT2_ENVIRONMENT_ID));
  return providers ? new Map([[GOAT2_ENVIRONMENT_ID, providers]]) : EMPTY_PROVIDERS_MAP;
}).pipe(Atom.withLabel("goat2:environment-providers-map"));

const NO_SUBSCRIBE = () => () => {};
const EMPTY_CARDS: Readonly<Record<string, ThreadCard>> = {};
const READ_EMPTY_CARDS = () => EMPTY_CARDS;

function remotePresentation(nodeId: string, label: string, phase: "connected" | "offline" = "offline"): EnvironmentPresentation {
  const environmentId = EnvironmentId.make(nodeId);
  return {
    environmentId,
    label,
    displayUrl: null,
    relayManaged: true,
    entry: {
      target: { _tag: "RelayConnectionTarget", label },
      profile: Option.none(),
      enabled: true,
    },
    // Offline keeps CommandPalette's "Add project" picker local-only while exposing machine names
    // in projectEnvironmentLocationById and enabling environmentLabelOf search for remote threads.
    connection: { phase, error: null, traceId: null },
    serverConfig: null,
  };
}

export function useEnvironments() {
  const local = useLocal();
  const inNewThreadHero = useContext(InNewThreadHero);
  const draftMachine = useSyncExternalStore(
    inNewThreadHero ? subscribeNewThreadDraft : NO_SUBSCRIBE,
    inNewThreadHero ? () => readNewThreadDraft().machine : () => null,
    () => null,
  );
  const inPalette = useContext(InCommandPalette);
  // Lane RP: inside the palette the New chat's other machine is an Add project target; follow the draft.
  const paletteDraft = useSyncExternalStore(
    inPalette ? subscribeNewThreadDraft : NO_SUBSCRIBE,
    inPalette ? readNewThreadDraft : () => null,
    () => null,
  );
  const client = useOptionalHostClient();
  const palettePort = usePalettePort();
  const fleet = useOptionalFleetFeed();
  const hostCards = useSyncExternalStore(
    inPalette && client ? cardsSubscribeOf(client) : NO_SUBSCRIBE,
    inPalette && client ? () => client.getSnapshot().state.cards : READ_EMPTY_CARDS,
    READ_EMPTY_CARDS,
  );
  // Subscribe to cached machine add-project capabilities while palette is open so outdated machines update live.
  useSyncExternalStore(
    inPalette ? subscribeMachineProjects : NO_SUBSCRIBE,
    inPalette ? readMachineProjects : () => null,
    () => null,
  );
  if (!inPalette) {
    if (inNewThreadHero && draftMachine) {
      const remote = remotePresentation(draftMachine.nodeId, draftMachine.name.trim() || draftMachine.nodeId, "connected");
      return {
        isReady: true,
        networkStatus: "online" as const,
        environments: [local, remote],
        presentationById: new Map([[local.environmentId, local], [remote.environmentId, remote]]),
      };
    }
    return {
      isReady: true,
      networkStatus: "online" as const,
      environments: [local],
      presentationById: new Map([[local.environmentId, local]]),
    };
  }
  const remoteLabels = new Map<string, string>();
  const connectedRemoteIds = new Set<string>();
  const cards = client ? hostCards : (palettePort?.cards() ?? EMPTY_CARDS);
  for (const card of Object.values(cards)) {
    const nodeId = card.machine?.nodeId.trim();
    if (!nodeId || nodeId === GOAT2_ENVIRONMENT_ID) continue;
    const name = card.machine?.name.trim();
    if (name || !remoteLabels.has(nodeId)) {
      remoteLabels.set(nodeId, name || nodeId);
    }
  }
  // Track 2 parity: include every fleet machine in the palette's environment list (online/idle-online -> connected).
  if (fleet.snapshot) {
    const localNodeId = findLocalFleetMachine(fleet.snapshot)?.status.machine.nodeId ?? null;
    const fleetRows = newThreadMachineRows(fleet.snapshot, fleet.live, localNodeId, "");
    for (const row of fleetRows) {
      if (!row.machine || row.machine.nodeId === GOAT2_ENVIRONMENT_ID) continue;
      remoteLabels.set(row.machine.nodeId, machineLabel(row.machine));
      if (row.available && cachedRemoteAddProjectCapability(row.machine.nodeId) !== false) {
        connectedRemoteIds.add(row.machine.nodeId);
      }
    }
  }
  const environments: EnvironmentPresentation[] = [local];
  const presentationById = new Map<EnvironmentId, EnvironmentPresentation>([[local.environmentId, local]]);
  const addProjectMachine = paletteDraft?.machine ? addProjectMachineFor(paletteDraft.machine.nodeId) : null;
  if (addProjectMachine) {
    remoteLabels.set(addProjectMachine.nodeId, machineLabel(addProjectMachine));
    connectedRemoteIds.add(addProjectMachine.nodeId);
  }
  for (const [nodeId, label] of remoteLabels) {
    const remote = remotePresentation(nodeId, label, connectedRemoteIds.has(nodeId) ? "connected" : "offline");
    environments.push(remote);
    presentationById.set(remote.environmentId, remote);
  }
  return {
    isReady: true,
    networkStatus: "online" as const,
    environments,
    presentationById,
  };
}

export function usePrimaryEnvironmentId(): EnvironmentId | null {
  return GOAT2_ENVIRONMENT_ID;
}

/** v1 environments.ts:48-50 (providersByEnvironmentAtom): the one environment's provider list, stable across check-stamp-only ticks. */
export function useEnvironmentProviders(): ReadonlyMap<EnvironmentId, ReadonlyArray<ServerProvider>> {
  return useAtomValue(environmentProvidersMapAtom);
}

export function useEnvironment(environmentId: EnvironmentId | null): EnvironmentPresentation | null {
  const isLocal = environmentId === GOAT2_ENVIRONMENT_ID;
  const local = useLocal(isLocal);
  return isLocal ? local : null;
}

export function usePrimaryEnvironment(): EnvironmentPresentation | null {
  return useLocal();
}

/** wp7: GOAT 2's one environment is connected while the host is. */
export function useConnectedEnvironmentIds(): ReadonlyArray<EnvironmentId> {
  return CONNECTED_LOCAL_ENVIRONMENT_IDS;
}

/** P3-F (lifted FilePreviewPanel "Open in browser"): the host's HTTP origin for GOAT 2's environment (v1
 * useEnvironmentHttpBaseUrl, state/environments.ts:81-84). */
export function useEnvironmentHttpBaseUrl(environmentId: EnvironmentId | null): string | null {
  return environmentId === GOAT2_ENVIRONMENT_ID ? (hostHttpBase() ?? window.location.origin) : null;
}

/** v1 environments.ts: one identity for the local GOAT 2 host. */
export function useEnvironmentIdentities() {
  return [{ environmentId: GOAT2_ENVIRONMENT_ID, label: localMachineLabel() }];
}

// Lane RP + Track 2: the machine Add project works on (fleet-backed + New chat fast path), for CommandPalette.
export {
  addProjectMachineFor,
  addProjectSourcesLabel,
  addProjectTargetMachine,
  beginRemoteAddProjectResolve,
  cachedRemoteAddProjectCapability,
  cancelRemoteAddProjectResolve,
  consumePendingAddProjectMachine,
  finishRemoteAddProjectResolve,
  fleetMachineStatusSummary,
  onlineFleetRemoteMachines,
  remoteAddProjectTarget,
  resolveRemoteAddProjectTarget,
} from "../palette/addProjectTarget";

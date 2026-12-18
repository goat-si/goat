import { isGoatConnectEnabled } from "@goat2/client/goat-connect";
import * as Dialog from "../components/ui/Dialog";
import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { useCallback } from "react";

import { useSafeGT } from "../i18n/safeGT";
import { useConnectionController } from "../features/connection/useConnectionController";
import { environmentPresentations } from "./presentation";
import {
  hotShellEnvironmentsAtom,
  useConnectionsReady,
  useWorkspaceConnectionState,
  useWorkspaceEnvironments,
  workspaceConnections,
} from "./workspace";
import type { SavedRemoteConnection } from "../lib/connection";
import { appAtomRegistry } from "./atom-registry";
import type { ConnectedEnvironmentSummary, EnvironmentRuntimeState } from "./remote-runtime-types";
import { environmentSession } from "./session";
import { environmentCatalog } from "../connection/catalog";
import { hubDependentsNotice } from "./hub-dependents";
import { createRemoteEnvironmentProjectionAtoms } from "./remote-environment-projections";
import { serverEnvironment } from "./server";
import { useAtomValueHeldWhileHidden } from "./use-visible-atom-value";

const connectionPairingUrlAtom = Atom.make("").pipe(
  Atom.keepAlive,
  Atom.withLabel("mobile:connection-pairing-url"),
);

const pendingConnectionErrorAtom = Atom.make<string | null>(null).pipe(
  Atom.keepAlive,
  Atom.withLabel("mobile:pending-connection-error"),
);

export function setPendingConnectionError(message: string | null): void {
  appAtomRegistry.set(pendingConnectionErrorAtom, message);
}

const remoteEnvironmentProjections = createRemoteEnvironmentProjectionAtoms({
  presentationAtom: environmentPresentations.presentationAtom,
  preparedConnectionAtom: environmentSession.preparedConnectionValueAtom,
  serverConfigAtom: serverEnvironment.configValueAtom,
});

export const environmentConnectedAtom = Atom.family((environmentId: EnvironmentId) =>
  Atom.make(
    (get) =>
      get(remoteEnvironmentProjections.runtimeStateAtom(environmentId))?.connectionState ===
      "connected",
  ).pipe(Atom.withLabel(`mobile:environment-connected:${environmentId}`)),
);

const EMPTY_SAVED_CONNECTION_ATOM = Atom.make<SavedRemoteConnection | null>(null).pipe(
  Atom.withLabel("mobile:saved-connection:empty"),
);

const EMPTY_RUNTIME_STATE_ATOM = Atom.make<EnvironmentRuntimeState | null>(null).pipe(
  Atom.withLabel("mobile:environment-runtime-state:empty"),
);

export const savedConnectionsByIdAtom = Atom.make((get) => {
  const catalog = get(environmentCatalog.catalogValueAtom);
  return Object.fromEntries(
    [...catalog.entries.keys()].flatMap((environmentId) => {
      const connection = get(remoteEnvironmentProjections.savedConnectionAtom(environmentId));
      return connection === null ? [] : [[environmentId, connection]];
    }),
  ) as Record<EnvironmentId, SavedRemoteConnection>;
}).pipe(Atom.withLabel("mobile:saved-connections-by-id"));

export function useSavedRemoteConnections() {
  // Connection churn across many computers renders nothing in a hidden workspace tab.
  const catalog = useAtomValueHeldWhileHidden(environmentCatalog.catalogValueAtom);
  const savedConnectionsById = useAtomValueHeldWhileHidden(savedConnectionsByIdAtom);

  return {
    isLoadingSavedConnection: !catalog.isReady,
    savedConnectionsById,
  };
}

export function useSavedRemoteConnection(
  environmentId: EnvironmentId | null,
): SavedRemoteConnection | null {
  return useAtomValue(
    environmentId === null
      ? EMPTY_SAVED_CONNECTION_ATOM
      : remoteEnvironmentProjections.savedConnectionAtom(environmentId),
  );
}

export function useRemoteEnvironmentRuntime(
  environmentId: EnvironmentId | null,
): EnvironmentRuntimeState | null {
  return useAtomValue(
    environmentId === null
      ? EMPTY_RUNTIME_STATE_ATOM
      : remoteEnvironmentProjections.runtimeStateAtom(environmentId),
  );
}

/** Whether an environment is connected now, for an action that runs outside render. */
export function isEnvironmentConnected(environmentId: EnvironmentId): boolean {
  return (
    appAtomRegistry.get(remoteEnvironmentProjections.runtimeStateAtom(environmentId))
      ?.connectionState === "connected"
  );
}

export function useRemoteConnectionStatus() {
  const state = useWorkspaceConnectionState();
  const connectedEnvironments: ReadonlyArray<ConnectedEnvironmentSummary> =
    useWorkspaceEnvironments();
  const pendingConnectionError = useAtomValue(pendingConnectionErrorAtom);

  return {
    connectedEnvironments,
    connectionState: state.connectionState,
    connectionError: pendingConnectionError ?? state.connectionError,
  };
}

function connectedIn(
  environments: ReadonlyArray<{ readonly environmentId: EnvironmentId; readonly connectionState: string }>,
  environmentId: EnvironmentId | null,
): boolean | null {
  if (environments.length === 0) return null;
  return (
    environmentId !== null &&
    environments.some(
      (environment) =>
        environment.environmentId === environmentId && environment.connectionState === "connected",
    )
  );
}

/**
 * Whether one machine is connected, as useWorkspaceEnvironments lists it (the Frame-0 hot-shell machines until the
 * catalog is ready). Each list is reduced to this machine's answer before React sees it, so a row renders again only
 * when its own machine connects or drops, never when another computer does.
 */
export function useRemoteEnvironmentConnected(environmentId: EnvironmentId | null): boolean {
  const isReady = useConnectionsReady();
  const projected = useAtomValue(workspaceConnections.environmentsAtom, (environments) =>
    connectedIn(environments, environmentId),
  );
  const hotShell = useAtomValue(hotShellEnvironmentsAtom, (environments) =>
    connectedIn(environments, environmentId),
  );
  if (projected !== null) return projected;
  return !isReady && hotShell !== null ? hotShell : false;
}

/** Non-subscribing reconnect action so thread routes do not subscribe to all environments. */
export function useReconnectEnvironment() {
  const controller = useConnectionController();
  return useCallback(
    (environmentId: EnvironmentId) => controller.retryEnvironment(environmentId),
    [controller],
  );
}

export function useRemoteConnections() {
  const gt = useSafeGT();
  const controller = useConnectionController();
  const connectionPairingUrl = useAtomValue(connectionPairingUrlAtom);
  const { connectedEnvironments, connectionError, connectionState } = useRemoteConnectionStatus();

  const onChangeConnectionPairingUrl = useCallback((pairingUrl: string) => {
    appAtomRegistry.set(connectionPairingUrlAtom, pairingUrl);
  }, []);

  const onConnectPress = useCallback(
    (pairingUrl?: string, expectedEnvironmentId?: EnvironmentId, preferRoute?: true) =>
      preferRoute
        ? controller.connectPairingUrl(
            pairingUrl ?? connectionPairingUrl,
            expectedEnvironmentId,
            preferRoute,
          )
        : controller.connectPairingUrl(pairingUrl ?? connectionPairingUrl, expectedEnvironmentId),
    [connectionPairingUrl, controller],
  );

  const onReconnectEnvironment = useCallback(
    (environmentId: EnvironmentId) => controller.retryEnvironment(environmentId),
    [controller],
  );
  const onSetEnvironmentEnabled = useCallback(
    (environmentId: EnvironmentId, enabled: boolean) =>
      controller.setEnvironmentEnabled(environmentId, enabled),
    [controller],
  );
  const onUpdateEnvironment = useCallback(
    (
      environmentId: EnvironmentId,
      updates: { readonly label: string; readonly displayUrl: string },
    ) => controller.updateEnvironment(environmentId, updates),
    [controller],
  );

  const onRemoveEnvironmentPress = useCallback(
    (environmentId: EnvironmentId) => {
      const environment = connectedEnvironments.find(
        (candidate) => candidate.environmentId === environmentId,
      );
      if (!environment) {
        return;
      }
      // Removing a hub also removes the machines reached only through it (GOAT 1 #3633).
      const dependents = hubDependentsNotice(
        appAtomRegistry.get(environmentCatalog.catalogValueAtom).entries,
        environmentId,
        environment.environmentLabel,
      );
      const dependentsParagraph = dependents === null ? "" : `\n\n${dependents}`;
      const remove = {
        text: gt("Remove"),
        style: "destructive",
        onPress: () => {
          void controller.removeEnvironment(environmentId);
        },
      } as const;
      if (environment.isRelayManaged && isGoatConnectEnabled()) {
        Dialog.alert(
          gt("Remove from this device?"),
          `${gt("Forget {label} and its cached threads on this device.", { label: environment.environmentLabel })}${dependentsParagraph}\n\n${gt("It stays on your GOAT Connect account and keeps its host space. Deregister it under GOAT Account → GOAT Connect to free it.")}`,
          [{ text: gt("Cancel"), style: "cancel" }, remove],
        );
        return;
      }
      Dialog.alert(
        gt("Remove from this device?"),
        `${gt("Forget {label} and its cached threads on this device. Switch it off instead to keep it saved.", { label: environment.environmentLabel })}${dependentsParagraph}`,
        [{ text: gt("Cancel"), style: "cancel" }, remove],
      );
    },
    [connectedEnvironments, controller, gt],
  );

  return {
    connectionPairingUrl,
    connectionState,
    connectionError,
    connectedEnvironments,
    connectedEnvironmentCount: connectedEnvironments.length,
    onChangeConnectionPairingUrl,
    onConnectPress,
    onReconnectEnvironment,
    onSetEnvironmentEnabled,
    onUpdateEnvironment,
    onRemoveEnvironmentPress,
  };
}

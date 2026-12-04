import { isGoatConnectEnabled } from "@goat/shared/goatConnect";
import * as Dialog from "../components/ui/Dialog";
import { useAtomValue } from "@effect/atom-react";
import { useNavigation } from "@react-navigation/native";
import type { EnvironmentId } from "@goat/contracts";
import { Atom } from "effect/reactivity";
import { useCallback } from "react";

import { hasCloudPublicConfig } from "../features/cloud/publicConfig";
import { useConnectionController } from "../features/connection/useConnectionController";
import { environmentPresentations } from "./presentation";
import { useWorkspaceConnectionState, useWorkspaceEnvironments } from "./workspace";
import type { SavedRemoteConnection } from "../lib/connection";
import { appAtomRegistry } from "./atom-registry";
import type { ConnectedEnvironmentSummary, EnvironmentRuntimeState } from "./remote-runtime-types";
import { environmentSession } from "./session";
import { environmentCatalog } from "../connection/catalog";
import { hubDependentsNotice } from "./hub-dependents";
import { createRemoteEnvironmentProjectionAtoms } from "./remote-environment-projections";
import { serverEnvironment } from "./server";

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
  const catalog = useAtomValue(environmentCatalog.catalogValueAtom);
  const savedConnectionsById = useAtomValue(savedConnectionsByIdAtom);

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

/** Non-subscribing reconnect action so thread routes do not subscribe to all environments. */
export function useReconnectEnvironment() {
  const controller = useConnectionController();
  return useCallback(
    (environmentId: EnvironmentId) => controller.retryEnvironment(environmentId),
    [controller],
  );
}

export function useRemoteConnections() {
  const controller = useConnectionController();
  const navigation = useNavigation();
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
        text: "Remove",
        style: "destructive",
        onPress: () => {
          void controller.removeEnvironment(environmentId);
        },
      } as const;
      if (environment.isRelayManaged && isGoatConnectEnabled()) {
        Dialog.alert(
          "Remove from this device?",
          `Forget ${environment.environmentLabel} and its cached threads on this device.${dependentsParagraph}\n\nIt stays on your GOAT Connect account and keeps its host space. Deregister it under GOAT Account → GOAT Connect to free it.`,
          [
            { text: "Cancel", style: "cancel" },
            // SettingsAuth renders nothing in builds without cloud config.
            ...(hasCloudPublicConfig()
              ? [
                  {
                    text: "Open GOAT Account",
                    onPress: () => navigation.navigate("SettingsAuth"),
                  },
                ]
              : []),
            remove,
          ],
        );
        return;
      }
      Dialog.alert(
        "Remove from this device?",
        `Forget ${environment.environmentLabel} and its cached threads on this device. Switch it off instead to keep it saved.${dependentsParagraph}`,
        [{ text: "Cancel", style: "cancel" }, remove],
      );
    },
    [connectedEnvironments, controller, navigation],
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

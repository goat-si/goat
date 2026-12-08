import { useSafeGT } from "../../i18n/safeGT";
import { useRemoteConnections } from "../../state/use-remote-environment-registry";
import { splitEnvironmentSections } from "./environmentSections";

/**
 * Label for entry points that open the pairing screen without an intent: the screen becomes
 * Change hub once a server is saved, so the button has to say so.
 */
export function useConnectHubEntryLabel(): string {
  const gt = useSafeGT();
  const { connectedEnvironments } = useRemoteConnections();
  const { localEnvironments } = splitEnvironmentSections({
    connectedEnvironments,
    cloudEnvironments: null,
  });
  return localEnvironments.length === 0 ? gt("Connect hub") : gt("Change hub");
}

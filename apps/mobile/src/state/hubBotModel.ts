import {
  AuthOrchestrationOperateScope,
  AuthSettingsWriteScope,
  type EnvironmentId,
  type ServerConfig,
  type ServerProvider,
} from "@goat2/contracts";
import { useEffect, useMemo, useState } from "react";

import { useGoat2PhoneCapabilities } from "./goat2PhoneCapabilities";
import {
  HUB_BOT_MODEL_RETRY_MS,
  hubBotModelRoute,
  hubServerConfig,
  type HubBotModelRoute,
  type HubPoolOwner,
} from "./hubBotModelRoute";
import { projectEnvironment } from "./projects";
import { useEnvironmentScope } from "./session";
import { useAtomCommand } from "./use-atom-command";

export {
  GOAT2_PHONE_CAPABILITY_HUB_BOT_MODEL,
  HUB_BOT_MODEL_RETRY_MS,
  hubBotModelRoute,
  hubServerConfig,
  type HubBotModelRoute,
  type HubPoolOwner,
} from "./hubBotModelRoute";

/**
 * The Hub bot model route for `environmentId` (a paired secondary) and the Hub's own providers, read through that
 * secondary. Null until both are known; a failed read is retried every {@link HUB_BOT_MODEL_RETRY_MS}.
 */
export function useHubBotModel(
  environmentId: EnvironmentId | null,
  owner: HubPoolOwner | null | undefined,
  config: ServerConfig | null | undefined,
): { readonly route: HubBotModelRoute; readonly serverConfig: ServerConfig } | null {
  const viaSecondary = environmentId !== null && !!owner && owner.nodeId !== environmentId;
  const caps = useGoat2PhoneCapabilities(viaSecondary ? environmentId : null, viaSecondary);
  const canWriteSettings = useEnvironmentScope(viaSecondary ? environmentId : null, AuthSettingsWriteScope);
  const canOperate = useEnvironmentScope(viaSecondary ? environmentId : null, AuthOrchestrationOperateScope);
  const route =
    viaSecondary && caps.loaded
      ? hubBotModelRoute({ environmentId, owner, capabilities: caps.capabilities, canWriteSettings, canOperate })
      : null;
  const readOptions = useAtomCommand(projectEnvironment.readMachineNewThreadOptions, { reportFailure: false });
  const key = route === null || environmentId === null ? null : `${environmentId}\0${route.hub.nodeId}`;
  const [read, setRead] = useState<{ readonly key: string; readonly providers: ReadonlyArray<ServerProvider> } | null>(
    null,
  );
  const [attempt, setAttempt] = useState(0);
  const hubNodeId = route?.hub.nodeId ?? null;
  // oxlint-disable-next-line goat/react-effect-budget -- Reads the Hub's providers through the paired host once per route (and again after a failure), so the header picker lists the models the Hub runs.
  useEffect(() => {
    if (key === null || environmentId === null || hubNodeId === null) return;
    let live = true;
    let retry: ReturnType<typeof setTimeout> | undefined;
    void readOptions({ environmentId, input: { machine: { nodeId: hubNodeId, name: hubNodeId } } }).then((result) => {
      if (!live) return;
      if (result._tag === "Success") {
        setRead({ key, providers: result.value.providers });
      } else {
        retry = setTimeout(() => setAttempt((n) => n + 1), HUB_BOT_MODEL_RETRY_MS);
      }
    });
    return () => {
      live = false;
      if (retry !== undefined) clearTimeout(retry);
    };
  }, [key, environmentId, hubNodeId, attempt, readOptions]);
  const providers = read !== null && read.key === key ? read.providers : null;
  // One config object per Hub read, so the model sheet keeps its built list while nothing changed.
  const serverConfig = useMemo(
    () => (providers !== null && config ? hubServerConfig(config, providers) : null),
    [providers, config],
  );
  if (route === null || serverConfig === null) return null;
  return { route, serverConfig };
}

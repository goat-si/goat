import {
  AuthOrchestrationOperateScope,
  AuthSettingsWriteScope,
  type EnvironmentId,
  type ServerProvider,
} from "@goat2/contracts";
import { useEffect, useState } from "react";

import { useGoat2PhoneCapabilities } from "./goat2PhoneCapabilities";
import { projectEnvironment } from "./projects";
import { useEnvironmentScope } from "./session";
import { useAtomCommand } from "./use-atom-command";

/** The paired host relays an owner phone's model change of a Pool-mapped Hub bot (host phone_roster.rs). */
export const GOAT2_PHONE_CAPABILITY_HUB_BOT_MODEL = "hub_bot_model" as const;

/** A failed read of the Hub's models is tried again this often while the picker wants them. */
export const HUB_BOT_MODEL_RETRY_MS = 15_000;

export interface HubPoolOwner {
  readonly clusterId: string;
  readonly nodeId: string;
  readonly generation: string;
  readonly rosterRevision: string;
}

export interface HubBotModelRoute {
  /** The Hub, named by node id as the paired host resolves it. */
  readonly hub: { readonly nodeId: string; readonly name: string };
  /** Sent with update_bot; the paired host refuses the change once its Pool owner differs. */
  readonly expectedPoolOwner: HubPoolOwner;
}

/**
 * The route for changing a Hub bot's model from a phone paired to a secondary, or null when the phone may not: the
 * paired host is the Hub itself (or not in a Pool), it does not relay the change (an older GOAT 2), or this pairing
 * lacks the settings or operate scope the host checks.
 */
export function hubBotModelRoute(input: {
  readonly environmentId: string;
  readonly owner: HubPoolOwner | null | undefined;
  readonly capabilities: ReadonlyArray<string>;
  readonly canWriteSettings: boolean;
  readonly canOperate: boolean;
}): HubBotModelRoute | null {
  const { owner } = input;
  if (!owner || owner.nodeId === input.environmentId) return null;
  if (!input.capabilities.includes(GOAT2_PHONE_CAPABILITY_HUB_BOT_MODEL)) return null;
  if (!input.canWriteSettings || !input.canOperate) return null;
  const { clusterId, nodeId, generation, rosterRevision } = owner;
  // In the order the Pool roster read keys its owner (features/goat-bot expectedOwner), so a refresh after the
  // change reaches the same query.
  return {
    hub: { nodeId, name: nodeId },
    expectedPoolOwner: { clusterId, generation, rosterRevision, nodeId },
  };
}

/**
 * The Hub bot model route for `environmentId` (a paired secondary) and the Hub's own providers, read through that
 * secondary. Null until both are known; a failed read is retried every {@link HUB_BOT_MODEL_RETRY_MS}.
 */
export function useHubBotModel(
  environmentId: EnvironmentId | null,
  owner: HubPoolOwner | null | undefined,
): { readonly route: HubBotModelRoute; readonly providers: ReadonlyArray<ServerProvider> } | null {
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
  if (route === null || read === null || read.key !== key) return null;
  return { route, providers: read.providers };
}

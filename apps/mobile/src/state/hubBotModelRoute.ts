import type { ServerConfig, ServerProvider } from "@goat2/contracts";

// The pure parts of changing a Hub bot's model from a phone paired to a secondary (the hook is hubBotModel.ts).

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
 * The paired host's config with the Hub's providers in place of its own, for the model picker and the model
 * settings sheet: each Hub instance is enabled as the Hub says and keeps the custom models the Hub reports (this
 * host's instance settings describe this host, not the Hub).
 */
export function hubServerConfig(config: ServerConfig, providers: ReadonlyArray<ServerProvider>): ServerConfig {
  const providerInstances = Object.fromEntries(
    providers.map((provider) => [
      provider.instanceId,
      {
        driver: provider.driver,
        enabled: provider.enabled,
        config: {
          customModels: provider.models
            .filter((model) => model.isCustom)
            .map((model) => ({ slug: model.slug, name: model.name })),
        },
      },
    ]),
  );
  return {
    ...config,
    providers: [...providers],
    settings: { ...config.settings, providerInstances } as ServerConfig["settings"],
  };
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

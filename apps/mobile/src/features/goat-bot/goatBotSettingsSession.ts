import type { EnvironmentId, ModelSelection, RuntimeMode } from "@goat2/contracts";

import { groupByProvider, type ModelOption } from "../../lib/modelOptions";
import { resolveProviderOptionDescriptors } from "../../lib/providerOptions";
import type { ExistingThreadSettingsRouteSession } from "../threads/ThreadSettingsSheet";

/**
 * Whose settings sheet this is: one bot chat route showing one conversation (the main bot's when
 * botId is absent). JSON keeps every part apart, so a route's prefix matches only its own owners.
 */
export function goatBotSettingsOwnerId(
  routeKey: string,
  environmentId: string | null,
  threadId: string | null,
  botId: string | null | undefined,
): string {
  return JSON.stringify(["goat-bot", routeKey, environmentId, threadId, botId ?? "main"]);
}

/** Whether a settings session owner is one the given bot chat route presented. */
export function goatBotSettingsOwnedByRoute(ownerId: string, routeKey: string): boolean {
  return ownerId.startsWith(`${JSON.stringify(["goat-bot", routeKey]).slice(0, -1)},`);
}

export function createGoatBotSettingsSession(input: {
  readonly ownerId: string;
  readonly environmentId: EnvironmentId;
  readonly selection: ModelSelection;
  readonly options: ReadonlyArray<ModelOption>;
  readonly runtimeMode: RuntimeMode | null;
  readonly onUpdateRuntimeMode?: ((mode: RuntimeMode) => void) | undefined;
  readonly prompt: string;
  readonly onPromptChange: (prompt: string) => void;
  readonly select: (selection: ModelSelection) => void;
  readonly inheritedModelChoice?: { readonly label: string; readonly selected: boolean; readonly select: () => void } | undefined;
}): ExistingThreadSettingsRouteSession {
  const current = input.options.find((option) => option.selection.instanceId === input.selection.instanceId && option.selection.model === input.selection.model);
  return {
    ownerId: input.ownerId,
    environmentId: input.environmentId,
    projectId: null,
    cwd: null,
    providerInstanceId: input.selection.instanceId,
    providerGroups: groupByProvider(input.options),
    selectedModel: input.selection,
    prompt: input.prompt,
    onPromptChange: input.onPromptChange,
    onSelectModel: (option) => input.select(option.selection),
    inheritedModelChoice: input.inheritedModelChoice,
    optionDescriptors: resolveProviderOptionDescriptors({ capabilities: current?.capabilities, selections: input.selection.options }),
    onUpdateOptionSelections: (options) => input.select({ ...input.selection, options }),
    runtimeMode: input.runtimeMode,
    onUpdateRuntimeMode: input.onUpdateRuntimeMode,
  };
}

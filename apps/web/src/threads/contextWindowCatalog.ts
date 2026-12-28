// GOAT 1 ContextWindowMeter.logic.ts checks the selected provider's advertised commands.
// Context window fallback reads model-descriptor capabilities first, then capabilityManifest; host usage remains authoritative.
import type { ServerProviderEntry } from "../providers/wire.ts";
import type { Selection } from "../providers/ModelChip.tsx";
import { resolveModelShortName } from "@goat2/client/model-short-name";

function positiveFiniteTokens(value: number | null | undefined): number | null {
  return typeof value === "number" && Number.isFinite(value) && value > 0 ? value : null;
}

function catalogModel(selection: Selection, entries: ReadonlyArray<ServerProviderEntry> | null | undefined) {
  const provider = entries?.find((entry) => entry.instanceId === selection.instanceId);
  const models = provider?.probe?.models;
  const model = models?.find((item) => item.slug === selection.model)
    ?? models?.find((item) => item.aliases?.includes(selection.model));
  return { provider, model };
}

export function resolveContextWindowModelDisplayName(
  selection: Selection | null | undefined,
  entries: ReadonlyArray<ServerProviderEntry> | null | undefined,
): string | null {
  if (!selection) return null;
  const { provider, model } = catalogModel(selection, entries);
  return model ? resolveModelShortName(model, provider?.driver) ?? model.name : selection.model;
}

export function resolveContextWindowFallbackMaxTokens(
  selection: Selection | null | undefined,
  entries: ReadonlyArray<ServerProviderEntry> | null | undefined,
): number | null {
  if (!selection) return null;
  const { provider, model } = catalogModel(selection, entries);
  if (!provider) return null;
  const modelTokens = positiveFiniteTokens(model?.capabilities?.contextWindowTokens);
  if (modelTokens !== null) return modelTokens;
  // Only fall back to provider-wide capabilityManifest.maxContextWindowTokens when the model
  // descriptor is absent (unlisted/custom model or single-model catalog), never attributing
  // another model's larger window to a listed model whose own metadata omits a window.
  const listedModels = provider.probe?.models;
  if (model !== undefined && listedModels && listedModels.length > 1) {
    return null;
  }
  return positiveFiniteTokens(provider.capabilityManifest?.maxContextWindowTokens);
}

// Structurally typed so old hosts without the optional contract field fail closed.
export function providerSupportsManualCompaction(
  provider: { readonly probe: unknown } | null | undefined,
): boolean {
  const probe = provider?.probe as { readonly slashCommands?: ReadonlyArray<{ readonly name: string }> | null } | undefined;
  return probe?.slashCommands?.some((command) => command.name === "compact") ?? false;
}

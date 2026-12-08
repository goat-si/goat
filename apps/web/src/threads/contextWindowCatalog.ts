// GOAT 1 ContextWindowMeter.logic.ts checks the selected provider's advertised commands.
// The Neon capacity is an owner-specified GOAT 2 fallback; host usage remains authoritative.
import type { ServerProviderEntry } from "../providers/wire.ts";
import type { Selection } from "../providers/ModelChip.tsx";
import { resolveModelShortName } from "../../../../packages/v1/client-runtime/src/modelShortName.ts";

function catalogModel(selection: Selection, entries: ReadonlyArray<ServerProviderEntry> | null | undefined) {
  const provider = entries?.find((entry) => entry.instanceId === selection.instanceId);
  const model = provider?.probe.models.find((item) => item.slug === selection.model)
    ?? provider?.probe.models.find((item) => item.aliases?.includes(selection.model));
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
  if (provider?.driver !== "antigravity") return null;
  return model?.slug === "gemini-4-neon" ? 950_000 : null;
}

// Structurally typed so old hosts without the optional contract field fail closed.
export function providerSupportsManualCompaction(
  provider: { readonly probe: unknown } | null | undefined,
): boolean {
  const probe = provider?.probe as { readonly slashCommands?: ReadonlyArray<{ readonly name: string }> | null } | undefined;
  return probe?.slashCommands?.some((command) => command.name === "compact") ?? false;
}

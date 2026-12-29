import { resolveModelShortName, stripModelQualifier } from "@goat2/client/model-short-name";
import { resolveProviderInstanceDisplayName } from "@goat2/client/runtime/state/providerInstanceDisplay";
import { resolveFallbackProviderDriver } from "@goat2/client/subagents";
import { ProviderDriverKind, ProviderInstanceId } from "@goat2/contracts";
import type { ProviderInstanceEntry } from "../../providerInstances";

export type ModelEsque = {
  slug: string;
  name: string;
  shortName?: string | undefined;
  subProvider?: string | undefined;
  aliases?: ReadonlyArray<string> | undefined;
  isDefault?: boolean | undefined;
  badge?: "new" | undefined;
  isLegacy?: boolean | undefined;
  isUnavailable?: boolean | undefined;
};

export function getDisplayModelName(
  model: ModelEsque,
  options?: { preferShortName?: boolean },
): string {
  const name = options?.preferShortName && model.shortName ? model.shortName : model.name;
  return stripModelQualifier(name, model.subProvider);
}

export function getTriggerDisplayModelName(
  model: ModelEsque,
  driverKind?: ProviderDriverKind | null,
): string {
  const shortName = resolveModelShortName(model, driverKind);
  return getDisplayModelName({ ...model, shortName }, { preferShortName: true });
}

export type FallbackSidebarProviderEntry = Pick<
  ProviderInstanceEntry,
  | "instanceId"
  | "driverKind"
  | "enabled"
  | "displayName"
  | "accentColor"
  | "acpRegistryAgentId"
  | "acpRegistryIconUrl"
  | "models"
> & { readonly plainMark?: boolean };

/**
 * Resolves a sidebar row's provider entry from the local catalog first, then synthesizes a
 * fallback entry from explicit driver, numbered instance ID (e.g. remote `antigravity-3`),
 * runtime provider name, or model slug so remote numbered accounts always render their brand mark.
 */
export function resolveSidebarProviderEntry<T extends FallbackSidebarProviderEntry>(
  entries: ReadonlyMap<string, T> | null | undefined,
  input: {
    readonly providerInstanceId: string;
    readonly providerName?: string | null | undefined;
    readonly model?: string | null | undefined;
    readonly driver?: string | { readonly acpRegistry: { readonly agentId: string } } | null | undefined;
  },
): { readonly entry: T | FallbackSidebarProviderEntry | null; readonly fromCatalog: boolean } {
  const direct = entries?.get(input.providerInstanceId) ?? null;
  if (direct !== null) {
    return { entry: direct, fromCatalog: true };
  }
  const fallbackDriver = resolveFallbackProviderDriver({
    driver: input.driver,
    providerInstanceId: input.providerInstanceId,
    providerName: input.providerName,
    model: input.model,
  });
  if (fallbackDriver === null) {
    return { entry: null, fromCatalog: false };
  }
  const driverKind = ProviderDriverKind.make(fallbackDriver);
  const trimmedInstanceId = input.providerInstanceId.trim();
  const instanceId = ProviderInstanceId.make(trimmedInstanceId || fallbackDriver);
  const trimmedProviderName = input.providerName?.trim();
  const displayName = resolveProviderInstanceDisplayName({
    instanceId,
    driver: driverKind,
    ...(trimmedProviderName ? { displayName: trimmedProviderName } : {}),
  });
  return {
    entry: {
      instanceId,
      driverKind,
      enabled: true,
      displayName,
      models: [],
    },
    fromCatalog: false,
  };
}

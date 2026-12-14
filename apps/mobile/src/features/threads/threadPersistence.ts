import {
  persistenceEnabled,
  supportsPersistence,
  withPersistence,
} from "@goat2/client/persistence";
import type { ModelSelection, ProviderOptionDescriptor, ServerProvider } from "@goat2/contracts";

export interface PersistenceToggle {
  readonly enabled: boolean;
  readonly disabled: boolean;
  readonly toggle: () => void;
}

export function persistenceCatalogReady(provider: ServerProvider | null | undefined): boolean {
  return (
    !!provider?.installed &&
    provider.status === "ready" &&
    provider.auth.status === "authenticated" &&
    provider.availability !== "unavailable" &&
    !provider.awaitingFirstCheck &&
    !provider.modelsRetained &&
    (!provider.catalogDigest || provider.catalogDigest === provider.loadedCatalogDigest)
  );
}

export function persistenceToggle(
  selection: ModelSelection | null,
  descriptors: ReadonlyArray<ProviderOptionDescriptor>,
  disabled: boolean,
  apply: (selection: ModelSelection) => void,
): PersistenceToggle | undefined {
  const enabled = persistenceEnabled(selection);
  if (!selection || !supportsPersistence(descriptors)) return undefined;
  return {
    enabled,
    disabled,
    toggle: () => {
      if (!disabled) apply(withPersistence(selection, descriptors, !enabled));
    },
  };
}

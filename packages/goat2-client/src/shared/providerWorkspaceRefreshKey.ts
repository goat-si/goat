// The key a provider's workspace snapshot refreshes on (GOAT 1 packages/client-runtime/src/providerWorkspaceRefreshKey.ts
// @916b5ccc1b2, moved here by Part 13 P13-3): it changes when the catalog digest, the install state, the version, the
// installed version or the workspace rescan time changes. The web and the phone (through client-runtime) share it.

/** The ServerProvider fields (@goat2/contracts server.ts) the key reads, with their contract types. */
export interface ProviderCatalogSource {
  readonly catalogDigest?: string;
  readonly installed: boolean;
  readonly version: string | null;
  readonly installedVersion?: string | null;
  readonly workspaceRescannedAt?: string;
}

export function providerWorkspaceRefreshKey(
  provider: ProviderCatalogSource | undefined,
  reply?: ProviderCatalogSource,
): string | undefined {
  if (provider === undefined) return undefined;
  const { installed, version, installedVersion } = reply ?? provider;
  return JSON.stringify({
    catalogDigest: reply?.catalogDigest ?? provider.catalogDigest,
    installed,
    version,
    installedVersion,
    workspaceRescannedAt: provider.workspaceRescannedAt,
  });
}

import type { ServerProvider } from "@goat2/contracts";

type CatalogSource = Pick<
  ServerProvider,
  "catalogDigest" | "installed" | "version" | "installedVersion" | "workspaceRescannedAt"
>;

export function providerWorkspaceRefreshKey(
  provider: CatalogSource | undefined,
  reply?: CatalogSource,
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

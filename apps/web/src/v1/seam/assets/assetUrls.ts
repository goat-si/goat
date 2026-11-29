// Seam (lane F): replaces v1 apps/web/src/assets/assetUrls.ts @916b5cc. v1 mints asset URLs from the environment's asset server.
// useAssetUrlState / useAssetUrls still report Failure / null (the lifted rows draw their own fallbacks: app icon tile, no
// image); useAssetUrlRefresh (P3-R) mints a timeline thread's kept file through the host's create_asset_url.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { AssetResource, EnvironmentId } from "@goat/contracts";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import { mintThreadAssetUrl } from "../goat2/timeline/assetUrl.ts";
import { useTimelineThreadId } from "../goat2/timeline/threadContext.ts";

export type AssetUrlState = (
  | { readonly _tag: "Loading" }
  | { readonly _tag: "Failure"; readonly reason?: "missing-file-access" }
  | {
      readonly _tag: "Success";
      readonly url: string;
      readonly expiresAt: number;
      readonly sourcePath?: string;
      readonly fileRevision?: string;
    }
) & { readonly waiting?: boolean };

const UNAVAILABLE: AssetUrlState = { _tag: "Failure" };

export function useAssetUrlState(
  _environmentId: EnvironmentId | null,
  _resource: AssetResource | null,
  _revision?: string | null,
): AssetUrlState {
  return UNAVAILABLE;
}

export function useAssetUrls(
  _environmentId: EnvironmentId,
  resources: ReadonlyArray<AssetResource>,
): ReadonlyArray<string | null> {
  return resources.map(() => null);
}

/** P3-R: a fresh URL for a timeline thread's kept file (v1 useAssetUrlRefresh :54-70, over GOAT 2's create_asset_url);
 * null when there is no host, thread or attachment. */
export function useAssetUrlRefresh(
  environmentId: EnvironmentId | null,
  resource: AssetResource | null,
): () => Promise<string | null> {
  const client = useOptionalHostClient();
  const threadId = useTimelineThreadId();
  return async () => {
    if (environmentId === null || resource?._tag !== "attachment" || client === null || threadId === null) return null;
    return (await mintThreadAssetUrl(client, threadId, resource.attachmentId))?.url ?? null;
  };
}

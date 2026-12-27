// GOAT 2 project logo (owner 2026-12-11: "if the repo has a logo, show it; otherwise a plain folder"). A project row shows
// its repository's own logo: the project's faviconPath when set, else the first standard logo file findProjectLogoPath
// finds through workspace_list_entries. The host mints it with workspace_asset_url, whose rules keep the path inside the
// workspace and out of its secrets and serve SVG under a locked CSP; the bytes are read here at most
// PROJECT_LOGO_MAX_BYTES and shown from a blob: URL in an <img>, never inlined as markup. No logo, a refusal, a bigger
// file or a non-image answer is null, and the row draws its neutral folder icon.
import { findProjectLogoPath, PROJECT_LOGO_MAX_BYTES, type ProjectLogoEntry } from "@goat2/client/project-favicon";
import { resolveSafeWorkspaceRelativePath } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import type { MintedAssetUrl } from "../timeline/assetUrl.ts";

/** A logo blob URL outlives the host's short asset token, so the cache keeps it this long before asking again. */
export const PROJECT_LOGO_URL_LIFETIME_MS = 6 * 60 * 60_000;

/** Reads an image response of at most maxBytes; null for a refusal, a non-image or anything bigger. */
export async function readBoundedImage(
  url: string,
  maxBytes: number = PROJECT_LOGO_MAX_BYTES,
  fetchImpl: typeof fetch = fetch,
): Promise<Blob | null> {
  let response: Response;
  try {
    response = await fetchImpl(url);
  } catch {
    return null;
  }
  const type = response.headers.get("content-type")?.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  const declared = Number(response.headers.get("content-length"));
  if (!response.ok || !type.startsWith("image/") || declared > maxBytes) {
    await response.body?.cancel().catch(() => {});
    return null;
  }
  if (!response.body) {
    const blob = await response.blob();
    return blob.size <= maxBytes ? new Blob([blob], { type }) : null;
  }
  const reader = response.body.getReader();
  const chunks: Uint8Array<ArrayBuffer>[] = [];
  let total = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > maxBytes) return null;
      chunks.push(value as Uint8Array<ArrayBuffer>);
    }
  } catch {
    return null;
  } finally {
    reader.cancel().catch(() => {});
  }
  return new Blob(chunks, { type });
}

// One blob URL per logo resource (workspace root and the project's faviconPath, as the asset cache keys it); a new
// read of the same resource replaces and revokes the old one, so another resource's live URL is never revoked.
const objectUrlByResource = new Map<string, string>();

/** Mints and reads one project's logo; mintPath mints a workspace-relative path the way the Files viewer does. */
export async function mintProjectLogoUrl(
  client: Pick<HostClient, "workspaceListEntries">,
  cwd: string,
  faviconPath: string | null,
  mintPath: (relativePath: string) => Promise<MintedAssetUrl | null>,
  fetchImpl: typeof fetch = fetch,
): Promise<MintedAssetUrl | null> {
  const own = faviconPath ? resolveSafeWorkspaceRelativePath(faviconPath, cwd) : null;
  const relativePath =
    own ??
    (await findProjectLogoPath(async (directoryPath) => {
      const answer = await client.workspaceListEntries(cwd, directoryPath).catch(() => null);
      const entries = answer?.ok ? (answer.value as { workspaceListing?: { entries?: unknown } } | undefined)?.workspaceListing?.entries : null;
      return Array.isArray(entries) ? (entries as ReadonlyArray<ProjectLogoEntry>) : null;
    }));
  if (relativePath === null) return null;
  const minted = await mintPath(relativePath);
  if (minted === null) return null;
  if (/^data:image\//iu.test(minted.url)) {
    // An inline image the URL sanitizer already accepted (no SVG data: URLs): bounded by its own length, no fetch (the
    // page's connect-src does not allow data:).
    const payload = minted.url.slice(minted.url.indexOf(",") + 1);
    return Math.floor((payload.length * 3) / 4) <= PROJECT_LOGO_MAX_BYTES
      ? { url: minted.url, expiresAt: Date.now() + PROJECT_LOGO_URL_LIFETIME_MS, sourcePath: relativePath }
      : null;
  }
  const blob = await readBoundedImage(minted.url, PROJECT_LOGO_MAX_BYTES, fetchImpl);
  if (blob === null) return null;
  const url = URL.createObjectURL(blob);
  const resourceKey = JSON.stringify([cwd, faviconPath]);
  const previous = objectUrlByResource.get(resourceKey);
  objectUrlByResource.set(resourceKey, url);
  if (previous !== undefined) URL.revokeObjectURL(previous);
  return { url, expiresAt: Date.now() + PROJECT_LOGO_URL_LIFETIME_MS, sourcePath: relativePath };
}

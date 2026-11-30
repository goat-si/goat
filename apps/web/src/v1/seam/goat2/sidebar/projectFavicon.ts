// GOAT 2 seam (lane F, owner 2026-11-30: thread rows show the project's real favicon, not initials). v1 found a project's
// favicon on its server (apps/server/src/project/ProjectFaviconResolver.ts @916b5ccc1b2 :380-422: the project's own
// faviconPath, then the project file's iconPath (GoatProjectFileLoader.ts: goat.json, else the legacy t3.json), then
// FAVICON_CANDIDATES :42-66 in order, then FALLBACK_FAVICON_CANDIDATES :69) and served it as an asset URL (AssetAccess.ts
// "project-favicon"). GOAT 2's host has no favicon resolver yet, so the web walks the same steps through the host's file
// reads (workspace_read_file) and its one asset service (workspace_asset_url, which refuses a missing file), one project
// at a time, and caches the answer. Differences: the icons index.html / root routes declare (:354) are not read, and the
// two .icns candidates are skipped (Chromium cannot draw them; v1's server converted them). A host resolver can replace
// this module.
import { useEffect, useSyncExternalStore } from "react";
import type { HostClient } from "../../../../host/client.ts";
import { mintWorkspaceAssetUrl } from "../timeline/assetUrl.ts";

// ProjectFaviconResolver.ts:42-66 without the .icns entries, then :69.
export const PROJECT_FAVICON_CANDIDATES: readonly string[] = [
  "favicon.svg",
  "favicon.ico",
  "favicon.png",
  "public/favicon.svg",
  "public/favicon.ico",
  "public/favicon.png",
  "app/favicon.ico",
  "app/favicon.png",
  "app/icon.svg",
  "app/icon.png",
  "app/icon.ico",
  "src/favicon.ico",
  "src/favicon.svg",
  "src/app/favicon.ico",
  "src/app/icon.svg",
  "src/app/icon.png",
  "assets/icon.svg",
  "assets/icon.png",
  "assets/logo.svg",
  "assets/logo.png",
  ".idea/icon.svg",
  "web/favicon.png",
];

const MIN_LIFE_MS = 60_000;
const MISS_RETRY_MS = 10 * 60_000;

type Entry =
  | { readonly kind: "pending"; readonly url: string | null }
  | { readonly kind: "found"; readonly url: string; readonly expiresAt: number }
  | { readonly kind: "missing"; readonly checkedAt: number };

const entries = new Map<string, Entry>();
const listeners = new Set<() => void>();
let queue: Promise<void> = Promise.resolve();

function notify(): void {
  for (const listener of listeners) listener();
}

function keyOf(workspaceRoot: string, faviconPath: string | null | undefined): string {
  return JSON.stringify([workspaceRoot, faviconPath || null]);
}

function stale(entry: Entry | undefined, now: number): boolean {
  if (entry === undefined) return true;
  if (entry.kind === "found") return entry.expiresAt - MIN_LIFE_MS <= now;
  if (entry.kind === "missing") return now - entry.checkedAt >= MISS_RETRY_MS;
  return false;
}

/** GoatProjectFileLoader.ts: the project file's iconPath, from goat.json, or t3.json when there is no goat.json. */
async function projectFileIconPath(client: Pick<HostClient, "command">, workspaceRoot: string): Promise<string | null> {
  for (const relativePath of ["goat.json", "t3.json"]) {
    const result = await client.command({ type: "workspace_read_file", cwd: workspaceRoot, relativePath, allowMissing: true });
    if (!result.ok) return null;
    const file = (result.value as { workspaceFile?: { exists?: boolean; contents?: string } } | undefined)?.workspaceFile;
    if (file?.exists === false) continue;
    try {
      const parsed: unknown = JSON.parse(file?.contents ?? "");
      const iconPath = typeof parsed === "object" && parsed !== null ? (parsed as { iconPath?: unknown }).iconPath : undefined;
      return typeof iconPath === "string" && iconPath.trim() ? iconPath.trim() : null;
    } catch {
      return null;
    }
  }
  return null;
}

/** The first candidate the host serves, in v1's order: the project's own faviconPath first. */
export async function findProjectFavicon(
  client: Pick<HostClient, "command">,
  workspaceRoot: string,
  faviconPath: string | null | undefined,
): Promise<{ readonly url: string; readonly expiresAt: number } | null> {
  const iconPath = await projectFileIconPath(client, workspaceRoot);
  const candidates = [...(faviconPath ? [faviconPath] : []), ...(iconPath ? [iconPath] : []), ...PROJECT_FAVICON_CANDIDATES];
  for (const candidate of candidates) {
    const minted = await mintWorkspaceAssetUrl(client as HostClient, workspaceRoot, candidate);
    if (minted !== null) return { url: minted.url, expiresAt: minted.expiresAt };
  }
  return null;
}

function resolve(client: HostClient, workspaceRoot: string, faviconPath: string | null | undefined): void {
  const key = keyOf(workspaceRoot, faviconPath);
  const previous = entries.get(key);
  if (!stale(previous, Date.now())) return;
  // A renewing URL keeps showing the old one until the new one is minted.
  entries.set(key, { kind: "pending", url: previous?.kind === "found" ? previous.url : null });
  // One project at a time, so a sidebar of many projects never floods the host.
  queue = queue.then(async () => {
    let found: { readonly url: string; readonly expiresAt: number } | null = null;
    try {
      found = await findProjectFavicon(client, workspaceRoot, faviconPath);
    } catch {
      found = null;
    }
    entries.set(key, found ? { kind: "found", ...found } : { kind: "missing", checkedAt: Date.now() });
    notify();
  });
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** The project's favicon URL, or null while unknown or when it has none (the caller draws v1's fallback). */
export function useProjectFaviconUrl(
  client: HostClient | null,
  workspaceRoot: string | null | undefined,
  faviconPath: string | null | undefined,
): string | null {
  const key = workspaceRoot ? keyOf(workspaceRoot, faviconPath) : null;
  const entry = useSyncExternalStore(subscribe, () => (key === null ? undefined : entries.get(key)));
  useEffect(() => {
    if (client !== null && workspaceRoot) resolve(client, workspaceRoot, faviconPath);
  }, [client, workspaceRoot, faviconPath, entry]);
  return entry?.kind === "found" || entry?.kind === "pending" ? entry.url : null;
}

/** Tests only. */
export function resetProjectFavicons(): void {
  entries.clear();
  queue = Promise.resolve();
}

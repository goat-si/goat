import { trimEndChars } from "./linearText.ts";
import { WORKSPACE_IMAGE_PREVIEW_EXTENSIONS } from "./mediaPreview.ts";

declare const URL: new (input: string, base?: string) => { pathname: string };

export const PROJECT_FAVICON_FALLBACK_MARKER = "project-favicon-missing";

// Favicons render in every client's <img>, and Chromium cannot decode HEIC/HEIF.
export const PROJECT_FAVICON_EXTENSIONS = [
  ...WORKSPACE_IMAGE_PREVIEW_EXTENSIONS.filter(
    (extension) => extension !== ".heic" && extension !== ".heif",
  ),
  ".icns",
] as const;

export function getProjectFaviconResourceKey(
  environmentId: string,
  workspaceRoot: string,
  faviconPath?: string | null,
) {
  return JSON.stringify([environmentId, workspaceRoot, faviconPath || null]);
}

export function getProjectFaviconCacheKey(
  environmentId: string,
  workspaceRoot: string,
  url: string,
) {
  let revision = url;

  try {
    const pathname = new URL(url, "https://goat.invalid").pathname;
    revision = pathname.slice(pathname.lastIndexOf("/") + 1);
  } catch {}

  return JSON.stringify([environmentId, workspaceRoot, revision]);
}

export function isProjectFaviconFallbackUrl(url: string | null | undefined): boolean {
  if (!url) return false;

  try {
    const pathname = new URL(url, "https://goat.invalid").pathname;
    return pathname.slice(pathname.lastIndexOf("/") + 1) === PROJECT_FAVICON_FALLBACK_MARKER;
  } catch {
    return false;
  }
}

/** Largest repository logo a client shows (GOAT 2 project logo, owner 2026-12-11); bigger files fall back to the folder. */
export const PROJECT_LOGO_MAX_BYTES = 512 * 1024;
/** At most this many `apps/*` packages are checked for `apps/<name>/public/favicon.*`. */
export const PROJECT_LOGO_MAX_APPS = 8;

const ROOT_LOGO_FILES = ["favicon.svg", "favicon.png", "favicon.ico", "logo.svg", "logo.png", "icon.svg", "icon.png"] as const;
const PUBLIC_LOGO_FILES = ["favicon.svg", "favicon.png", "favicon.ico", "logo.svg", "logo.png", "icon.svg", "icon.png"] as const;
const APP_PUBLIC_LOGO_FILES = ["favicon.svg", "favicon.png", "favicon.ico"] as const;
const ASSETS_LOGO_FILES = ["icon.svg", "icon.png", "icon.ico", "logo.svg", "logo.png", "favicon.svg", "favicon.png", "favicon.ico"] as const;

/** One child of a listed workspace folder, as `workspace_list_entries` returns it (path relative to the root). */
export interface ProjectLogoEntry {
  readonly path: string;
  readonly kind: string;
}

/** Lists one workspace folder (`""` is the root); null when the folder is missing or cannot be read. */
export type ListProjectLogoFolder = (directoryPath: string) => Promise<ReadonlyArray<ProjectLogoEntry> | null>;

function baseName(path: string): string {
  const trimmed = trimEndChars(path, "/");
  return trimmed.slice(trimmed.lastIndexOf("/") + 1);
}

function pickFile(entries: ReadonlyArray<ProjectLogoEntry>, names: ReadonlyArray<string>): string | null {
  const files = new Map<string, string>();
  for (const entry of entries) {
    if (entry.kind !== "file") continue;
    const name = baseName(entry.path).toLowerCase();
    if (!files.has(name)) files.set(name, entry.path);
  }
  for (const name of names) {
    const path = files.get(name);
    if (path !== undefined) return path;
  }
  return null;
}

function directoryNames(entries: ReadonlyArray<ProjectLogoEntry>): Map<string, string> {
  const dirs = new Map<string, string>();
  for (const entry of entries) {
    if (entry.kind === "directory") dirs.set(baseName(entry.path).toLowerCase(), entry.path);
  }
  return dirs;
}

/**
 * The repository logo of a workspace, best first: `favicon.svg|png|ico`, `logo.*` or `icon.*` at the root, then
 * `public/`, then `apps/<name>/public/favicon.*` (the first PROJECT_LOGO_MAX_APPS packages by name), then `assets/`.
 * Only folders the root listing shows are listed, so a plain repository costs one listing and a monorepo at most
 * 3 + PROJECT_LOGO_MAX_APPS. The host's listing and asset rules keep every path inside the workspace.
 */
export async function findProjectLogoPath(list: ListProjectLogoFolder): Promise<string | null> {
  const root = await list("");
  if (root === null) return null;
  const atRoot = pickFile(root, ROOT_LOGO_FILES);
  if (atRoot !== null) return atRoot;
  const dirs = directoryNames(root);
  const publicDir = dirs.get("public");
  if (publicDir !== undefined) {
    const found = pickFile((await list(publicDir)) ?? [], PUBLIC_LOGO_FILES);
    if (found !== null) return found;
  }
  const appsDir = dirs.get("apps");
  if (appsDir !== undefined) {
    const apps = [...directoryNames((await list(appsDir)) ?? []).values()].sort().slice(0, PROJECT_LOGO_MAX_APPS);
    for (const app of apps) {
      const found = pickFile((await list(`${app}/public`)) ?? [], APP_PUBLIC_LOGO_FILES);
      if (found !== null) return found;
    }
  }
  const assetsDir = dirs.get("assets");
  if (assetsDir !== undefined) {
    const found = pickFile((await list(assetsDir)) ?? [], ASSETS_LOGO_FILES);
    if (found !== null) return found;
  }
  return null;
}

import { useSyncExternalStore } from "react";
import { isAbsoluteWorkspacePath, stripWorkspaceDirectoryPrefix } from "./fileReadError";

/** True when `path` is an absolute POSIX/Windows/UNC path or a `~`-prefixed home path. */
export function isHostFilePath(path: string): boolean {
  return (
    isAbsoluteWorkspacePath(path) ||
    path === "~" ||
    path.startsWith("~/") ||
    path.startsWith("~\\")
  );
}

const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
const WINDOWS_DRIVE_ROOT_RE = /^[A-Za-z]:[\\/]*$/;
const WINDOWS_DRIVE_PREFIX_RE = /^[A-Za-z]:[\\/]/;
const UNC_SERVER_ONLY_RE = /^\\\\[^\\/]+[\\/]*$/;
const UNC_SHARE_ROOT_RE = /^\\\\[^\\/]+\\[^\\/]+[\\/]*$/;

const MAX_THREAD_ROOT_OVERRIDES = 128;
const MAX_RECENT_BROWSE_ROOTS = 6;
const RECENT_ROOTS_STORAGE_PREFIX = "goat2:files-recent-roots:";

/**
 * True when any path segment is `..` (or, for Windows-style paths, a dot/space/ADS parent-dir
 * variant such as `.. `, `...`, `. .`, `..:$DATA`).
 */
export function hasParentDirSegment(raw: string): boolean {
  const isWindowsStyle = raw.includes("\\") || /^[A-Za-z]:/.test(raw);
  return raw.split(/[\\/]/).some((segment) => {
    if (segment === "..") return true;
    if (!isWindowsStyle) return false;
    const base = segment.split(":")[0] ?? segment;
    return (
      base.length > 0 &&
      /^[. ]+$/.test(base) &&
      (base.match(/\./g)?.length ?? 0) >= 2
    );
  });
}

function collapseDotSegments(segments: readonly string[]): string[] {
  return segments.filter((segment) => segment.length > 0 && segment !== ".");
}

/**
 * Normalizes a user-supplied absolute or `~/` browse root path, rejecting empty values,
 * relative paths, control characters, parent-dir (`..`) traversal segments, and bare UNC servers,
 * and collapsing redundant `.` segments.
 */
export function normalizeBrowseRootPath(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed.length === 0 || CONTROL_CHAR_RE.test(trimmed)) return null;
  if (hasParentDirSegment(trimmed)) return null;
  if (UNC_SERVER_ONLY_RE.test(trimmed)) return null;

  if (trimmed === "~" || trimmed === "~/" || trimmed === "~\\") {
    return "~";
  }
  if (trimmed.startsWith("~/") || trimmed.startsWith("~\\")) {
    const parts = collapseDotSegments(trimmed.slice(2).split(/[\\/]/));
    return parts.length === 0 ? "~" : `~/${parts.join("/")}`;
  }
  if (WINDOWS_DRIVE_ROOT_RE.test(trimmed)) {
    const drive = trimmed.slice(0, 1).toUpperCase();
    const sep = trimmed.includes("/") && !trimmed.includes("\\") ? "/" : "\\";
    return `${drive}:${sep}`;
  }
  if (WINDOWS_DRIVE_PREFIX_RE.test(trimmed)) {
    const drive = trimmed.slice(0, 1).toUpperCase();
    const sep = trimmed.includes("\\") ? "\\" : "/";
    const parts = collapseDotSegments(trimmed.slice(2).split(/[\\/]/));
    return parts.length === 0 ? `${drive}:${sep}` : `${drive}:${sep}${parts.join(sep)}`;
  }
  if (trimmed.startsWith("\\\\")) {
    const parts = collapseDotSegments(trimmed.slice(2).split(/[\\/]/));
    if (parts.length < 2) return null;
    return `\\\\${parts.join("\\")}`;
  }
  if (trimmed.startsWith("/")) {
    if (trimmed.startsWith("//")) return null;
    const parts = collapseDotSegments(trimmed.slice(1).split("/"));
    return parts.length === 0 ? "/" : `/${parts.join("/")}`;
  }
  return null;
}

function comparablePath(raw: string): { readonly value: string; readonly caseInsensitive: boolean } {
  const normalized = normalizeBrowseRootPath(raw) ?? raw.trim();
  const slashes = normalized.replaceAll("\\", "/");
  if (/^[A-Za-z]:\/+$/.test(slashes)) {
    return { value: `${slashes.slice(0, 1).toLowerCase()}:/`, caseInsensitive: true };
  }
  if (/^[A-Za-z]:\//.test(slashes)) {
    return { value: slashes.replace(/\/+$/, "").toLowerCase(), caseInsensitive: true };
  }
  if (slashes.startsWith("//")) {
    return { value: slashes.replace(/\/+$/, "").toLowerCase(), caseInsensitive: true };
  }
  if (slashes === "/" || slashes === "~") {
    return { value: slashes, caseInsensitive: false };
  }
  return { value: slashes.replace(/\/+$/, ""), caseInsensitive: false };
}

/** True when two browse roots refer to the same folder path. */
export function browsePathsEqual(a: string, b: string): boolean {
  const left = comparablePath(a);
  const right = comparablePath(b);
  return left.value === right.value;
}

/**
 * Returns the immediate parent directory of `path`, or `null` when already at a root
 * (`/`, `~`, `C:\`, `\\server\share`) or when the path is invalid.
 */
export function parentDirectoryOf(path: string): string | null {
  const normalized = normalizeBrowseRootPath(path);
  if (normalized === null || normalized === "/" || normalized === "~") return null;
  if (WINDOWS_DRIVE_ROOT_RE.test(normalized) || UNC_SHARE_ROOT_RE.test(normalized)) {
    return null;
  }
  if (normalized.startsWith("~/")) {
    const cut = normalized.lastIndexOf("/");
    return cut <= 1 ? "~" : normalized.slice(0, cut);
  }
  if (normalized.startsWith("\\\\")) {
    const parts = normalized.slice(2).split("\\").filter(Boolean);
    if (parts.length <= 2) return null;
    return `\\\\${parts.slice(0, -1).join("\\")}`;
  }
  if (WINDOWS_DRIVE_PREFIX_RE.test(normalized)) {
    const sep = normalized.includes("\\") ? "\\" : "/";
    const cut = normalized.lastIndexOf(sep);
    if (cut <= 2) return `${normalized.slice(0, 2)}${sep}`;
    return normalized.slice(0, cut);
  }
  if (normalized.startsWith("/")) {
    const cut = normalized.lastIndexOf("/");
    return cut <= 0 ? "/" : normalized.slice(0, cut);
  }
  return null;
}

/** Short human label for a folder root (basename, or root symbol like `/` / `~` / `C:\`). */
export function folderDisplayName(path: string): string {
  const normalized = normalizeBrowseRootPath(path) ?? path.trim();
  if (
    normalized === "/" ||
    normalized === "~" ||
    WINDOWS_DRIVE_ROOT_RE.test(normalized) ||
    UNC_SHARE_ROOT_RE.test(normalized)
  ) {
    return normalized;
  }
  return normalized.split(/[\\/]/).findLast(Boolean) ?? normalized;
}

/**
 * If `targetRoot` equals `workspaceRoot`, returns `""`.
 * If `targetRoot` is strictly inside `workspaceRoot`, returns its slash-joined relative subdir.
 * Otherwise returns `null` (external browse root).
 */
export function relativeSubdirWithinWorkspace(
  workspaceRoot: string,
  targetRoot: string,
): string | null {
  const ws = comparablePath(workspaceRoot);
  const target = comparablePath(targetRoot);
  if (ws.value === target.value) return "";
  const prefix = ws.value.endsWith("/") ? ws.value : `${ws.value}/`;
  if (!target.value.startsWith(prefix)) return null;

  // Recover original casing from normalized targetRoot after stripping the prefix length.
  const normTarget = (normalizeBrowseRootPath(targetRoot) ?? targetRoot.trim())
    .replaceAll("\\", "/")
    .replace(/\/+$/, "");
  const normWs = (normalizeBrowseRootPath(workspaceRoot) ?? workspaceRoot.trim())
    .replaceAll("\\", "/")
    .replace(/\/+$/, "");
  const rawPrefix = normWs.endsWith("/") ? normWs : `${normWs}/`;
  const relative = normTarget.slice(rawPrefix.length).replace(/^\/+/, "");
  if (!relative || hasParentDirSegment(relative)) return null;
  return relative;
}

/**
 * Converts a selected file path into the tree-relative path expected by `FileBrowserPanel`,
 * or `null` when the selected file lies outside `activeRoot`.
 */
export function stripSelectedPathForRoot(
  selectedPath: string | null,
  activeRoot: string,
  subRel: string | null,
): string | null {
  if (!selectedPath) return null;
  if (subRel === "") {
    return !isHostFilePath(selectedPath) ? selectedPath : null;
  }
  if (subRel !== null) {
    if (!isHostFilePath(selectedPath)) {
      const normalized = selectedPath.replaceAll("\\", "/");
      const prefix = `${subRel}/`;
      return normalized.startsWith(prefix) ? normalized.slice(prefix.length) : null;
    }
    const stripped = stripWorkspaceDirectoryPrefix(selectedPath, activeRoot);
    return stripped !== selectedPath && stripped.length > 0 ? stripped : null;
  }
  // External root: `selectedPath` is an absolute or `~/` host path.
  const stripped = stripWorkspaceDirectoryPrefix(selectedPath, activeRoot);
  return stripped !== selectedPath && stripped.length > 0 ? stripped : null;
}

/**
 * True when `filePath` (either workspace-relative or absolute/`~/`) lies inside `activeRoot`.
 * Used to avoid discarding the user's custom root when opening a link already inside it.
 */
export function isPathInsideBrowseRoot(
  filePath: string,
  activeRoot: string,
  subRel: string | null,
): boolean {
  return stripSelectedPathForRoot(filePath, activeRoot, subRel) !== null;
}

/** Formats the active file path for the viewer header relative to `activeRoot` when inside it. */
export function displaySelectedPathForRoot(
  selectedPath: string,
  activeRoot: string,
  subRel: string | null,
): string {
  return stripSelectedPathForRoot(selectedPath, activeRoot, subRel) ?? selectedPath;
}

/** Safely joins a relative path under an in-workspace subdir, rejecting any `..` escape. */
export function joinSubdirRelativePath(subRel: string, childPath: string): string | null {
  const cleanChild = childPath.replace(/^[/\\]+/, "").replace(/[/\\]+$/, "");
  if (!cleanChild || hasParentDirSegment(cleanChild) || CONTROL_CHAR_RE.test(cleanChild)) {
    return null;
  }
  if (!subRel) return cleanChild;
  if (hasParentDirSegment(subRel) || CONTROL_CHAR_RE.test(subRel)) return null;
  return `${subRel.replace(/\/+$/, "")}/${cleanChild}`;
}

/** Machine scope key keeping local and remote browse histories strictly separated. */
export function browseMachineKey(remoteNodeId: string | null | undefined): string {
  return remoteNodeId ? `remote:${remoteNodeId}` : "local";
}

// ---------------------------------------------------------------------------
// Per-thread browse root override store (React Compiler safe via useSyncExternalStore)

const threadRootOverrides = new Map<string, string>();
const overrideListeners = new Set<() => void>();

function emitOverridesChanged(): void {
  for (const listener of [...overrideListeners]) listener();
}

function subscribeOverrides(listener: () => void): () => void {
  overrideListeners.add(listener);
  return () => {
    overrideListeners.delete(listener);
  };
}

export function setFilesBrowseRoot(scopeKey: string, root: string | null): void {
  const next = root === null ? null : normalizeBrowseRootPath(root);
  const current = threadRootOverrides.get(scopeKey) ?? null;
  if (next === null) {
    if (current === null) return;
    threadRootOverrides.delete(scopeKey);
    emitOverridesChanged();
    return;
  }
  if (current !== null && browsePathsEqual(current, next)) {
    if (current === next) return;
  }
  // Refresh insertion order for bounded LRU eviction.
  threadRootOverrides.delete(scopeKey);
  threadRootOverrides.set(scopeKey, next);
  while (threadRootOverrides.size > MAX_THREAD_ROOT_OVERRIDES) {
    const oldest = threadRootOverrides.keys().next().value;
    if (oldest === undefined) break;
    threadRootOverrides.delete(oldest);
  }
  emitOverridesChanged();
}

export function useFilesBrowseRoot(scopeKey: string): string | null {
  return useSyncExternalStore(
    subscribeOverrides,
    () => threadRootOverrides.get(scopeKey) ?? null,
    () => null,
  );
}

// ---------------------------------------------------------------------------
// Per-machine recent custom folders (persisted in localStorage, isolated by machineKey)

export function readRecentBrowseRoots(machineKey: string): readonly string[] {
  try {
    const raw = localStorage.getItem(`${RECENT_ROOTS_STORAGE_PREFIX}${machineKey}`);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const valid: string[] = [];
    for (const item of parsed) {
      if (typeof item !== "string") continue;
      const normalized = normalizeBrowseRootPath(item);
      if (normalized && !valid.some((existing) => browsePathsEqual(existing, normalized))) {
        valid.push(normalized);
      }
      if (valid.length >= MAX_RECENT_BROWSE_ROOTS) break;
    }
    return valid;
  } catch {
    return [];
  }
}

export function recordRecentBrowseRoot(machineKey: string, root: string): readonly string[] {
  const normalized = normalizeBrowseRootPath(root);
  if (!normalized) return readRecentBrowseRoots(machineKey);
  const existing = readRecentBrowseRoots(machineKey).filter(
    (entry) => !browsePathsEqual(entry, normalized),
  );
  const next = [normalized, ...existing].slice(0, MAX_RECENT_BROWSE_ROOTS);
  try {
    localStorage.setItem(`${RECENT_ROOTS_STORAGE_PREFIX}${machineKey}`, JSON.stringify(next));
  } catch {
    // Storage full or blocked: skip persistence without failing the switch.
  }
  return next;
}

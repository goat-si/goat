import { useSyncExternalStore } from "react";
import { isAbsolutePath, normalizeProjectPathForComparison } from "@goat2/shared/path";

export { isAbsolutePath };

/** The order is significant. The first folder is the primary checkout. */
export interface FolderWorkspace {
  readonly id: string;
  readonly name: string;
  readonly folders: readonly string[];
}

const PREFIX = "goat2:folder-workspace:v1:";
const EMPTY: readonly FolderWorkspace[] = [];
let cached: readonly FolderWorkspace[] | null = null;
const subscribers = new Set<() => void>();

/** POSIX names ending in whitespace are distinct even on case-insensitive desktop volumes. */
export function workspaceFolderKey(path: string): string {
  return path.startsWith("/") ? path.replace(/\/+$/, "") || "/" : normalizeProjectPathForComparison(path);
}

export function uniqueWorkspaceFolders(paths: readonly string[]): string[] {
  const seen = new Set<string>();
  return paths.filter((path) => {
    const key = workspaceFolderKey(path);
    if (!isAbsolutePath(path) || seen.has(key)) return false;
    seen.add(key);
    return true;
  });
}

export function isFolderWorkspace(input: unknown): input is FolderWorkspace {
  if (typeof input !== "object" || input === null) return false;
  const { id, name, folders } = input as Partial<FolderWorkspace>;
  return typeof id === "string" && id.length > 0 && typeof name === "string" && name.trim().length > 0 &&
    Array.isArray(folders) && folders.length > 0 && folders.every((path) => typeof path === "string" && isAbsolutePath(path)) &&
    uniqueWorkspaceFolders(folders).length === folders.length;
}

export function readFolderWorkspace(id: string): FolderWorkspace | null {
  try {
    const record: unknown = JSON.parse(localStorage.getItem(PREFIX + id) ?? "null");
    return isFolderWorkspace(record) && record.id === id ? record : null;
  } catch { return null; }
}

function listWorkspaces(): readonly FolderWorkspace[] {
  if (cached) return cached;
  const rows: FolderWorkspace[] = [];
  try {
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i);
      if (!key?.startsWith(PREFIX)) continue;
      const row = readFolderWorkspace(key.slice(PREFIX.length));
      if (row) rows.push(row);
    }
  } catch { return EMPTY; }
  cached = rows.sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id));
  return cached;
}

function changed() {
  cached = null;
  for (const subscriber of subscribers) subscriber();
}
function onStorage(event: StorageEvent) {
  if (event.key === null || event.key.startsWith(PREFIX)) changed();
}
function subscribe(listener: () => void) {
  if (subscribers.size === 0) {
    cached = null;
    window.addEventListener("storage", onStorage);
  }
  subscribers.add(listener);
  return () => {
    subscribers.delete(listener);
    if (subscribers.size === 0) window.removeEventListener("storage", onStorage);
  };
}
export function useFolderWorkspaces() {
  return useSyncExternalStore(subscribe, listWorkspaces, () => EMPTY);
}

/** Per-record keys let separate windows save different workspaces without rewriting a shared array. */
export function storeFolderWorkspace(name: string, folders: readonly string[], previous?: FolderWorkspace): FolderWorkspace | null {
  const record = { id: previous?.id ?? crypto.randomUUID(), name: name.trim(), folders: uniqueWorkspaceFolders(folders) };
  if (!isFolderWorkspace(record)) return null;
  try {
    if (previous && JSON.stringify(readFolderWorkspace(previous.id)) !== JSON.stringify(previous)) return null;
    localStorage.setItem(PREFIX + record.id, JSON.stringify(record));
  } catch { return null; }
  changed();
  return record;
}

export function forgetFolderWorkspace(id: string): boolean {
  try { localStorage.removeItem(PREFIX + id); } catch { return false; }
  changed();
  return true;
}

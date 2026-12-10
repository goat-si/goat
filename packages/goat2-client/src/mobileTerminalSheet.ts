// The phone's unified "+" sheet ([Chat | Terminal]) and the Threads tab's Terminals chip (Part 7 MUX-4): machine chips
// with online machines first and offline ones disabled, up to six recent folders plus home, and a custom folder check.
// Spaces are a desktop arrangement and never appear here.

export const RECENT_FOLDER_LIMIT = 6;
export const HOME_FOLDER = "~";

export type ThreadsTabFilter = "all" | "priority" | "terminals";
export type NewSheetMode = "chat" | "terminal";

export interface SheetMachine {
  readonly id: string;
  readonly label: string;
  readonly online: boolean;
}

export interface MachineChip extends SheetMachine {
  readonly disabled: boolean;
}

export function machineChips(machines: readonly SheetMachine[]): MachineChip[] {
  const online = machines.filter((machine) => machine.online);
  const offline = machines.filter((machine) => !machine.online);
  return [...online, ...offline].map((machine) => ({ ...machine, disabled: !machine.online }));
}

export function defaultMachineId(chips: readonly MachineChip[], preferredId: string | null): string | null {
  const preferred = chips.find((chip) => chip.id === preferredId && !chip.disabled);
  return preferred?.id ?? chips.find((chip) => !chip.disabled)?.id ?? null;
}

function trimTrailingSlash(path: string): string {
  return path.length > 1 ? path.replace(/[\\/]+$/, "") || path : path;
}

function folderLabel(path: string): string {
  const parts = path.split(/[\\/]/).filter((part) => part.length > 0);
  return parts[parts.length - 1] ?? path;
}

export interface FolderChip {
  readonly path: string;
  readonly label: string;
}

/** Newest first, de-duplicated (a trailing slash is the same folder), at most six, then home. */
export function recentFolderChips(folders: readonly { readonly path: string; readonly usedAt: number }[]): FolderChip[] {
  const newest = new Map<string, number>();
  for (const folder of folders) {
    const path = trimTrailingSlash(folder.path.trim());
    if (path.length === 0 || path === HOME_FOLDER) continue;
    newest.set(path, Math.max(newest.get(path) ?? Number.NEGATIVE_INFINITY, folder.usedAt));
  }
  const recent = [...newest.entries()]
    .sort((a, b) => b[1] - a[1])
    .slice(0, RECENT_FOLDER_LIMIT)
    .map(([path]) => ({ path, label: folderLabel(path) }));
  return [...recent, { path: HOME_FOLDER, label: HOME_FOLDER }];
}

export type SheetFolderResult = { readonly ok: true; readonly path: string } | { readonly ok: false; readonly reason: "empty" | "not-absolute" };

export function resolveTerminalSheetFolder(input: string): SheetFolderResult {
  const path = input.trim();
  if (path.length === 0) return { ok: false, reason: "empty" };
  if (path === HOME_FOLDER || path.startsWith("~/") || path.startsWith("/") || /^[A-Za-z]:[\\/]/.test(path) || path.startsWith("\\\\")) {
    return { ok: true, path };
  }
  return { ok: false, reason: "not-absolute" };
}

export function terminalsChipCount(terminals: readonly { readonly status: string }[]): number {
  return terminals.filter((terminal) => terminal.status === "running" || terminal.status === "starting").length;
}

/** "~" and "~/x" with the machine's home folder (the host does not expand them); null while home is unknown. */
export function expandHomeFolder(path: string, home: string | null): string | null {
  if (path === HOME_FOLDER) return home;
  if (path.startsWith("~/")) return home === null ? null : home + path.slice(1);
  return path;
}

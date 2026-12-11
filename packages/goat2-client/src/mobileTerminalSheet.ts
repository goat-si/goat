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

/**
 * The host neither expands "~" nor reports the account's home folder, so a home-relative folder is reached by the
 * shell itself: the terminal opens in a known folder and runs this once. Returns null for a path that is not
 * home-relative, or contains traversal or control characters.
 */
export function homeRelativeCd(path: string): string | null {
  if (path === HOME_FOLDER) return "cd ~\r";
  if (!path.startsWith("~/")) return null;
  const rest = path.slice(2).replace(/\/+$/, "");
  if (rest.length === 0) return "cd ~\r";
  if (/[\x00-\x1f\x7f]/.test(rest) || rest.split("/").some((part) => part === "..")) return null;
  return "cd ~/'" + rest.replaceAll("'", "'\\''") + "'\r";
}

export function isHomeRelative(path: string): boolean {
  return path === HOME_FOLDER || path.startsWith("~/");
}

/** A folder the host can open a terminal in as given: POSIX, drive-letter or UNC absolute. "~" and relative paths are not. */
export function isAbsoluteFolder(path: string): boolean {
  return path.startsWith("/") || /^[A-Za-z]:[\\/]/.test(path) || path.startsWith("\\\\");
}

// The phone's terminal launcher (New terminal sheet) for people with many machines: a searchable machine list with
// recent machines pinned on top, each row carrying its platform and whether it can open a terminal now.

/** The launcher shows its machine search from this many machines on; fewer fit on screen without one. */
export const TERMINAL_MACHINE_SEARCH_MIN = 5;
/** At most this many machines are pinned under Recent. */
export const RECENT_MACHINE_LIMIT = 3;

export interface LauncherMachine {
  readonly id: string;
  readonly label: string;
  readonly online: boolean;
  /** Newest activity on that machine (ms since epoch), or 0 when the phone has seen none. */
  readonly lastUsedAt: number;
}

export interface LauncherMachineRow extends LauncherMachine {
  readonly disabled: boolean;
}

export interface LauncherMachineList {
  readonly searchVisible: boolean;
  /** Pinned recent machines; empty while a search is typed or when there are too few machines to need it. */
  readonly recent: readonly LauncherMachineRow[];
  /** Every other machine (or every match while searching): online first, then by name. */
  readonly others: readonly LauncherMachineRow[];
}

function searchKey(text: string): string {
  return text.normalize("NFC").toLowerCase().trim();
}

function byOnlineThenName(a: LauncherMachine, b: LauncherMachine): number {
  if (a.online !== b.online) return a.online ? -1 : 1;
  return a.label.localeCompare(b.label);
}

function recentOrder(lastPickedId: string | null) {
  return (a: LauncherMachine, b: LauncherMachine): number => {
    if (a.id === lastPickedId) return -1;
    if (b.id === lastPickedId) return 1;
    return b.lastUsedAt - a.lastUsedAt;
  };
}

const toRow = (machine: LauncherMachine): LauncherMachineRow => ({ ...machine, disabled: !machine.online });

export function terminalLauncherMachines(input: {
  readonly machines: readonly LauncherMachine[];
  readonly lastPickedId: string | null;
  readonly query: string;
}): LauncherMachineList {
  const searchVisible = input.machines.length >= TERMINAL_MACHINE_SEARCH_MIN;
  const query = searchVisible ? searchKey(input.query) : "";
  if (query.length > 0) {
    const matches = input.machines.filter((machine) => searchKey(machine.label).includes(query));
    return { searchVisible, recent: [], others: [...matches].sort(byOnlineThenName).map(toRow) };
  }
  const recent = searchVisible
    ? input.machines
        .filter((machine) => machine.id === input.lastPickedId || machine.lastUsedAt > 0)
        .sort(recentOrder(input.lastPickedId))
        .slice(0, RECENT_MACHINE_LIMIT)
    : [];
  const pinned = new Set(recent.map((machine) => machine.id));
  const others = input.machines.filter((machine) => !pinned.has(machine.id)).sort(byOnlineThenName);
  return { searchVisible, recent: recent.map(toRow), others: others.map(toRow) };
}

/** The machine the launcher starts on: the last one picked if it is online, else the most recently used online one. */
export function defaultLauncherMachineId(
  machines: readonly LauncherMachine[],
  lastPickedId: string | null,
): string | null {
  const online = machines.filter((machine) => machine.online);
  const picked = online.find((machine) => machine.id === lastPickedId);
  if (picked !== undefined) return picked.id;
  const used = online.filter((machine) => machine.lastUsedAt > 0).sort((a, b) => b.lastUsedAt - a.lastUsedAt)[0];
  return used?.id ?? [...online].sort(byOnlineThenName)[0]?.id ?? null;
}

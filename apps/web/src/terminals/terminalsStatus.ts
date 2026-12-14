// How the Terminals workspace files a terminal (lane T2): one status per terminal, status-first filter pills (All,
// Needs you, Working, Idle) and machine groups. Needs you is the terminal asking for the person (a Needs-you event or
// OSC 7501 "blocked") or a failed program; Working is a running command or OSC 7501 "working"; a quiet live shell is
// Idle; an exited one is Exited; a terminal on an offline machine is Offline. Pure.
import type { TerminalProgramState } from "./terminalProtocol.ts";

/** One terminal's facts as this window knows them (the TERMINALS dock's, mux/terminalRows.ts). */
export interface TerminalRowFacts {
  readonly live: boolean;
  readonly status: "starting" | "running" | "exited" | "error";
  readonly exitCode: number | null;
  readonly signal: number | null;
  readonly commandRunning: boolean;
  readonly lastActivityAt: number | null;
}

export type TerminalStatus = "needs_you" | "error" | "working" | "idle" | "exited" | "offline";
export type TerminalFilter = "all" | "needs_you" | "working" | "idle";

export const TERMINAL_FILTERS: readonly TerminalFilter[] = ["all", "needs_you", "working", "idle"];

export interface TerminalStatusFacts extends TerminalRowFacts {
  readonly needsYou: boolean;
  readonly machineOffline: boolean;
  readonly programState?: TerminalProgramState | undefined;
}

export function terminalStatus(facts: TerminalStatusFacts): TerminalStatus {
  if (facts.machineOffline) return "offline";
  const failed = (facts.exitCode !== null && facts.exitCode !== 0) || facts.signal !== null;
  if (!facts.live || facts.status === "exited") return failed ? "error" : "exited";
  if (facts.status === "error") return "error";
  const program = facts.programState?.state;
  if (facts.needsYou || program === "blocked") return "needs_you";
  if (program === "error") return "error";
  if (program === "working") return "working";
  if (program === "done" || program === "idle") return "idle";
  return facts.commandRunning ? "working" : "idle";
}

const RANK: Readonly<Record<TerminalStatus, number>> = { needs_you: 0, error: 1, working: 2, idle: 3, exited: 4, offline: 5 };

export function statusRank(status: TerminalStatus): number {
  return RANK[status];
}

export function matchesFilter(status: TerminalStatus, filter: TerminalFilter): boolean {
  switch (filter) {
    case "all": return true;
    case "needs_you": return status === "needs_you" || status === "error";
    case "working": return status === "working";
    case "idle": return status === "idle";
  }
}

export interface TerminalListItem {
  readonly key: string;
  readonly machineId: string;
  readonly machineName: string;
  readonly status: TerminalStatus;
  /** Text the search box matches: title, folder, machine, program title. */
  readonly searchText: string;
}

export interface TerminalMachineGroup<T extends TerminalListItem> {
  readonly machineId: string;
  readonly machineName: string;
  readonly items: readonly T[];
}

export function matchesQuery(item: TerminalListItem, query: string): boolean {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return true;
  const haystack = item.searchText.toLowerCase();
  return words.every((word) => haystack.includes(word));
}

/** Counts per filter pill over the searched list, so a pill says how many it would show. */
export function filterCounts(items: readonly TerminalListItem[], query: string): Readonly<Record<TerminalFilter, number>> {
  const counts: Record<TerminalFilter, number> = { all: 0, needs_you: 0, working: 0, idle: 0 };
  for (const item of items) {
    if (!matchesQuery(item, query)) continue;
    for (const filter of TERMINAL_FILTERS) if (matchesFilter(item.status, filter)) counts[filter] += 1;
  }
  return counts;
}

/**
 * The visible list: searched and filtered, grouped by machine (this machine first, then by name), each group sorted by
 * status (needs you first) and then in its given order, so a row never jumps while its status holds.
 */
export function groupTerminals<T extends TerminalListItem>(items: readonly T[], filter: TerminalFilter, query: string): TerminalMachineGroup<T>[] {
  const groups = new Map<string, { machineId: string; machineName: string; items: Array<{ item: T; index: number }> }>();
  items.forEach((item, index) => {
    if (!matchesFilter(item.status, filter) || !matchesQuery(item, query)) return;
    const group = groups.get(item.machineId) ?? { machineId: item.machineId, machineName: item.machineName, items: [] };
    group.items.push({ item, index });
    groups.set(item.machineId, group);
  });
  return [...groups.values()]
    .sort((a, b) => (a.machineId === "local" ? -1 : b.machineId === "local" ? 1 : a.machineName.localeCompare(b.machineName)))
    .map((group) => ({
      machineId: group.machineId,
      machineName: group.machineName,
      items: group.items.sort((a, b) => statusRank(a.item.status) - statusRank(b.item.status) || a.index - b.index).map((entry) => entry.item),
    }));
}

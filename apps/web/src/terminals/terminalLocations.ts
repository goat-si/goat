// Where + New terminal can open a shell (lane T2). The host opens a terminal only inside an existing thread
// (terminal_open needs one), so a location is a folder some thread works in, on this machine or another one the host
// reaches; the newest such thread owns the terminal. Bot conversations, side chats and archived threads are skipped.
// Pure.
import type { ThreadCard } from "@goat2/contracts-rs";
import { effectiveWritableThreadCwd } from "@goat2/client";

export interface TerminalLocation {
  readonly key: string;
  readonly machineId: string;
  readonly machineName: string;
  readonly cwd: string;
  /** The thread the terminal opens in. */
  readonly ownerKey: string;
  readonly updatedAt: string;
}

export function folderName(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, "");
  return trimmed.split(/[\\/]/).pop() || path;
}

export function locationKey(machineId: string, cwd: string): string {
  return machineId + "\n" + cwd;
}

/** Distinct (machine, folder) pairs, newest first; machineOf names a thread key's machine ("local" for this one). */
export function terminalLocations(
  cards: Readonly<Record<string, ThreadCard>>,
  machineOf: (threadKey: string) => { readonly id: string; readonly name: string },
): TerminalLocation[] {
  const byKey = new Map<string, TerminalLocation>();
  for (const [threadKey, card] of Object.entries(cards)) {
    if (card.archivedAt !== null || card.botId !== null || card.sideChatOf !== undefined) continue;
    // The folder the thread's own drawer would open in: never a worktree that is preparing, failed or legacy.
    const writable = effectiveWritableThreadCwd(card);
    const cwd = writable.disabledReason === null ? writable.cwd?.trim() : undefined;
    if (!cwd) continue;
    const machine = machineOf(threadKey);
    const key = locationKey(machine.id, cwd);
    const known = byKey.get(key);
    if (known && known.updatedAt >= card.updatedAt) continue;
    byKey.set(key, { key, machineId: machine.id, machineName: machine.name, cwd, ownerKey: threadKey, updatedAt: card.updatedAt });
  }
  return [...byKey.values()].sort((a, b) => (a.updatedAt < b.updatedAt ? 1 : a.updatedAt > b.updatedAt ? -1 : a.key.localeCompare(b.key)));
}

export function locationMatches(location: TerminalLocation, query: string): boolean {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const haystack = (location.cwd + " " + location.machineName).toLowerCase();
  return words.every((word) => haystack.includes(word));
}

/** Keep the preferred machine first even when no thread there has a folder yet. */
export function groupLocations(locations: readonly TerminalLocation[], query: string, preferred?: { machineId: string; machineName: string }): Array<{ readonly machineId: string; readonly machineName: string; readonly locations: readonly TerminalLocation[] }> {
  const groups = new Map<string, { machineId: string; machineName: string; locations: TerminalLocation[] }>();
  for (const location of locations) {
    if (!locationMatches(location, query)) continue;
    const group = groups.get(location.machineId) ?? { machineId: location.machineId, machineName: location.machineName, locations: [] };
    group.locations.push(location);
    groups.set(location.machineId, group);
  }
  if (preferred && !query.trim() && !groups.has(preferred.machineId)) {
    groups.set(preferred.machineId, { ...preferred, locations: [] });
  }
  const rank = (id: string) => id === (preferred?.machineId ?? "local") ? 0 : id === "local" ? 1 : 2;
  return [...groups.values()].sort((a, b) => rank(a.machineId) - rank(b.machineId) || a.machineName.localeCompare(b.machineName));
}

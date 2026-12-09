// Process-tree footprint of a running goat2-host for ademark host-boot: the resident memory of the host plus every
// process under it, and which processes run under it. Read from `ps -A -o pid=,ppid=,rss=,stat=`: numbers and the
// process state only, never command lines or environments (AGENTS.md "Never print process command lines or
// environments").
import { spawnSync } from "node:child_process";
import { platform } from "node:os";

export interface ProcessRow {
  readonly pid: number;
  readonly ppid: number;
  /** Resident set size in KiB, as ps reports it on macOS and Linux. */
  readonly rssKb: number;
  /** The process has exited and waits to be reaped (ps state Z): it runs nothing and holds no memory. */
  readonly zombie: boolean;
}

export interface TreeFootprint {
  /** RSS of the root and all its descendants, in MB (MiB), rounded to 0.1. */
  readonly rssMb: number;
  /** Every process below the root (children, grandchildren, ...), sorted. */
  readonly descendantPids: readonly number[];
}

/** Parses `ps -A -o pid=,ppid=,rss=,stat=` output; lines that are not three whole numbers and a state are skipped. */
export function parseProcessTable(text: string): ProcessRow[] {
  const rows: ProcessRow[] = [];
  for (const line of text.split("\n")) {
    const m = /^\s*(\d+)\s+(\d+)\s+(\d+)\s+(\S+)\s*$/.exec(line);
    if (m !== null) rows.push({ pid: Number(m[1]), ppid: Number(m[2]), rssKb: Number(m[3]), zombie: (m[4] ?? "").startsWith("Z") });
  }
  return rows;
}

/**
 * Pure: the footprint of rootPid's tree in a process table, or null when the root is not in it or has exited (a
 * zombie). Exited descendants are not counted, but their own children still are.
 */
export function treeFootprint(rows: readonly ProcessRow[], rootPid: number): TreeFootprint | null {
  const root = rows.find((r) => r.pid === rootPid);
  if (root === undefined || root.zombie) return null;
  const byParent = new Map<number, ProcessRow[]>();
  for (const row of rows) {
    const list = byParent.get(row.ppid);
    if (list === undefined) byParent.set(row.ppid, [row]);
    else list.push(row);
  }
  const seen = new Set<number>([rootPid]);
  const descendants: number[] = [];
  let rssKb = root.rssKb;
  const queue = [rootPid];
  while (queue.length > 0) {
    const pid = queue.shift() as number;
    for (const child of byParent.get(pid) ?? []) {
      if (seen.has(child.pid)) continue;
      seen.add(child.pid);
      if (!child.zombie) {
        descendants.push(child.pid);
        rssKb += child.rssKb;
      }
      queue.push(child.pid);
    }
  }
  return { rssMb: Math.round((rssKb / 1024) * 10) / 10, descendantPids: descendants.sort((a, b) => a - b) };
}

/**
 * Reads the live footprint of rootPid's tree. null when it cannot be read: Windows (no ps; the H3/H4 metrics are
 * POSIX only for now), ps failing, or the root gone or exited. Callers on macOS and Linux treat null as a failure.
 */
export function readTreeFootprint(rootPid: number): TreeFootprint | null {
  if (platform() === "win32") return null;
  const out = spawnSync("ps", ["-A", "-o", "pid=,ppid=,rss=,stat="], { encoding: "utf8" });
  if (out.status !== 0) return null;
  return treeFootprint(parseProcessTable(out.stdout), rootPid);
}

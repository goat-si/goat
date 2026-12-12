// Process-tree footprint of a running goat2-host for ademark host-boot: the resident memory of the host plus every
// process under it, and which processes run under it. Numbers only, never command lines or environments (AGENTS.md
// "Never print process command lines or environments"): macOS and Linux read `ps -A -o pid=,ppid=,rss=,stat=`; Windows reads
// Win32_Process through Windows PowerShell 5.1 (present on every Windows 10 and 11), asking for the pid, parent pid,
// working set, creation time and whether the image is the console host, and printing those as numbers.
import { spawnSync } from "node:child_process";
import { platform } from "node:os";
import { join } from "node:path";

export interface ProcessRow {
  readonly pid: number;
  readonly ppid: number;
  /** Resident set size in KiB, as ps reports it on macOS and Linux (Windows: the working set). */
  readonly rssKb: number;
  /** The process has exited and waits to be reaped (ps state Z): it runs nothing and holds no memory. */
  readonly zombie: boolean;
  /**
   * Windows only: creation time in ms since the epoch (0 when unknown). Windows keeps a dead parent's pid in its
   * children's rows and reuses pids, so a row naming a parent that started after it belongs to an older process.
   */
  readonly startedMs?: number;
  /**
   * Windows only: the console host (conhost.exe) Windows attaches to every windowless console process. It is the
   * system's, not the host's: leaving it out keeps H3 and H4 comparable with macOS and Linux.
   */
  readonly consoleHost?: boolean;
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
 * Windows PowerShell script behind readTreeFootprint on Windows. One line per process:
 * `<pid> <parent pid> <working set bytes> <created ms since epoch, 0 unknown> <1 console host, else 0>`.
 * Invariant culture, so no locale writes digit groups; progress records off, so stderr stays empty.
 */
export const WINDOWS_PROCESS_TABLE_SCRIPT = [
  "$ErrorActionPreference = 'Stop'",
  "$ProgressPreference = 'SilentlyContinue'",
  "$epoch = [datetime]::new(1970, 1, 1, 0, 0, 0, [DateTimeKind]::Utc)",
  "$inv = [Globalization.CultureInfo]::InvariantCulture",
  "foreach ($p in Get-CimInstance -ClassName Win32_Process -Property ProcessId, ParentProcessId, WorkingSetSize, CreationDate, Name) {",
  "  $created = 0",
  "  if ($p.CreationDate) { $created = [long]($p.CreationDate.ToUniversalTime() - $epoch).TotalMilliseconds }",
  "  $console = 0",
  "  if ($p.Name -eq 'conhost.exe') { $console = 1 }",
  "  [Console]::Out.WriteLine([string]::Format($inv, '{0} {1} {2} {3} {4}', $p.ProcessId, $p.ParentProcessId, $p.WorkingSetSize, $created, $console))",
  "}",
].join("\n");

/**
 * Parses WINDOWS_PROCESS_TABLE_SCRIPT output. The script prints only its own lines, so any non-empty line that is
 * not five whole numbers means the table is incomplete: null, so the footprint fails rather than undercounting.
 */
export function parseWindowsProcessTable(text: string): ProcessRow[] | null {
  const rows: ProcessRow[] = [];
  for (const line of text.split(/\r?\n/)) {
    if (line.trim() === "") continue;
    const m = /^\s*(\d+) (\d+) (\d+) (\d+) ([01])\s*$/.exec(line);
    if (m === null) return null;
    rows.push({
      pid: Number(m[1]),
      ppid: Number(m[2]),
      rssKb: Number(m[3]) / 1024,
      zombie: false,
      startedMs: Number(m[4]),
      consoleHost: m[5] === "1",
    });
  }
  return rows.length > 0 ? rows : null;
}

/**
 * Pure: the footprint of rootPid's tree in a process table, or null when the root is not in it or has exited (a
 * zombie). Exited descendants and console hosts are not counted, but their own children still are. A row whose
 * recorded parent started after it (Windows pid reuse) is not that parent's child.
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
  const startedOf = new Map<number, number>(rows.map((r) => [r.pid, r.startedMs ?? 0]));
  const seen = new Set<number>([rootPid]);
  const descendants: number[] = [];
  let rssKb = root.rssKb;
  const queue = [rootPid];
  while (queue.length > 0) {
    const pid = queue.shift() as number;
    const parentStarted = startedOf.get(pid) ?? 0;
    for (const child of byParent.get(pid) ?? []) {
      if (seen.has(child.pid)) continue;
      const childStarted = child.startedMs ?? 0;
      if (parentStarted > 0 && childStarted > 0 && childStarted < parentStarted) continue;
      seen.add(child.pid);
      if (!child.zombie && child.consoleHost !== true) {
        descendants.push(child.pid);
        rssKb += child.rssKb;
      }
      queue.push(child.pid);
    }
  }
  return { rssMb: Math.round((rssKb / 1024) * 10) / 10, descendantPids: descendants.sort((a, b) => a - b) };
}

/** Windows PowerShell 5.1 by its system path, so a powershell.exe earlier on PATH cannot answer instead. */
function windowsPowerShell(): string {
  return join(process.env.SystemRoot ?? process.env.SYSTEMROOT ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
}

/** The live process table, or null when it cannot be read. */
function readProcessTable(): ProcessRow[] | null {
  if (platform() === "win32") {
    // -EncodedCommand (UTF-16LE base64) passes the script with no command-line quoting; windowsHide keeps any
    // console window from showing.
    const encoded = Buffer.from(WINDOWS_PROCESS_TABLE_SCRIPT, "utf16le").toString("base64");
    const out = spawnSync(windowsPowerShell(), ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", encoded], {
      encoding: "utf8",
      windowsHide: true,
      timeout: 30_000,
    });
    if (out.status !== 0) return null;
    return parseWindowsProcessTable(out.stdout);
  }
  const out = spawnSync("ps", ["-A", "-o", "pid=,ppid=,rss=,stat="], { encoding: "utf8" });
  if (out.status !== 0) return null;
  return parseProcessTable(out.stdout);
}

/**
 * Reads the live footprint of rootPid's tree. null when it cannot be read: the table read failing, or the root gone
 * or exited. Callers treat null as a failure.
 */
export function readTreeFootprint(rootPid: number): TreeFootprint | null {
  const rows = readProcessTable();
  return rows === null ? null : treeFootprint(rows, rootPid);
}

/**
 * Pure: several roots' trees together, each process counted once (a root that sits inside another root's tree, or a
 * process both trees reach, is not counted twice). The desktop app starts its host detached, and on macOS through a
 * launcher, so the host is not always under the app: ademark app mode passes both pids. null when the first root (the
 * app) is not running; a later root that is gone adds nothing.
 */
export function forestFootprint(rows: readonly ProcessRow[], rootPids: readonly number[]): TreeFootprint | null {
  const [main, ...others] = rootPids;
  if (main === undefined) return null;
  const trees = [treeFootprint(rows, main), ...others.map((pid) => treeFootprint(rows, pid))];
  if (trees[0] === null) return null;
  const counted = new Set<number>();
  trees.forEach((tree, i) => {
    if (tree === null) return;
    counted.add(rootPids[i] as number);
    for (const pid of tree.descendantPids) counted.add(pid);
  });
  const byPid = new Map(rows.map((r) => [r.pid, r]));
  let rssKb = 0;
  for (const pid of counted) rssKb += byPid.get(pid)?.rssKb ?? 0;
  const descendants = [...counted].filter((pid) => pid !== main).sort((a, b) => a - b);
  return { rssMb: Math.round((rssKb / 1024) * 10) / 10, descendantPids: descendants };
}

/** Reads the live footprint of several roots' trees together (forestFootprint). null when it cannot be read. */
export function readForestFootprint(rootPids: readonly number[]): TreeFootprint | null {
  const rows = readProcessTable();
  return rows === null ? null : forestFootprint(rows, rootPids);
}

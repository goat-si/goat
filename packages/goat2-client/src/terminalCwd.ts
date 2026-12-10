// Where a new terminal opens (Part 7 MUX-3 §3.1): the verified OSC 7 liveCwd a split inherits, guarded so a nested
// ssh shell reporting another host never moves it; the folder fallback chain when a worktree or folder is gone; and
// the rule for a remote machine that is not reachable: wait or refuse, never open on this machine instead. Pure.

export interface TerminalCwdState {
  /** The host the terminal's own shell reports (the expected host, else the first report's). */
  readonly originHost: string | null;
  /** The last folder the terminal's own shell reported; null before any report. */
  readonly liveCwd: string | null;
  /** The latest report came from another host (a nested ssh): liveCwd stays at the last local report. */
  readonly foreign: boolean;
}

export const EMPTY_TERMINAL_CWD: TerminalCwdState = { originHost: null, liveCwd: null, foreign: false };

const LOCAL_ALIASES = new Set(["", "localhost", "127.0.0.1", "::1", "[::1]"]);

/** Lowercase without a trailing dot; every loopback spelling and the empty host read as "localhost". */
export function normalizeOscHost(host: string): string {
  const lower = host.trim().toLowerCase().replace(/\.$/, "");
  return LOCAL_ALIASES.has(lower) ? "localhost" : lower;
}

/** Applies one OSC 7 report. A report from another host than the terminal's own marks it foreign and keeps liveCwd. */
export function applyOsc7(state: TerminalCwdState, report: { readonly host: string; readonly path: string }, expectedHost?: string | null): TerminalCwdState {
  const host = normalizeOscHost(report.host);
  const origin = state.originHost ?? (expectedHost ? normalizeOscHost(expectedHost) : null);
  if (origin === null) return { originHost: host, liveCwd: report.path, foreign: false };
  // Only the terminal's own host moves liveCwd; a loopback spelling matches only a loopback origin (a nested ssh shell
  // reporting file://localhost/... is on another machine).
  if (host === origin) {
    if (state.originHost === origin && state.liveCwd === report.path && !state.foreign) return state;
    return { originHost: origin, liveCwd: report.path, foreign: false };
  }
  return state.originHost === origin && state.foreign ? state : { originHost: origin, liveCwd: state.liveCwd, foreign: true };
}

/** The folder a split of this terminal opens in: its verified liveCwd, else the folder it was opened in. */
export function splitCwd(state: TerminalCwdState, spawnCwd: string): string {
  return state.liveCwd ?? spawnCwd;
}

export type SpawnCwdStep = "requested" | "project" | "home";

/** The home folder of a path in a common layout (/Users/x, /home/x, /root, C:\\Users\\x), else null. */
export function homeFromPath(path: string | null | undefined): string | null {
  if (!path) return null;
  const posix = /^(\/(?:Users|home)\/[^/]+)(?:\/|$)/.exec(path) ?? /^(\/root)(?:\/|$)/.exec(path);
  if (posix?.[1]) return posix[1];
  const windows = /^([A-Za-z]:[\\/]Users[\\/][^\\/]+)(?:[\\/]|$)/.exec(path);
  return windows?.[1] ?? null;
}

/** Folders to try in order: the requested one, the project's, then home (given, else read off the others). */
export function spawnCwdChain(input: { readonly requested: string | null; readonly projectCwd: string | null; readonly home: string | null }): Array<{ readonly cwd: string; readonly step: SpawnCwdStep }> {
  const home = input.home ?? homeFromPath(input.projectCwd) ?? homeFromPath(input.requested);
  const out: Array<{ cwd: string; step: SpawnCwdStep }> = [];
  for (const [cwd, step] of [[input.requested, "requested"], [input.projectCwd, "project"], [home, "home"]] as const) {
    if (cwd && !out.some((entry) => entry.cwd === cwd)) out.push({ cwd, step });
  }
  return out;
}

/** The host refused to open a terminal because its folder (or the thread's worktree) is gone. */
export function isMissingFolderError(message: string | null | undefined): boolean {
  if (!message) return false;
  return /does not exist|not a directory|no such file or directory|worktree (?:is )?(?:missing|gone|removed)/i.test(message);
}

/** How reachable the machine that owns a terminal is. */
export type TerminalHostReach = "online" | "waking" | "reconnecting" | "offline";

export type RemoteSpawnDecision =
  | { readonly action: "spawn" }
  | { readonly action: "wait"; readonly reach: "waking" | "reconnecting" }
  | { readonly action: "refuse"; readonly reason: "host_offline" };

/** A terminal opens only on its own machine: wait while it wakes or reconnects, refuse while it is offline. */
export function decideRemoteSpawn(reach: TerminalHostReach): RemoteSpawnDecision {
  switch (reach) {
    case "online": return { action: "spawn" };
    case "waking":
    case "reconnecting": return { action: "wait", reach };
    case "offline": return { action: "refuse", reason: "host_offline" };
  }
}

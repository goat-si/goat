// Terminal UX states, titles and the idle fold (Part 7 MUX-3 §3.3-§3.4). Pure.
import type { TerminalHostReach } from "./terminalCwd.ts";
import { sanitizeOscTitle } from "./terminalOsc.ts";

export type TerminalUxState = "spawning" | "live" | "reconnecting" | "exited_ok" | "exited_error" | "host_offline";

export interface TerminalUxInput {
  /** An open was asked and no terminal answered yet. */
  readonly spawnPending: boolean;
  readonly hostReach: TerminalHostReach;
  /** The attached session's status ("starting" before the first output, and again after a lost core). */
  readonly status: "starting" | "running" | "exited" | "error" | "closed";
  /** The session has been running at least once (so "starting" now means reconnecting). */
  readonly everLive: boolean;
  readonly exitCode: number | null;
  readonly signal: number | null;
}

export function terminalUxState(input: TerminalUxInput): TerminalUxState {
  if (input.status === "exited" || input.status === "closed") {
    return (input.exitCode === null || input.exitCode === 0) && input.signal === null ? "exited_ok" : "exited_error";
  }
  if (input.hostReach === "offline") return "host_offline";
  if (input.status === "error") return "exited_error";
  if (input.spawnPending || (input.status === "starting" && !input.everLive)) return "spawning";
  if (input.status === "starting" || input.hostReach !== "online") return "reconnecting";
  return "live";
}

/** Keystrokes reach the PTY only while live; otherwise they are dropped (never queued for later). */
export function acceptsTerminalInput(state: TerminalUxState): boolean {
  return state === "live";
}

/** The spawning spinner waits this long so a fast open never flashes it. */
export const TERMINAL_SPAWN_SPINNER_DELAY_MS = 200;

export function spawnSpinnerVisible(spawnStartedAt: number | null, now: number): boolean {
  return spawnStartedAt !== null && now - spawnStartedAt >= TERMINAL_SPAWN_SPINNER_DELAY_MS;
}

function basename(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, "");
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] || trimmed;
}

export interface TerminalTitleInput {
  /** The person's rename; sticky until they clear it. */
  readonly manualTitle: string | null;
  /** The foreground program, when the host names one apart from the shell. */
  readonly processName: string | null;
  /** The last OSC 0/2 title, raw. */
  readonly oscTitle: string | null;
  /** The shell program (argv[0]). */
  readonly shellName: string | null;
  readonly liveCwd: string | null;
}

/** manualTitle > processName > sanitized OSC title > shell + basename(liveCwd). */
export function terminalTitle(input: TerminalTitleInput): string {
  const manual = input.manualTitle?.trim();
  if (manual) return manual;
  const process = input.processName?.trim();
  if (process) return process;
  const osc = sanitizeOscTitle(input.oscTitle);
  if (osc) return osc;
  const shell = input.shellName ? basename(input.shellName) : "";
  const folder = input.liveCwd ? basename(input.liveCwd) : "";
  if (shell && folder) return shell + " · " + folder;
  return shell || folder;
}

/** A quiet live terminal folds into Idle after this long. */
export const TERMINAL_IDLE_FOLD_MS = 10 * 60_000;

export interface TerminalIdleInput {
  readonly state: TerminalUxState;
  readonly hasRunningSubprocess: boolean;
  /** Last output or keystroke; null when none was seen in this window. */
  readonly lastActivityAt: number | null;
  readonly now: number;
  readonly openInActiveSpace: boolean;
}

/** running && !hasRunningSubprocess && idle >= 10 min && not open in the active Space. */
export function shouldFoldIdleTerminal(input: TerminalIdleInput): boolean {
  if (input.state !== "live" || input.hasRunningSubprocess || input.openInActiveSpace) return false;
  return input.lastActivityAt === null || input.now - input.lastActivityAt >= TERMINAL_IDLE_FOLD_MS;
}

/** Where the sidebar files a terminal: exited_ok folds into Idle (never auto-closed), exited_error stays in view. */
export function terminalSidebarGroup(input: TerminalIdleInput): "active" | "idle" | "offline" {
  if (input.state === "host_offline") return "offline";
  if (input.state === "exited_ok") return input.openInActiveSpace ? "active" : "idle";
  if (input.state === "live") return shouldFoldIdleTerminal(input) ? "idle" : "active";
  return "active";
}

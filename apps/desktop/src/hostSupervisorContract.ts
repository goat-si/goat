// The host supervisor's public contract: states, the host's start line and the options HostSupervisor takes
// (split out of ./hostSupervisor.ts, which re-exports every name here). No Electron imports.
import type { Writable } from "node:stream";
import type { HostOwner } from "./hostAttach.ts";
import type { KillGroupOptions } from "./hostProcessGroup.ts";
import type { ReplaceProof } from "./hostOwnership.ts";
import type { PasskeyBridgeConnection } from "./passkeys/types.ts";

/** goat2-host's exit code when another host already serves the data dir (server.rs ALREADY_RUNNING_EXIT). */
export const ALREADY_RUNNING_EXIT = 75;

export type HostPhase =
  | "starting"
  | "ready"
  | "restarting"
  | "blocked"
  | "stuck"
  | "start-timeout"
  | "crash-loop"
  | "exited"
  | "stopping"
  | "stopped";

export interface HostState {
  readonly phase: HostPhase;
  readonly pid: number | null;
  /** Restarts counted inside the current recovery window. */
  readonly restarts: number;
  /** "code=1", "signal=SIGSEGV", "spawn error: ENOENT", ... */
  readonly lastExit: string | null;
  /** The host's start line for the current process, once printed. */
  readonly announce: HostAnnounce | null;
  /** Process group of an ended host that is still alive after SIGKILL; no new host starts meanwhile. */
  readonly stuckGroup: number | null;
  /** "owned": this app started the host. "attached": it was already running (service or headless). */
  readonly mode: "owned" | "attached" | null;
  /** UI token of the current server start (from host.json); null until known. */
  readonly token: string | null;
  readonly owner: HostOwner | null;
  /** The attached host runs another version than the one this app ships. */
  readonly updateNeeded: boolean;
  /** Set while the attached host is an older release than the one this app ships. */
  readonly stale?: { readonly running: string; readonly shipped: string } | null;
  /** "Restart GOAT host" waits for the attached host's running work to finish, then replaces it. */
  readonly replaceQueued: boolean;
  /** Why the app is waiting instead of starting a host (phase "blocked"); null otherwise. */
  readonly blockedBy: string | null;
  /** Redacted last stderr line or startup timeout explanation for the current/last spawn. */
  readonly lastError: string | null;
  /** True during an intentional restart or attached-host replacement; suppresses false desktop-host-stopped alerts. */
  readonly intentionalRestart?: boolean;
  /** True during an intentional clean stop() shutdown; suppresses false desktop-host-stopped alerts. */
  readonly intentionalStop?: boolean;
}

/** The host's part of a full desktop update. none: no host runs, or an idle one this app may not stop. */
export type HostStopResult =
  | { readonly kind: "stopped" }
  | { readonly kind: "none" }
  | { readonly kind: "busy"; readonly busyThreads: number }
  | { readonly kind: "refused"; readonly reason: string };

/** What "Restart GOAT host" did with an attached host. */
export type ReplaceOutcome = ReplaceProof | { readonly kind: "replaced"; readonly previousPid: number };

/** First JSON line the host prints on stdout (owner contract 2026-11-28). */
export interface HostAnnounce {
  readonly serviceVersion?: string;
  readonly wsUrl: string;
  readonly mcpUrl: string | null;
  readonly port: number | null;
  readonly generation: number | string | null;
}

/** Parses one stdout line; null when it is not the start line. */
export function parseAnnounce(line: string): HostAnnounce | null {
  const text = line.trim();
  if (!text.startsWith("{")) return null;
  try {
    const value = JSON.parse(text) as Record<string, unknown>;
    if (typeof value.wsUrl !== "string") return null;
    return {
      wsUrl: value.wsUrl,
      mcpUrl: typeof value.mcpUrl === "string" ? value.mcpUrl : null,
      port: typeof value.port === "number" ? value.port : null,
      generation: typeof value.generation === "number" || typeof value.generation === "string" ? value.generation : null,
    };
  } catch {
    return null;
  }
}

export interface HostSupervisorOptions {
  readonly command: string;
  readonly args?: ReadonlyArray<string>;
  readonly env: NodeJS.ProcessEnv;
  /**
   * Adds host-only variables to the copy of env each spawn gets (macOS allocator settings,
   * backend/hostMallocEnv.ts); env itself is shared with other launchers and stays as it is.
   */
  readonly prepareSpawnEnv?: (env: NodeJS.ProcessEnv) => void;
  readonly cwd?: string;
  /** The host's data dir: enables attach-or-spawn and the token from host.json. */
  readonly dataDir?: string;
  /** Version of the host this app ships (`goat2-host version`); null/absent = do not compare. */
  readonly expectedVersion?: string | null;
  /** This app install's owner id; replace a mismatched host only when it is proven ours and idle. */
  readonly autoReplaceOwnerId?: string;
  /** How often an attached host's /health is checked (default 5 s). */
  readonly attachWatchMs?: number;
  /** First wait before looking again after a spawned host found the data dir served (default 1 s). */
  readonly blockedRetryMs?: number;
  /**
   * /health of the host that printed this start line. Polled only after the start line, so a 200
   * always comes from the announced host (no latched answer from whatever held the port earlier).
   */
  readonly healthUrl: (announce: HostAnnounce) => string;
  /** Receives the host's stdout and stderr. */
  readonly output?: Writable;
  readonly log?: (line: string) => void;
  readonly onState?: (state: HostState) => void;
  /** Fired only on unexpected host stops (suppressed during intentional restarts and clean shutdown). */
  readonly onHostStopped?: (state: HostState) => void;
  readonly stopGraceMs?: number;
  readonly killWaitMs?: number;
  /** How often "Restart GOAT host … after the current runs finish" asks again (default 5 s). */
  readonly idleRetryMs?: number;
  /** How often a group that survived SIGKILL is signalled again (default 5 s). */
  readonly stuckRetryMs?: number;
  /** Overrides killGroup (tests simulate a group that survives SIGKILL). */
  readonly killGroup?: (pgid: number, graceMs: number, killWaitMs?: number, options?: KillGroupOptions) => Promise<boolean>;
  readonly healthIntervalMs?: number;
  /** Bounded startup deadline (ms) for owned spawns before failing with "start-timeout" (default 30s; 0 disables). */
  readonly readyTimeoutMs?: number;
  /** Overrides v1's jittered delay (tests). */
  readonly restartDelayMs?: (attempt: number) => number;
  readonly now?: () => number;
  /** Optional supplier of the live macOS passkey bridge Unix socket and session bearer token. */
  readonly getPasskeyBridgeConnection?: () => PasskeyBridgeConnection | null;
}

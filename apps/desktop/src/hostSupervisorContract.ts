import type { Writable } from "node:stream";
import type { HostOwner } from "./hostAttach.ts";
import type { KillGroupOptions } from "./hostProcessGroup.ts";
import type { ReplaceProof } from "./hostOwnership.ts";
import type { PasskeyBridgeConnection } from "./passkeys/types.ts";

// Matches goat2-host ALREADY_RUNNING_EXIT when another host already serves dataDir.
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
  readonly restarts: number;
  readonly lastExit: string | null;
  readonly announce: HostAnnounce | null;
  // Process group still alive after SIGKILL; blocks spawning a new host.
  readonly stuckGroup: number | null;
  readonly mode: "owned" | "attached" | null;
  readonly token: string | null;
  readonly owner: HostOwner | null;
  readonly updateNeeded: boolean;
  readonly stale?: { readonly running: string; readonly shipped: string } | null;
  readonly replaceQueued: boolean;
  readonly blockedBy: string | null;
  readonly lastError: string | null;
  readonly intentionalRestart?: boolean;
  readonly intentionalStop?: boolean;
}

export type HostStopResult =
  | { readonly kind: "stopped" }
  | { readonly kind: "none" }
  | { readonly kind: "busy"; readonly busyThreads: number }
  | { readonly kind: "refused"; readonly reason: string };

export type ReplaceOutcome = ReplaceProof | { readonly kind: "replaced"; readonly previousPid: number };

export interface HostAnnounce {
  readonly serviceVersion?: string;
  readonly wsUrl: string;
  readonly mcpUrl: string | null;
  readonly port: number | null;
  readonly generation: number | string | null;
}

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
  readonly prepareSpawnEnv?: (env: NodeJS.ProcessEnv) => void;
  readonly cwd?: string;
  readonly dataDir?: string;
  readonly expectedVersion?: string | null;
  readonly autoReplaceOwnerId?: string;
  readonly attachWatchMs?: number;
  readonly blockedRetryMs?: number;
  // Polled only after stdout announce so 200 comes from this host, not a prior listener.
  readonly healthUrl: (announce: HostAnnounce) => string;
  readonly output?: Writable;
  readonly log?: (line: string) => void;
  readonly onState?: (state: HostState) => void;
  readonly onHostStopped?: (state: HostState) => void;
  readonly stopGraceMs?: number;
  readonly killWaitMs?: number;
  readonly idleRetryMs?: number;
  readonly stuckRetryMs?: number;
  readonly killGroup?: (pgid: number, graceMs: number, killWaitMs?: number, options?: KillGroupOptions) => Promise<boolean>;
  readonly healthIntervalMs?: number;
  readonly readyTimeoutMs?: number;
  readonly restartDelayMs?: (attempt: number) => number;
  readonly now?: () => number;
  readonly getPasskeyBridgeConnection?: () => PasskeyBridgeConnection | null;
}

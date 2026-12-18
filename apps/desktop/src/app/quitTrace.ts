import { randomBytes } from "node:crypto";
import type { HostState } from "../hostSupervisorContract.ts";

export type QuitTraceTrigger =
  | "user"
  | "signal"
  | "update"
  | "session-end"
  | "window-all-closed"
  | "restart";

export interface QuitTraceEvent {
  readonly traceId: string;
  readonly trigger: QuitTraceTrigger;
  readonly phase: string;
  readonly elapsedMs: number;
  readonly detail?: string;
}

export interface QuitTrace {
  readonly traceId: string;
  readonly trigger: QuitTraceTrigger;
  mark(phase: string, detail?: string): QuitTraceEvent;
  snapshot(): ReadonlyArray<QuitTraceEvent>;
}

const MAX_QUIT_TRACE_EVENTS = 64;

/**
 * Structured quit-trace recorder for diagnosing desktop quit, update-relaunch, and host-stop
 * sequencing without leaking secrets or paths.
 */
export function createQuitTrace(options: {
  readonly trigger: QuitTraceTrigger;
  readonly log?: (line: string) => void;
  readonly now?: () => number;
  readonly traceId?: string;
}): QuitTrace {
  const traceId = options.traceId ?? randomBytes(4).toString("hex");
  const now = options.now ?? Date.now;
  const startedAt = now();
  const events: QuitTraceEvent[] = [];

  return {
    traceId,
    trigger: options.trigger,
    mark(phase: string, detail?: string): QuitTraceEvent {
      const elapsedMs = Math.max(0, Math.round(now() - startedAt));
      const event: QuitTraceEvent = {
        traceId,
        trigger: options.trigger,
        phase,
        elapsedMs,
        ...(detail !== undefined && detail.length > 0 ? { detail } : {}),
      };
      if (events.length >= MAX_QUIT_TRACE_EVENTS) events.shift();
      events.push(event);
      options.log?.(
        `quit-trace[${traceId}] trigger=${options.trigger} phase=${phase} elapsedMs=${elapsedMs}${detail ? ` detail=${detail}` : ""}`,
      );
      return event;
    },
    snapshot: () => [...events],
  };
}

const UNEXPECTED_STOP_PHASES = new Set<HostState["phase"]>([
  "crash-loop",
  "exited",
  "start-timeout",
  "stuck",
]);

/**
 * Decides whether a `HostState` transition should surface a `desktop-host-stopped` alert.
 * Suppresses false `desktop-host-stopped` events during intentional restarts (`restart()`,
 * `replaceAttached()`), intentional shutdown (`stopping` / `stopped`), or when transitioning
 * out of an intentional restart back to `starting`/`ready`.
 */
export function shouldEmitDesktopHostStopped(previous: HostState, next: HostState): boolean {
  if (previous.phase === next.phase) return false;
  if (next.intentionalRestart === true || previous.intentionalRestart === true) {
    if (next.phase === "restarting" || next.phase === "stopping" || next.phase === "stopped" || next.phase === "starting" || next.phase === "ready") {
      return false;
    }
  }
  if (next.phase === "stopping" || next.phase === "stopped" || next.phase === "starting" || next.phase === "ready" || next.phase === "restarting") {
    return false;
  }
  return UNEXPECTED_STOP_PHASES.has(next.phase);
}

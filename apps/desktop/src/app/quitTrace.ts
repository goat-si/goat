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
      const event: QuitTraceEvent = { traceId, trigger: options.trigger, phase, elapsedMs, ...(detail ? { detail } : {}) };
      if (events.length >= MAX_QUIT_TRACE_EVENTS) events.shift();
      events.push(event);
      options.log?.(`quit-trace[${traceId}] trigger=${options.trigger} phase=${phase} elapsedMs=${elapsedMs}${detail ? ` detail=${detail}` : ""}`);
      return event;
    },
    snapshot: () => [...events],
  };
}

const UNEXPECTED_STOP_PHASES = new Set<HostState["phase"]>(["crash-loop", "exited", "start-timeout", "stuck"]);

export function shouldEmitDesktopHostStopped(previous: HostState, next: HostState): boolean {
  if (previous.phase === next.phase || next.intentionalRestart || previous.intentionalRestart || next.intentionalStop) return false;
  if (next.phase === "stopped") return previous.phase === "ready" || previous.phase === "starting";
  return UNEXPECTED_STOP_PHASES.has(next.phase);
}

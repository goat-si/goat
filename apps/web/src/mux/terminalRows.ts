// Where the TERMINALS dock files a row (MUX-3 §3.3-§3.4): offline machines apart, exited_ok and quiet live terminals
// (no running command, 10 minutes without output, not a pane of the active Space) under Idle, exited_error kept in
// view until the person closes it. Pure.
import { terminalSidebarGroup, type TerminalUxState } from "@goat2/client";

export interface TerminalRowFacts {
  readonly live: boolean;
  readonly status: "starting" | "running" | "exited" | "error";
  readonly exitCode: number | null;
  readonly signal: number | null;
  readonly commandRunning: boolean;
  readonly lastActivityAt: number | null;
}

export function terminalRowState(facts: TerminalRowFacts, machineOffline: boolean): TerminalUxState {
  const failed = (facts.exitCode !== null && facts.exitCode !== 0) || facts.signal !== null;
  if (!facts.live || facts.status === "exited") return failed ? "exited_error" : "exited_ok";
  if (facts.status === "error") return "exited_error";
  if (machineOffline) return "host_offline";
  return "live";
}

export function classifyTerminalRow(facts: TerminalRowFacts, context: { readonly machineOffline: boolean; readonly now: number; readonly openInActiveSpace: boolean }): "active" | "idle" | "offline" {
  if (context.machineOffline) return "offline";
  return terminalSidebarGroup({
    state: terminalRowState(facts, false),
    hasRunningSubprocess: facts.commandRunning,
    lastActivityAt: facts.lastActivityAt,
    now: context.now,
    openInActiveSpace: context.openInActiveSpace,
  });
}

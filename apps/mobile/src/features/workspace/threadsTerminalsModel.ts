import type { TerminalProgramState } from "@goat2/client-runtime/state/terminal";
import type { EnvironmentId, TerminalSummary } from "@goat2/contracts";

import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";

export type TerminalStatusFilter = "all" | "needs_you" | "running" | "exited";

export interface EnrichedTerminalSummary extends TerminalSummary {
  readonly needsYou?: boolean | undefined;
  readonly programState?: TerminalProgramState | undefined;
}

export interface MachineTerminalEntry {
  readonly environmentId: EnvironmentId;
  readonly summary: EnrichedTerminalSummary;
}

export type ClassifiedTerminalStatus = "needs_you" | "running" | "exited";

export function classifyTerminalStatus(summary: EnrichedTerminalSummary): ClassifiedTerminalStatus {
  if (summary.needsYou === true || summary.programState?.state === "blocked") {
    return "needs_you";
  }
  if (
    summary.status === "exited" ||
    summary.status === "error" ||
    summary.programState?.state === "error"
  ) {
    return "exited";
  }
  return "running";
}

export function countTerminalsByStatus(terminals: ReadonlyArray<MachineTerminalEntry>): {
  readonly all: number;
  readonly needs_you: number;
  readonly running: number;
  readonly exited: number;
} {
  let needsYou = 0;
  let running = 0;
  let exited = 0;
  for (const entry of terminals) {
    const kind = classifyTerminalStatus(entry.summary);
    if (kind === "needs_you") needsYou += 1;
    else if (kind === "exited") exited += 1;
    else running += 1;
  }
  return {
    all: terminals.length,
    needs_you: needsYou,
    running,
    exited,
  };
}

export function filterTerminalsByStatus<T extends MachineTerminalEntry>(
  terminals: ReadonlyArray<T>,
  filter: TerminalStatusFilter,
): ReadonlyArray<T> {
  if (filter === "all") return terminals;
  return terminals.filter((entry) => classifyTerminalStatus(entry.summary) === filter);
}

export function terminalRowStatusBadge(
  summary: EnrichedTerminalSummary,
  gt: SafeGTFn = fallbackTranslate,
): {
  readonly kind: ClassifiedTerminalStatus;
  readonly label: string;
} {
  const kind = classifyTerminalStatus(summary);
  if (kind === "needs_you") {
    return { kind, label: gt("Needs you") };
  }
  if (kind === "exited") {
    return { kind, label: summary.status === "error" ? gt("Error") : gt("Exited") };
  }
  if (summary.programState?.state === "working" || summary.hasRunningSubprocess) {
    return { kind, label: gt("Running") };
  }
  return { kind, label: gt("Ready") };
}

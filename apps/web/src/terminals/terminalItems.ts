// One sidebar/launcher entry per listed terminal (lane T2): the row the host lists, this window's runtime facts for it
// (title, live folder, Needs-you, exit), lane T3's protocol facts when present, and its machine. Pure.
import "../i18n/groups/terminals.ts";
import { terminalTitle as resolveTerminalTitle } from "@goat2/client";
import type { MuxTerminalRow, TerminalRuntime } from "../surfaces.ts";
import { folderName } from "./terminalLocations.ts";
import type { TerminalProgramState, TerminalProtocolFacts } from "./terminalProtocol.ts";
import { terminalStatus, type TerminalListItem } from "./terminalsStatus.ts";
import type { TerminalRef } from "./terminalsWorkspace.ts";

export interface TerminalMachine {
  readonly id: string;
  readonly name: string;
  readonly offline: boolean;
}

export interface TerminalItem extends TerminalListItem {
  readonly ref: TerminalRef;
  readonly title: string;
  /** The live folder (OSC 7) when known, else the folder it started in. */
  readonly cwd: string;
  readonly folder: string;
  readonly live: boolean;
  readonly exitCode: number | null;
  readonly program: TerminalProgramState | undefined;
  readonly ownerTitle: string;
}

export const terminalItemKey = (threadKey: string, terminalId: string) => threadKey + "\n" + terminalId;

/** Sticky rename > OSC title (or the host's title when it is more than the shell's name) > shell + live folder. */
export function terminalItemTitle(row: MuxTerminalRow, runtime: Pick<TerminalRuntime, "manualTitle" | "oscTitle" | "cwd">): string {
  const shell = row.shell === null ? null : folderName(row.shell);
  const hostTitle = row.hostTitle.trim();
  return resolveTerminalTitle({
    manualTitle: runtime.manualTitle,
    processName: null,
    oscTitle: runtime.oscTitle ?? (hostTitle !== "" && hostTitle !== shell && hostTitle !== row.shell ? hostTitle : null),
    shellName: row.shell,
    liveCwd: runtime.cwd.liveCwd ?? (row.cwd || null),
  }) || row.label;
}

export function buildTerminalItem(input: {
  readonly row: MuxTerminalRow;
  readonly runtime: TerminalRuntime;
  readonly protocol: TerminalProtocolFacts;
  readonly machine: TerminalMachine;
  readonly ownerTitle: string;
}): TerminalItem {
  const { row, runtime, protocol, machine } = input;
  const cwd = runtime.cwd.liveCwd ?? (row.cwd || "~");
  const title = terminalItemTitle(row, runtime);
  const program = protocol.programState;
  const status = terminalStatus({ ...runtime, live: row.live, needsYou: runtime.needsYou !== null, machineOffline: machine.offline, programState: program });
  return {
    key: terminalItemKey(row.threadId, row.terminalId),
    machineId: machine.id,
    machineName: machine.name,
    status,
    searchText: [title, cwd, machine.name, input.ownerTitle, program?.title ?? ""].join(" "),
    ref: { threadKey: row.threadId, terminalId: row.terminalId, machineId: machine.id, cwd: row.cwd || cwd },
    title,
    cwd,
    folder: folderName(cwd),
    live: row.live,
    exitCode: runtime.exitCode,
    program,
    ownerTitle: input.ownerTitle,
  };
}

export type ProgramLabelKey =
  | "terminals.program.blocked"
  | "terminals.program.blockedPermission"
  | "terminals.program.blockedQuestion"
  | "terminals.program.blockedAuth"
  | `terminals.program.${Exclude<TerminalProgramState["state"], "blocked">}`;

/** The translation key of a program's own state label (OSC 7501), or null when the program reports none. */
export function programLabelKey(program: TerminalProgramState | undefined): ProgramLabelKey | null {
  if (!program) return null;
  if (program.state === "blocked") {
    if (program.blockedKind === "permission") return "terminals.program.blockedPermission";
    if (program.blockedKind === "question") return "terminals.program.blockedQuestion";
    if (program.blockedKind === "auth") return "terminals.program.blockedAuth";
    return "terminals.program.blocked";
  }
  return `terminals.program.${program.state}`;
}

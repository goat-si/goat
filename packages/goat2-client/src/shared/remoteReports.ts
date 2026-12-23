// Parity-Pair: crates/goat2-client-core/src/internal_delivery/remote_reports.rs
// Parses the `<remote_reports>` frames a host puts into a launcher's thread when a thread it launched reports back
// (goat2-host-core mcp/remote_dispatch/framing.rs frame_remote_report_block, core/instructions.rs frame_remote_reports).
// The frame is written for the agent: an XML-like wrapper, a preamble, a correlation id and a notice that the text is
// quoted data. People see none of that; clients draw each report as a card from what this returns.
// Pure text helpers only, safe for Hermes and the web alike.

import { replaceRemoteReportLinks, trimRemoteReportBody } from "./remoteReportsLinear.ts";

export type RemoteReportStatus = "completed" | "progress" | "needs_input" | "failed" | "unknown";

export interface RemoteReport {
  /** The report's sequence number when the frame carries one. */
  readonly sequence: number | null;
  /** The reporting thread's id on its own machine; null when the frame names only the machine. */
  readonly threadId: string | null;
  /** The machine the report came from, as the host named it (`cc-05`, `mac-studio`); null when unnamed. */
  readonly machine: string | null;
  readonly status: RemoteReportStatus;
  /** The status as written, for an unknown one. */
  readonly statusText: string;
  /** GOAT observed the outcome itself (the agent did not report it). */
  readonly observedByGoat: boolean;
  /** The quoted report text, unquoted. */
  readonly body: string;
}

export interface RemoteReportsMessage {
  readonly reports: ReadonlyArray<RemoteReport>;
  /** Text outside every frame (normally empty). */
  readonly outside: string;
}

const OPEN = "<remote_reports>";
const CLOSE = "</remote_reports>";
const NOTICE_PREFIX = "The following is quoted remote data";
const PREAMBLE_PREFIX = "Reports from threads this thread launched";
const LITERAL = String.raw`"(?:[^"\\]|\\.)*"`;
const OBSERVED = String.raw`( \(observed by GOAT\))?`;
const HEADER_WITH_THREAD = new RegExp(
  String.raw`^Report(?: (\d+))? from thread (${LITERAL}) on (${LITERAL}) \[(${LITERAL})\]: ([A-Za-z_-]+)${OBSERVED}\s*$`,
);
const HEADER_MACHINE_ONLY = new RegExp(
  String.raw`^Report(?: (\d+))? from a thread on (${LITERAL}) \[(${LITERAL})\]: (${LITERAL}|[A-Za-z_-]+)${OBSERVED}\s*$`,
);
const LEGACY_LINE = /^Thread (\S+) \(([A-Za-z_-]+)\): ?(.*)$/;

function literal(raw: string): string {
  try {
    const value: unknown = JSON.parse(raw);
    return typeof value === "string" ? value : "";
  } catch {
    return raw.replace(/^"|"$/g, "");
  }
}

export function normalizeRemoteReportStatus(raw: string): RemoteReportStatus {
  switch (raw.trim().toLowerCase().replace(/-/g, "_")) {
    case "completed":
    case "complete":
    case "done":
    case "succeeded":
      return "completed";
    case "progress":
    case "in_progress":
    case "running":
      return "progress";
    case "needs_input":
    case "question":
    case "waiting":
      return "needs_input";
    case "failed":
    case "error":
    case "stopped":
      return "failed";
    default:
      return "unknown";
  }
}

interface Draft {
  sequence: number | null;
  threadId: string | null;
  machine: string | null;
  statusText: string;
  observedByGoat: boolean;
  lines: string[];
}

function finish(draft: Draft): RemoteReport {
  return {
    sequence: draft.sequence,
    threadId: draft.threadId,
    machine: draft.machine,
    status: normalizeRemoteReportStatus(draft.statusText),
    statusText: draft.statusText,
    observedByGoat: draft.observedByGoat,
    body: trimRemoteReportBody(draft.lines.join("\n")),
  };
}

function headerDraft(line: string): Draft | null {
  const withThread = HEADER_WITH_THREAD.exec(line);
  if (withThread) {
    return {
      sequence: withThread[1] ? Number(withThread[1]) : null,
      threadId: literal(withThread[2] ?? "") || null,
      machine: literal(withThread[3] ?? "") || null,
      statusText: withThread[5] ?? "",
      observedByGoat: withThread[6] !== undefined,
      lines: [],
    };
  }
  const machineOnly = HEADER_MACHINE_ONLY.exec(line);
  if (machineOnly) {
    const kind = machineOnly[4] ?? "";
    return {
      sequence: machineOnly[1] ? Number(machineOnly[1]) : null,
      threadId: null,
      machine: literal(machineOnly[2] ?? "") || null,
      statusText: kind.startsWith('"') ? literal(kind) : kind,
      observedByGoat: machineOnly[5] !== undefined,
      lines: [],
    };
  }
  const legacy = LEGACY_LINE.exec(line);
  if (legacy) {
    return {
      sequence: null,
      threadId: legacy[1] ?? null,
      machine: null,
      statusText: legacy[2] ?? "",
      observedByGoat: false,
      lines: legacy[3] ? [legacy[3]] : [],
    };
  }
  return null;
}

function parseBlock(inner: string, reports: RemoteReport[]): void {
  let current: Draft | null = null;
  const orphan: string[] = [];
  for (const rawLine of inner.replace(/\r\n?/g, "\n").split("\n")) {
    const line = rawLine.trimEnd();
    const trimmed = line.trim();
    if (trimmed.startsWith(NOTICE_PREFIX) || trimmed.startsWith(PREAMBLE_PREFIX)) continue;
    const header = headerDraft(trimmed);
    if (header) {
      if (current) reports.push(finish(current));
      current = header;
      continue;
    }
    const quoted = /^\s*> ?(.*)$/.exec(line);
    const text = quoted ? (quoted[1] ?? "") : line;
    if (current) current.lines.push(text);
    else orphan.push(text);
  }
  if (current) reports.push(finish(current));
  // A frame with text but no header still reads as one report, never as raw markup.
  if (current === null && orphan.join("\n").trim().length > 0) {
    reports.push(
      finish({ sequence: null, threadId: null, machine: null, statusText: "", observedByGoat: false, lines: orphan }),
    );
  }
}

/** The reports in a message that starts with a `<remote_reports>` frame; null for any other message. */
export function parseRemoteReports(text: string): RemoteReportsMessage | null {
  if (!text.trimStart().startsWith(OPEN)) return null;
  const reports: RemoteReport[] = [];
  const outside: string[] = [];
  let cursor = 0;
  while (cursor < text.length) {
    const open = lineTagIndex(text, OPEN, cursor);
    if (open === -1) {
      outside.push(text.slice(cursor));
      break;
    }
    outside.push(text.slice(cursor, open));
    const bodyStart = open + OPEN.length;
    const close = lineTagIndex(text, CLOSE, bodyStart);
    parseBlock(text.slice(bodyStart, close === -1 ? text.length : close), reports);
    cursor = close === -1 ? text.length : close + CLOSE.length;
  }
  if (reports.length === 0) return null;
  return { reports, outside: outside.join("\n").trim() };
}

/**
 * Where `tag` next starts a line at or after `from` (leading spaces allowed) or ends the text; -1 when it does not.
 * The host quotes every remote line with `> `, so a closing tag inside a report never starts a line and never ends
 * the frame early.
 */
function lineTagIndex(text: string, tag: string, from: number): number {
  let index = text.indexOf(tag, from);
  while (index !== -1) {
    let lineStart = index;
    while (lineStart > 0 && (text[lineStart - 1] === " " || text[lineStart - 1] === "\t")) lineStart -= 1;
    if (lineStart === 0 || text[lineStart - 1] === "\n" || lineStart === from) return index;
    // `<remote_reports>text</remote_reports>` on one line: a closer that ends the message on the opener's own line.
    if (!text.slice(from, index).includes("\n") && text.slice(index + tag.length).trim().length === 0) return index;
    index = text.indexOf(tag, index + tag.length);
  }
  return -1;
}

/** One or two lines of plain text from a report body for the collapsed card. */
export function remoteReportPreview(body: string, maxChars = 160): string {
  const plain = body
    .split("\n")
    .map((line) => {
      const withoutMarkers = line
        .replace(/^\s{0,3}(?:#{1,6}\s+|[-*+]\s+|\d+[.)]\s+|>\s?)/, "")
        .replace(/\*\*|__|`/g, "");
      return replaceRemoteReportLinks(withoutMarkers, (label) => label).trim();
    })
    .filter((line) => line.length > 0)
    .join(" ");
  if (plain.length <= maxChars) return plain;
  return `${plain.slice(0, maxChars - 1).trimEnd()}…`;
}

/** A short stand-in for a thread with no known title: `thr_1f27…8dbf`. */
export function shortThreadIdLabel(threadId: string): string {
  return threadId.length <= 14 ? threadId : `${threadId.slice(0, 8)}…${threadId.slice(-4)}`;
}

export interface RemoteReportCandidate {
  /** The thread's id on its own machine. */
  readonly threadId: string;
  /** The machine it runs on, as that machine is named; null for this client's own machine. */
  readonly machineName: string | null;
}

/**
 * The held thread a report came from: the thread with the report's id on the machine the report names, else the one
 * held thread with that id on this client's own machine (its threads carry no machine). A thread here matches only a
 * report naming no machine or a machine this client does not know as another one: every machine a held thread runs on
 * is another machine, as is each of \`otherMachineNames\` (fleet or linked machines). A holder on another named
 * machine, or two holders: null, so the card never opens the wrong one.
 */
export function findRemoteReportSource<T>(
  candidates: Iterable<T>,
  report: Pick<RemoteReport, "threadId" | "machine">,
  describe: (candidate: T) => RemoteReportCandidate,
  otherMachineNames: ReadonlyArray<string> = [],
): T | null {
  if (report.threadId === null) return null;
  const machine = report.machine?.trim().toLowerCase() ?? null;
  const described = [...candidates].map((candidate) => ({ candidate, ...describe(candidate) }));
  const others = new Set(otherMachineNames.map((name) => name.trim().toLowerCase()));
  for (const entry of described) if (entry.machineName !== null) others.add(entry.machineName.trim().toLowerCase());
  const namesThisMachine = machine === null || !others.has(machine);
  const sameId: T[] = [];
  for (const entry of described) {
    if (entry.threadId !== report.threadId) continue;
    if (entry.machineName === null) {
      if (namesThisMachine) sameId.push(entry.candidate);
    } else if (machine === null) {
      sameId.push(entry.candidate);
    } else if (entry.machineName.trim().toLowerCase() === machine) {
      return entry.candidate;
    }
  }
  return sameId.length === 1 ? (sameId[0] ?? null) : null;
}

/** Whether a report names one of the machines this client knows as other than its own. */
export function remoteReportNamesOtherMachine(
  report: Pick<RemoteReport, "machine">,
  otherMachineNames: ReadonlyArray<string>,
): boolean {
  const machine = report.machine?.trim().toLowerCase();
  return machine !== undefined && otherMachineNames.some((name) => name.trim().toLowerCase() === machine);
}

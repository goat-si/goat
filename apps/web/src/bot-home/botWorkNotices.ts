// The lines the host writes on a bot thread when a worker or a scheduled task ends and the bot has not reported it itself
// (goat2-host-bot guards/promise_and_reports.rs, goat2-host-scheduler runner/watch.rs). They are not the bot's words, so the
// bot chat folds them (botChatRows.ts). A current host names the work (`work`). An older line is only text: it counts as a
// result when it repeats a report of the same log or starts with the title of one of the bot's workers. Any doubt leaves the
// line a message, because hiding an answer is worse than showing a raw line.
import type { NotifiedWork } from "@goat2/contracts-rs";
import type { LogLine } from "../host/wire.ts";
import { redactText } from "@goat2/secret-redaction";
import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import { isSuppressedBotAssistantReply, sanitizeBotAssistantText } from "./botReplySanitizer.ts";

export type BotWorkState = "done" | "failed" | "stopped" | "ended";

export interface BotWorkNotice {
  /** The message id the line has in the timeline (projectThread.ts). */
  readonly messageId: string;
  /** Lines with the same key are about the same work. */
  readonly workKey: string;
  readonly title: string;
  readonly state: BotWorkState;
  /** Everything the worker reported, as Markdown; "" when it said nothing. */
  readonly report: string;
  /** What the worker asks the person, on one line; null when it asks nothing. */
  readonly ask: string | null;
  readonly threadId: string | null;
  readonly at: string;
}

/** The results of one piece of work that stand together: the newest, and the ones before it. */
export interface BotWorkItem {
  readonly latest: BotWorkNotice;
  readonly earlier: readonly BotWorkNotice[];
}

type Notified = Extract<LogLine, { type: "user.notified" }>;
type Reported = Extract<LogLine, { type: "child.reported" }>;
export type WorkTitles = Readonly<Record<string, { readonly title: string }>>;

// format_child_fallback cuts the title and the report to these many characters.
const TITLE_CHARS = 80;
const REPORT_CHARS = 240;
/** The host waits two minutes for the bot, and longer while it still writes. */
const REPORT_WINDOW_MS = 30 * 60_000;
const CLOCK_SLACK_MS = 60_000;
/** The longest state word between a title and its report. */
const STATE_CHARS = 24;

const STATE_WORD = { done: "finished", failed: "failed", stopped: "stopped", ended: "ended" } as const satisfies Record<BotWorkState, string>;
const SCHEDULE_LINE = /^Scheduled task '(.+?)' (?:completed\.|failed: ([\s\S]*))$/;
/** The line a worker ends with when it needs the person (goat2-host-ports bot/empty_prompt.rs). */
const ASK_LINE = /^[\s>*-]*[*_`]*(?:needs[ _]input|입력 필요)[*_`]*\s*[:：][*_`]*(.*)$/i;
const ASKS_NOTHING = new Set(["", "none", "no", "nothing", "n/a", "na", "-", "없음", "없습니다", "없어요"]);

export function workState(status: string): BotWorkState {
  switch (status) {
    case "completed": return "done";
    case "failed": return "failed";
    case "interrupted":
    case "interrupted_by_restart": return "stopped";
    default: return "ended";
  }
}

/** Cut as the host does it: by whole characters, the last one replaced. */
function clip(text: string, max: number): string {
  const chars = Array.from(text);
  return chars.length <= max ? text : chars.slice(0, max - 1).join("") + "…";
}

function askOf(line: string): string | null {
  const match = ASK_LINE.exec(line);
  return match ? (match[1] ?? "").trim() : null;
}

const asksNothing = (ask: string) => ASKS_NOTHING.has(ask.replace(/[*_().`\s]/g, "").toLowerCase());

/** The report without a closing "NEEDS INPUT: none", and what it asks. */
function readReport(text: string): { readonly report: string; readonly ask: string | null } {
  const lines = text.trim().split("\n");
  let ask: string | null = null;
  const kept = lines.filter((line) => {
    const found = askOf(line);
    if (found === null) return true;
    if (asksNothing(found)) return false;
    ask ??= found;
    return true;
  });
  return { report: kept.join("\n").trim(), ask };
}

/** The words after "title state: ", whatever language the state is in. */
function afterHead(text: string, title: string): string {
  const head = [title, clip(title, TITLE_CHARS)].find((candidate) => candidate !== "" && text.startsWith(candidate));
  if (head === undefined) return text;
  const rest = text.slice(head.length);
  const colon = rest.indexOf(": ");
  if (colon >= 0 && colon <= STATE_CHARS) return rest.slice(colon + 2);
  return rest.length <= STATE_CHARS ? "" : text;
}

const redacted = new WeakMap<Reported, string>();
/** The log keeps a report as the worker wrote it. The host redacts the line it writes from it, so the whole report is redacted too. */
function reportText(report: Reported): string {
  let text = redacted.get(report);
  if (text === undefined) redacted.set(report, (text = redactText(report.summary)));
  return text;
}

/** What the person can read of the result: the worker's whole report, or the line's own words when it left none. */
function wholeReport(report: Reported | undefined, words: string): string {
  const summary = report ? reportText(report).trim() : "";
  return summary === "" || isSuppressedBotAssistantReply(summary) ? words : summary;
}

function notice(line: Notified, work: Pick<BotWorkNotice, "workKey" | "title" | "state" | "threadId">, text: string): BotWorkNotice {
  // A link in a title shows as its label: the title is one plain line.
  const title = work.title.includes("](") ? goatBotPreviewText(work.title) : work.title;
  return { messageId: `notify:${line.seq}`, at: line.at, ...work, title, ...readReport(sanitizeBotAssistantText(text)) };
}

function namedNotice(line: Notified, work: NotifiedWork, reports: readonly Reported[]): BotWorkNotice | null {
  const state = workState(work.state);
  if (work.kind === "schedule") {
    const words = SCHEDULE_LINE.exec(line.text);
    return notice(line, { workKey: `task:${work.taskId ?? work.title}`, title: work.title, state, threadId: work.threadId ?? null }, words ? words[2] ?? "" : line.text);
  }
  if (work.kind !== "child") return null;
  const threadId = work.threadId ?? null;
  const report = reports.findLast((r) => r.childThreadId === threadId && (work.runId === undefined || r.childRunId === null || r.childRunId === work.runId));
  return notice(line, { workKey: threadId === null ? `title:${work.title}` : `thread:${threadId}`, title: work.title, state, threadId }, wholeReport(report, afterHead(line.text, work.title)));
}

/** The title in "title state: words" when the line repeats this report, else null. */
function titleBefore(text: string, report: Reported): string | null {
  const state = STATE_WORD[workState(report.status)];
  const said = reportText(report).trimEnd();
  const lastBreak = said.lastIndexOf("\n");
  const footer = askOf(said.slice(lastBreak + 1));
  const candidates = footer !== null && asksNothing(footer) ? [said, said.slice(0, Math.max(lastBreak, 0)).trimEnd()] : [said];
  for (const words of candidates) {
    const tail = words === "" ? ` ${state}.` : ` ${state}: ${clip(words, REPORT_CHARS)}`;
    if (!text.endsWith(tail)) continue;
    const title = text.slice(0, -tail.length).trim();
    if (title !== "" && Array.from(title).length <= TITLE_CHARS) return title;
  }
  return null;
}

/** A line of a host that does not name the work. */
function textNotice(line: Notified, reports: readonly Reported[], used: Set<number>, titles: WorkTitles): BotWorkNotice | null {
  const schedule = SCHEDULE_LINE.exec(line.text);
  if (schedule) {
    const title = schedule[1] ?? "";
    return notice(line, { workKey: `task:${title}`, title, state: schedule[2] === undefined ? "done" : "failed", threadId: null }, schedule[2] ?? "");
  }
  const at = Date.parse(line.at);
  const matches = reports.flatMap((report) => {
    const age = at - Date.parse(report.at);
    if (used.has(report.seq) || age < -CLOCK_SLACK_MS || age > REPORT_WINDOW_MS) return [];
    const title = titleBefore(line.text, report);
    return title === null ? [] : [{ report, title }];
  });
  const first = matches[0];
  if (first !== undefined) {
    // Two workers can report the same words: then only a known title says whose line this is.
    const named = matches.filter(({ report, title }) => { const known = titles[report.childThreadId]?.title; return known !== undefined && clip(known, TITLE_CHARS) === title; });
    const sure = named.length === 1 ? named[0] : matches.length === 1 ? first : undefined;
    if (sure) used.add(sure.report.seq);
    const threadId = sure?.report.childThreadId ?? null;
    return notice(line, { workKey: threadId === null ? `title:${first.title}` : `thread:${threadId}`, title: first.title, state: workState(first.report.status), threadId }, wholeReport(first.report, ""));
  }
  // The report stands in a page that is not loaded: the title of one of the bot's own workers still says what the line is.
  for (const [threadId, { title: known }] of Object.entries(titles)) {
    const title = clip(known, TITLE_CHARS);
    if (title.trim() === "" || !line.text.startsWith(title + " ")) continue;
    const rest = line.text.slice(title.length + 1);
    const state = (Object.keys(STATE_WORD) as BotWorkState[]).find((key) => rest === `${STATE_WORD[key]}.` || rest.startsWith(`${STATE_WORD[key]}: `));
    if (state) return notice(line, { workKey: `thread:${threadId}`, title, state, threadId }, rest.slice(STATE_WORD[state].length + 1).trim());
  }
  return null;
}

/** The host's work results in a bot thread's log, by the message id their lines have in the timeline. */
export function botWorkNotices(lines: readonly LogLine[], titles: WorkTitles = {}): ReadonlyMap<string, BotWorkNotice> {
  const found = new Map<string, BotWorkNotice>();
  const reports: Reported[] = [];
  const used = new Set<number>();
  for (const line of lines) {
    if (line.type === "child.reported") reports.push(line);
    if (line.type !== "user.notified" || line.kind !== "result") continue;
    const result = line.work ? namedNotice(line, line.work, reports) : line.source === "fallback" ? textNotice(line, reports, used, titles) : null;
    if (result) found.set(result.messageId, result);
  }
  return found;
}

/** One item for each piece of work, in the order the work first shows. */
export function botWorkItems(notices: readonly BotWorkNotice[]): BotWorkItem[] {
  const byWork = new Map<string, BotWorkNotice[]>();
  for (const result of notices) {
    const same = byWork.get(result.workKey);
    if (same) same.push(result);
    else byWork.set(result.workKey, [result]);
  }
  return [...byWork.values()].flatMap((same) => { const latest = same.at(-1); return latest ? [{ latest, earlier: same.slice(0, -1) }] : []; });
}

export function sameWorkNotices(a: readonly BotWorkNotice[], b: readonly BotWorkNotice[]): boolean {
  return a.length === b.length && a.every((x, i) => {
    const y = b[i];
    return y !== undefined && (x === y || (x.messageId === y.messageId && x.workKey === y.workKey && x.title === y.title && x.state === y.state && x.report === y.report && x.threadId === y.threadId));
  });
}


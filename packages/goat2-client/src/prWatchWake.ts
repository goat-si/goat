// Reads the pull request watch updates goat2-host-core sends into a thread (core/pr_watch.rs, the single update,
// the merged/closed notice; core/pr_watch/batch.rs, several updates in one input) so the clients can draw them as one
// quiet event row instead of a person's message. The host stores them as plain text input (InputSource::System, client
// request id "pr-watch:..."), and a thread replayed from a checkpoint keeps only the text, so the text is the source.
// Pure and Hermes-safe (the phone loads it): plain RegExp, no Intl, no URL statics, no newer Array methods.

export type PrWatchStatus =
  | "merged"
  | "closed"
  | "checks_failed"
  | "conflict"
  | "queue_removed"
  | "rebase"
  | "approval"
  | "comment"
  | "checks_passed"
  | "no_checks"
  | "other";

export interface PrWatchDetail {
  /** A failing check ("name (required)") or a comment ("login: body"), without its link. */
  readonly text: string;
  readonly url?: string;
}

export interface PrWatchEvent {
  readonly kind: Exclude<PrWatchStatus, "merged" | "closed">;
  /** Checks that passed, failing checks, new comments or workflow runs awaiting approval. */
  readonly count?: number;
  /** Short commit the checks ran on. */
  readonly commit?: string;
  /** Base branch of a conflict or a rebase. */
  readonly base?: string;
  /** The host's own words, for an event this client does not know. */
  readonly text?: string;
  readonly details: ReadonlyArray<PrWatchDetail>;
  /** Kept from an earlier update as context. */
  readonly earlier: boolean;
}

export interface PrWatchItem {
  readonly number: number;
  readonly url: string;
  /** Merged or closed, else the most pressing new event. */
  readonly status: PrWatchStatus;
  readonly events: ReadonlyArray<PrWatchEvent>;
  /** GOAT no longer watches this pull request. */
  readonly stoppedWatching: boolean;
}

export interface PrWatchWake {
  readonly items: ReadonlyArray<PrWatchItem>;
}

export type PrWatchSummary =
  | { readonly kind: "single"; readonly item: PrWatchItem }
  | {
      readonly kind: "batch";
      readonly total: number;
      /** Pull requests by status, in the order each status first appears. */
      readonly groups: ReadonlyArray<{ readonly status: PrWatchStatus; readonly numbers: ReadonlyArray<number> }>;
    };

const BATCH_HEADER = /^Updates on (\d+) pull requests GOAT is watching for you, oldest first:$/;
const UPDATE_HEADER = /^Update on pull request #(\d+) \((\S+)\), which GOAT is watching for you:$/;
const TERMINAL_HEADER = /^Pull request #(\d+) \((\S+)\) was (merged|closed), so GOAT stopped watching it\.$/;
/** Both closing notes (one PR, several PRs) start with this sentence and run to the end of the text. */
const INSTRUCTIONS = "Look into each item and act on it as your task requires.";
const EXHAUSTED =
  "GOAT stopped watching after 10 comment-only updates in a row. Call goat_pull_request_watch to watch it again.";
const EARLIER = "Earlier watch events retained as context:";
const TRAILING_URL = /^([\s\S]*?)\s+(https?:\/\/\S+)$/;

const PRIORITY: ReadonlyArray<PrWatchEvent["kind"]> = [
  "checks_failed",
  "conflict",
  "queue_removed",
  "rebase",
  "approval",
  "comment",
  "checks_passed",
  "no_checks",
  "other",
];

interface Draft {
  kind: PrWatchEvent["kind"];
  count?: number;
  commit?: string;
  base?: string;
  text?: string;
  details: string[];
  earlier: boolean;
}

function classify(line: string, earlier: boolean): Draft {
  const base = { details: [], earlier };
  let m = /^Checks failed(?: on ([0-9a-f]+))?:$/.exec(line);
  if (m) return { ...base, kind: "checks_failed", ...(m[1] ? { commit: m[1] } : {}) };
  m = /^All (\d+) (?:required )?checks? passed(?: on ([0-9a-f]+))?\.$/.exec(line);
  if (m) return { ...base, kind: "checks_passed", count: Number(m[1]), ...(m[2] ? { commit: m[2] } : {}) };
  m = /^(\d+) new comments?:$/.exec(line);
  if (m) return { ...base, kind: "comment", count: Number(m[1]) };
  m = /^The branch now conflicts with (.+)\.$/.exec(line);
  if (m) return { ...base, kind: "conflict", base: m[1] ?? "" };
  m = /^The branch requires a rebase onto (.+)\.$/.exec(line);
  if (m) return { ...base, kind: "rebase", base: m[1] ?? "" };
  if (line.startsWith("It was removed from the merge queue without merging")) {
    return { ...base, kind: "queue_removed", text: line };
  }
  m = /^(\d+) workflow runs? (?:is|are) awaiting approval\.$/.exec(line);
  if (m) return { ...base, kind: "approval", count: Number(m[1]) };
  m = /^No checks have reported(?: on ([0-9a-f]+))?/.exec(line);
  if (m) return { ...base, kind: "no_checks", text: line, ...(m[1] ? { commit: m[1] } : {}) };
  return { ...base, kind: "other", text: line };
}

function detail(raw: string): PrWatchDetail {
  const trimmed = raw.trim();
  const m = TRAILING_URL.exec(trimmed);
  return m ? { text: (m[1] ?? "").trim(), url: m[2] ?? "" } : { text: trimmed };
}

function finish(draft: Draft): PrWatchEvent {
  const details = draft.details.map(detail);
  return {
    kind: draft.kind,
    ...(draft.kind === "checks_failed" ? { count: details.length } : draft.count === undefined ? {} : { count: draft.count }),
    ...(draft.commit === undefined ? {} : { commit: draft.commit }),
    ...(draft.base === undefined ? {} : { base: draft.base }),
    ...(draft.text === undefined ? {} : { text: draft.text }),
    details,
    earlier: draft.earlier,
  };
}

/** The pull request watch update in a thread input's text, or null when the text is anything else. */
export function parsePrWatchWake(text: string): PrWatchWake | null {
  let body = text.replace(/\r\n?/g, "\n").trim();
  const instructions = body.indexOf(INSTRUCTIONS);
  if (instructions !== -1) body = body.slice(0, instructions);
  const lines = body.split("\n");
  let start = 0;
  if (BATCH_HEADER.test(lines[0] ?? "")) start = 1;
  else if (!UPDATE_HEADER.test(lines[0] ?? "") && !TERMINAL_HEADER.test(lines[0] ?? "")) return null;

  const items: Array<{ number: number; url: string; terminal: "merged" | "closed" | null; events: Draft[]; stopped: boolean; earlier: boolean }> = [];
  for (const line of lines.slice(start)) {
    const header = UPDATE_HEADER.exec(line) ?? TERMINAL_HEADER.exec(line);
    if (header) {
      items.push({
        number: Number(header[1]),
        url: header[2] ?? "",
        terminal: header[3] === "merged" || header[3] === "closed" ? header[3] : null,
        events: [],
        stopped: header[3] !== undefined,
        earlier: false,
      });
      continue;
    }
    const item = items[items.length - 1];
    if (item === undefined) {
      if (line.trim() === "") continue;
      return null;
    }
    const last = item.events[item.events.length - 1];
    if (line.trim() === EXHAUSTED) {
      item.stopped = true;
    } else if (line.startsWith("  - ")) {
      if (last === undefined) return null;
      last.details.push(line.slice(4));
    } else if (line.startsWith("- ")) {
      const event = line.slice(2).trim();
      if (event === EARLIER) item.earlier = true;
      else item.events.push(classify(event, item.earlier));
    } else if (last !== undefined && last.details.length > 0) {
      // A comment body can run over several lines; its link follows its last line.
      last.details[last.details.length - 1] += `\n${line}`;
    } else if (line.trim() !== "") {
      return null;
    }
  }
  if (items.length === 0) return null;
  if (items.some((item) => item.terminal === null && item.events.length === 0 && !item.stopped)) return null;
  return {
    items: items.map((item) => {
      const events = item.events.map(finish);
      const fresh = events.filter((event) => !event.earlier);
      const status: PrWatchStatus =
        item.terminal ??
        PRIORITY.find((kind) => fresh.some((event) => event.kind === kind)) ??
        events[0]?.kind ??
        "other";
      return { number: item.number, url: item.url, status, events, stoppedWatching: item.stopped };
    }),
  };
}

/** What the collapsed row says: one pull request's status, or several grouped by status. */
export function summarizePrWatchWake(wake: PrWatchWake): PrWatchSummary {
  const [only] = wake.items;
  if (wake.items.length === 1 && only !== undefined) return { kind: "single", item: only };
  const groups: Array<{ status: PrWatchStatus; numbers: number[] }> = [];
  for (const item of wake.items) {
    const group = groups.find((candidate) => candidate.status === item.status);
    if (group) group.numbers.push(item.number);
    else groups.push({ status: item.status, numbers: [item.number] });
  }
  return { kind: "batch", total: wake.items.length, groups };
}

/** The new events of an item, most pressing first (the collapsed row of a single pull request names them). */
export function freshPrWatchEvents(item: PrWatchItem): ReadonlyArray<PrWatchEvent> {
  return item.events
    .filter((event) => !event.earlier)
    .slice()
    .sort((a, b) => PRIORITY.indexOf(a.kind) - PRIORITY.indexOf(b.kind));
}

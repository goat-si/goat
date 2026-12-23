// Parity-Pair: crates/goat2-client-core/src/internal_delivery/wakes.rs
// Reads the pull request watch updates goat2-host-core sends into a thread (core/pr_watch.rs: the single update, the
// merged/closed notice; core/pr_watch/reads.rs: the stop after repeated read failures; core/pr_watch/batch.rs: several
// updates in one input) so the clients can draw them as one quiet event row instead of a person's message. The host
// stores them as plain system input (InputSource::System, client request id "pr-watch:..."), and a thread replayed from
// a checkpoint keeps only the text, so the text is the source; callers only pass messages GOAT itself created.
// Comment bodies and merge queue reasons are other people's text: they stay opaque, and a line inside them is read as
// structure only where the host's own format leaves no other reading.
// Pure and Hermes-safe (the phone loads it): plain RegExp, no Intl, no URL statics, no newer Array or String methods.

export type PrWatchStatus =
  | "merged"
  | "closed"
  | "stopped"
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
  /** A failing check ("name (required)"), a comment ("login: body") or a merge queue reason, without its link. */
  readonly text: string;
  readonly url?: string;
}

export interface PrWatchEvent {
  readonly kind: Exclude<PrWatchStatus, "merged" | "closed" | "stopped">;
  /** Checks that passed, failing checks, new comments, workflow runs awaiting approval, or minutes without checks. */
  readonly count?: number;
  /** Only the required checks were counted. */
  readonly required?: boolean;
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
  /** Merged or closed, else the most pressing new event, else "stopped" when GOAT gave up watching. */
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
const READ_FAILED =
  /^GOAT stopped watching pull request #(\d+) \((\S+)\) because it failed to read it from the host \d+ times in a row\. Check it yourself, and call goat_pull_request_watch only if it is still open\.$/;
/** The closing notes (core/pr_watch.rs PROGRESS_NOTE, core/pr_watch/batch.rs compose); only ever at the very end. */
const PROGRESS_NOTE =
  "Look into each item and act on it as your task requires. This PR stays linked and watched, so do not link, watch, or list it again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch first so the thread returns to their inbox.";
const BATCH_NOTE =
  "Look into each item and act on it as your task requires. These PRs stay linked and watched, so do not link, watch, or list them again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch for each watched PR first so the thread returns to their inbox.";
const EXHAUSTED =
  "GOAT stopped watching after 10 comment-only updates in a row. Call goat_pull_request_watch to watch it again.";
const EARLIER = "Earlier watch events retained as context:";
const OMITTED = "Earlier retained watch events were omitted after reaching the limit.";
const QUEUE_REMOVED = /^It was removed from the merge queue without merging(?:: ([\s\S]*))?\.$/;
const TRAILING_URL = /^([\s\S]*?)\s+(https?:\/\/\S+)$/;
/** A comment detail line: "  - login: body" (a login has no spaces). */
const COMMENT_START = /^ {2}- [^\s:]+: /;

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
  required?: boolean;
  commit?: string;
  base?: string;
  text?: string[];
  details: string[][];
  earlier: boolean;
}

interface ItemDraft {
  number: number;
  url: string;
  terminal: "merged" | "closed" | null;
  events: Draft[];
  stopped: boolean;
  earlier: boolean;
}

function classify(line: string, earlier: boolean): Draft {
  const base = { details: [], earlier };
  let m = /^Checks failed(?: on ([0-9A-Za-z]+))?:$/.exec(line);
  if (m) return { ...base, kind: "checks_failed", ...(m[1] ? { commit: m[1] } : {}) };
  m = /^All (\d+) (required )?checks? passed(?: on ([0-9A-Za-z]+))?\.$/.exec(line);
  if (m) {
    return {
      ...base,
      kind: "checks_passed",
      count: Number(m[1]),
      ...(m[2] ? { required: true } : {}),
      ...(m[3] ? { commit: m[3] } : {}),
    };
  }
  m = /^(\d+) new comments?:$/.exec(line);
  if (m) return { ...base, kind: "comment", count: Number(m[1]) };
  m = /^The branch now conflicts with (.+)\.$/.exec(line);
  if (m) return { ...base, kind: "conflict", base: m[1] ?? "" };
  m = /^The branch requires a rebase onto (.+)\.$/.exec(line);
  if (m) return { ...base, kind: "rebase", base: m[1] ?? "" };
  if (line.indexOf("It was removed from the merge queue without merging") === 0) {
    return { ...base, kind: "queue_removed", text: [line] };
  }
  m = /^(\d+) workflow runs? (?:is|are) awaiting approval\.$/.exec(line);
  if (m) return { ...base, kind: "approval", count: Number(m[1]) };
  m = /^No checks have reported(?: on ([0-9A-Za-z]+))? after (\d+) minutes?\./.exec(line);
  if (m) return { ...base, kind: "no_checks", count: Number(m[2]), ...(m[1] ? { commit: m[1] } : {}) };
  return { ...base, kind: "other", text: [line] };
}

/** Whether a "- ..." line inside a comment body is the host's next event rather than a list in the comment. */
function isHostEvent(line: string): boolean {
  return line === EARLIER || line === OMITTED || classify(line, false).kind !== "other";
}

function detail(raw: string): PrWatchDetail {
  const trimmed = raw.trim();
  const m = TRAILING_URL.exec(trimmed);
  return m ? { text: (m[1] ?? "").trim(), url: m[2] ?? "" } : { text: trimmed };
}

function finish(draft: Draft): PrWatchEvent {
  let details = draft.details.map((parts) => detail(parts.join("")));
  let text = draft.text?.join("");
  if (draft.kind === "queue_removed" && text !== undefined) {
    const reason = QUEUE_REMOVED.exec(text.trim())?.[1]?.trim();
    details = reason ? [{ text: reason }] : [];
    text = undefined;
  }
  return {
    kind: draft.kind,
    ...(draft.kind === "checks_failed" ? { count: details.length } : draft.count === undefined ? {} : { count: draft.count }),
    ...(draft.required ? { required: true } : {}),
    ...(draft.commit === undefined ? {} : { commit: draft.commit }),
    ...(draft.base === undefined ? {} : { base: draft.base }),
    ...(text === undefined ? {} : { text }),
    details,
    earlier: draft.earlier,
  };
}

function stripSuffix(text: string, suffix: string): string {
  return text.length >= suffix.length && text.slice(text.length - suffix.length) === suffix
    ? text.slice(0, text.length - suffix.length)
    : text;
}

/** The pull request watch update in a thread input's text, or null when the text is anything else. */
export function parsePrWatchWake(text: string): PrWatchWake | null {
  const body = stripSuffix(stripSuffix(text.replace(/\r\n?/g, "\n").trim(), BATCH_NOTE), PROGRESS_NOTE);
  const lines = body.trimEnd().split("\n");
  const first = lines[0] ?? "";
  let start = 0;
  if (BATCH_HEADER.test(first)) start = 1;
  else if (!UPDATE_HEADER.test(first) && !TERMINAL_HEADER.test(first) && !READ_FAILED.test(first)) return null;

  const items: ItemDraft[] = [];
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
    const readFailed = READ_FAILED.exec(line);
    if (readFailed) {
      const number = Number(readFailed[1]);
      const current = items[items.length - 1];
      // The stop follows the update that was still waiting for the same pull request, or stands alone.
      if (current !== undefined && current.number === number) current.stopped = true;
      else items.push({ number, url: readFailed[2] ?? "", terminal: null, events: [], stopped: true, earlier: false });
      continue;
    }
    const item = items[items.length - 1];
    if (item === undefined) {
      if (line.trim() === "") continue;
      return null;
    }
    const last = item.events[item.events.length - 1];
    const lastDetail = last === undefined ? -1 : last.details.length - 1;
    const inComment = last !== undefined && last.kind === "comment" && lastDetail >= 0;
    if (line === EXHAUSTED) {
      item.stopped = true;
    } else if (inComment && line.indexOf("  - ") === 0) {
      // Another comment only while the announced count is not reached; otherwise a list inside the body.
      if (COMMENT_START.test(line) && last.details.length < (last.count ?? Number.POSITIVE_INFINITY)) {
        last.details.push([line.slice(4)]);
      } else {
        last.details[lastDetail]?.push("\n", line);
      }
    } else if (inComment && line.indexOf("- ") === 0 && !isHostEvent(line.slice(2).trim())) {
      last.details[lastDetail]?.push("\n", line);
    } else if (line.indexOf("  - ") === 0) {
      if (last === undefined) return null;
      last.details.push([line.slice(4)]);
    } else if (line.indexOf("- ") === 0) {
      const event = line.slice(2).trim();
      if (event === EARLIER) item.earlier = true;
      else item.events.push(classify(event, item.earlier));
    } else if (last !== undefined && lastDetail >= 0) {
      // A comment body can run over several lines; its link follows its last line.
      last.details[lastDetail]?.push("\n", line);
    } else if (last !== undefined && last.text !== undefined) {
      // A merge queue reason (or an unknown event) can run over several lines too.
      last.text.push("\n", line);
    } else if (line.trim() !== "") {
      return null;
    }
  }
  if (items.length === 0) return null;
  if (items.some((item) => item.terminal === null && item.events.length === 0 && !item.stopped)) return null;
  return {
    items: items.map((item) => {
      const events = item.events.map(finish);
      let status: PrWatchStatus = item.terminal ?? "other";
      if (item.terminal === null) {
        let found = false;
        for (const kind of PRIORITY) {
          if (events.some((event) => !event.earlier && event.kind === kind)) {
            status = kind;
            found = true;
            break;
          }
        }
        if (!found) status = item.stopped ? "stopped" : (events[0]?.kind ?? "other");
      }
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

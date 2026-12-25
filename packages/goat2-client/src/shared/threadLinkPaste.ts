// Finds the thread links a person pastes into a composer so each becomes a thread chip instead of raw markdown:
// - GOAT's thread link, `[Title](goat-thread://v1/<id>)` (also `<...>`-wrapped and legacy `t3-thread`), as agents and
//   "Copy thread" write it for a thread on the same machine;
// - the machine-scoped chip link `[Thread: Title](thread:<node>:<id>)` (parts URI-encoded) "Copy thread" writes for a
//   thread on another machine, and `[Thread: Title](thread:<id>)`;
// - a bare `goat-thread://v1/<id>`;
// - #5665: the link "Copy > Thread link" writes for opening outside GOAT, `[Title](goat2-nightly://threads/<id>)` (any
//   goat2 channel scheme, the mobile `threads/<environment>/<id>` shape too) or, for the origins a caller names, a web
//   page's `[Title](https://<origin>/threads/<id>)`, both with an optional `?machine=<node id>`, labelled or bare;
// - #7315: the Codex app's own link, `codex://threads/<session uuid>`, labelled or bare. It names the thread an import made.
// Pure local text helpers only, safe for Hermes and the web alike.

import { isJsWhitespace, NextCharIndex, trimEndChars, type LinearScanMeter } from "./linearText.ts";

export interface PastedThreadLink {
  readonly start: number;
  readonly end: number;
  /** The thread's id on its machine, as written in the link. */
  readonly threadId: string;
  /** The machine node id a machine-scoped link names; null for GOAT's thread link. */
  readonly host: string | null;
  /** The title the link carries; null for a bare link. */
  readonly title: string | null;
  /** Set for a Codex app link: the Codex session it names. */
  readonly codexSession?: string;
}

const CODEX_THREAD_HREF = /^codex:\/\/threads\/([0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})$/i;

/** The session a Codex app link (`codex://threads/<uuid>`) names, in lower case; null for any other href. */
export function codexSessionOfHref(href: string): string | null {
  return CODEX_THREAD_HREF.exec(href)?.[1]?.toLowerCase() ?? null;
}

export type PastedThreadSegment =
  | { readonly kind: "text"; readonly text: string }
  | { readonly kind: "thread"; readonly link: PastedThreadLink };

const LABEL = String.raw`[^[\]\n]*`;
const GOAT_PROTOCOL = "goat-thread://v1/";
const T3_PROTOCOL = "t3-thread://v1/";

export interface ThreadLinkMatch {
  readonly start: number;
  readonly end: number;
  readonly groups: Readonly<Record<string, string | undefined>>;
}

/** NextIndex for a character predicate, built once and reused by every failed scanner candidate. */
class NextClassIndex {
  private readonly text: string;
  private readonly excluded: (char: string) => boolean;
  private readonly meter: LinearScanMeter | undefined;
  private table: Int32Array | undefined;

  constructor(
    text: string,
    excluded: (char: string) => boolean,
    meter: LinearScanMeter | undefined,
  ) {
    this.text = text;
    this.excluded = excluded;
    this.meter = meter;
  }

  next(from: number): number {
    if (from >= this.text.length) return -1;
    let table = this.table;
    if (table === undefined) {
      table = new Int32Array(this.text.length + 1);
      table[this.text.length] = -1;
      for (let index = this.text.length - 1; index >= 0; index -= 1) {
        if (this.meter) this.meter.steps += 1;
        table[index] = this.excluded(this.text.charAt(index))
          ? index
          : (table[index + 1] ?? -1);
      }
      this.table = table;
    }
    return table[Math.max(0, from)] ?? -1;
  }
}

function protocolEnd(text: string, start: number): number {
  if (text.startsWith(GOAT_PROTOCOL, start)) return start + GOAT_PROTOCOL.length;
  if (text.startsWith(T3_PROTOCOL, start)) return start + T3_PROTOCOL.length;
  return -1;
}

function skipWhitespace(text: string, from: number, meter?: LinearScanMeter): number {
  let end = from;
  while (end < text.length) {
    if (meter) meter.steps += 1;
    if (!isJsWhitespace(text.charAt(end))) break;
    end += 1;
  }
  return end;
}

/**
 * Linear replacement for the original global LINK regex. Each variable-length character class has
 * a next-excluded-index table, so a failed `[` or protocol candidate never scans the same suffix again.
 */
export function scanThreadLinkMatches(text: string, meter?: LinearScanMeter): ThreadLinkMatch[] {
  const closeBracket = new NextCharIndex(text, meter);
  const openBracket = new NextCharIndex(text, meter);
  const newline = new NextCharIndex(text, meter);
  const wrappedIdEnd = new NextClassIndex(
    text,
    (char) => char === "<" || char === ">" || isJsWhitespace(char),
    meter,
  );
  const idEnd = new NextClassIndex(
    text,
    (char) =>
      isJsWhitespace(char) ||
      char === "(" ||
      char === ")" ||
      char === "<" ||
      char === ">" ||
      char === "[" ||
      char === "]",
    meter,
  );
  const chipFirstEnd = new NextClassIndex(
    text,
    (char) => isJsWhitespace(char) || char === "(" || char === ")" || char === ":",
    meter,
  );
  const chipSecondEnd = new NextClassIndex(
    text,
    (char) => isJsWhitespace(char) || char === "(" || char === ")",
    meter,
  );

  const labelEnd = (labelStart: number): number => {
    const end = closeBracket.next("]", labelStart);
    if (end < 0) return -1;
    const nestedOpen = openBracket.next("[", labelStart);
    if (nestedOpen >= 0 && nestedOpen < end) return -1;
    const lineBreak = newline.next("\n", labelStart);
    return lineBreak >= 0 && lineBreak < end ? -1 : end;
  };

  const wrapped = (start: number): ThreadLinkMatch | null => {
    const labelStart = start + 1;
    const labelEndIndex = labelEnd(labelStart);
    if (labelEndIndex < 0 || !text.startsWith("](<", labelEndIndex)) return null;
    const idStart = protocolEnd(text, labelEndIndex + 3);
    if (idStart < 0) return null;
    const end = wrappedIdEnd.next(idStart);
    if (end <= idStart || text.charAt(end) !== ">" || text.charAt(end + 1) !== ")") return null;
    return {
      start,
      end: end + 2,
      groups: {
        wrappedLabel: text.slice(labelStart, labelEndIndex),
        wrappedId: text.slice(idStart, end),
      },
    };
  };

  const markdown = (start: number): ThreadLinkMatch | null => {
    const labelStart = start + 1;
    const labelEndIndex = labelEnd(labelStart);
    if (labelEndIndex < 0 || !text.startsWith("](", labelEndIndex)) return null;
    const idStart = protocolEnd(text, labelEndIndex + 2);
    if (idStart < 0) return null;
    const end = idEnd.next(idStart);
    if (end <= idStart || text.charAt(end) !== ")") return null;
    return {
      start,
      end: end + 1,
      groups: { label: text.slice(labelStart, labelEndIndex), id: text.slice(idStart, end) },
    };
  };

  const chip = (start: number): ThreadLinkMatch | null => {
    if (!text.startsWith("[Thread:", start)) return null;
    const labelStart = skipWhitespace(text, start + 8, meter);
    const labelEndIndex = labelEnd(labelStart);
    if (labelEndIndex < 0 || !text.startsWith("](thread:", labelEndIndex)) return null;
    const firstStart = labelEndIndex + 9;
    const firstEnd = chipFirstEnd.next(firstStart);
    if (firstEnd <= firstStart) return null;
    const groups: Record<string, string | undefined> = {
      chipLabel: text.slice(labelStart, labelEndIndex),
      chipFirst: text.slice(firstStart, firstEnd),
    };
    if (text.charAt(firstEnd) === ")") {
      return { start, end: firstEnd + 1, groups };
    }
    if (text.charAt(firstEnd) !== ":") return null;
    const secondStart = firstEnd + 1;
    const secondEnd = chipSecondEnd.next(secondStart);
    if (secondEnd <= secondStart || text.charAt(secondEnd) !== ")") return null;
    groups.chipSecond = text.slice(secondStart, secondEnd);
    return { start, end: secondEnd + 1, groups };
  };

  const bare = (start: number): ThreadLinkMatch | null => {
    const idStart = protocolEnd(text, start);
    if (idStart < 0 || idStart >= text.length) return null;
    const nextEnd = idEnd.next(idStart);
    if (nextEnd === idStart) return null;
    const end = nextEnd < 0 ? text.length : nextEnd;
    return { start, end, groups: { bareId: text.slice(idStart, end) } };
  };

  const matches: ThreadLinkMatch[] = [];
  let index = 0;
  while (index < text.length) {
    if (meter) meter.steps += 1;
    const char = text.charAt(index);
    const match =
      char === "["
        ? (wrapped(index) ?? markdown(index) ?? chip(index))
        : char === "g" || char === "t"
          ? bare(index)
          : null;
    if (match === null) {
      index += 1;
    } else {
      matches.push(match);
      index = match.end;
    }
  }
  return matches;
}

// One encoded part of an app link: a thread id, an environment or a machine. Inside <...> it may hold parentheses.
const APP_PART = String.raw`[^\s()<>[\]/?#&]+`;
const APP_WRAPPED_PART = String.raw`[^\s<>[\]/?#&]+`;
const appHref = (prefix: string, part: string, environment: boolean) =>
  String.raw`${prefix}${environment ? String.raw`(?:${part}\/)?` : ""}${part}(?:\?machine=${part})?`;
const escapeRegExp = (value: string) => value.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&");
const appLinkPatterns = new Map<string, RegExp>();

/** The pattern for app links: every goat2 channel scheme, and the given origins' `/threads/` pages. */
function appLinkPattern(appOrigins: ReadonlyArray<string>): RegExp {
  const key = appOrigins.join("\n");
  const cached = appLinkPatterns.get(key);
  if (cached) return cached;
  const prefixes = [String.raw`goat2(?:-[a-z0-9]+)?:\/\/threads\/`, String.raw`codex:\/\/threads\/`, ...appOrigins.map((origin) => escapeRegExp(origin) + String.raw`\/threads\/`)];
  const href = (part: string) =>
    prefixes.map((prefix, index) => appHref(prefix, part, index === 0)).join("|");
  const pattern = new RegExp(
    [
      String.raw`\[(?<appWrappedLabel>${LABEL})\]\(<(?<appWrappedHref>${href(APP_WRAPPED_PART)})>\)`,
      String.raw`\[(?<appLabel>${LABEL})\]\((?<appHref>${href(APP_PART)})\)`,
      String.raw`(?<appBare>${href(APP_PART)})`,
    ].join("|"),
    "g",
  );
  if (appLinkPatterns.size > 16) appLinkPatterns.clear();
  appLinkPatterns.set(key, pattern);
  return pattern;
}

/** The thread an app link names: its last path part, and the machine parameter as the host. Null for a Codex app link
 * that names no session (`codex://threads/new`). */
function appLinkThread(href: string): Pick<PastedThreadLink, "threadId" | "host" | "codexSession"> | null {
  if (href.startsWith("codex:")) {
    const codexSession = codexSessionOfHref(href);
    return codexSession === null ? null : { threadId: "codex-" + codexSession, host: null, codexSession };
  }
  const query = href.indexOf("?");
  const path = query < 0 ? href : href.slice(0, query);
  const machine = query < 0 ? null : href.slice(query + 1 + "machine=".length);
  return { threadId: decode(path.slice(path.lastIndexOf("/") + 1)), host: machine === null ? null : decode(machine) };
}

export interface PastedThreadLinkOptions {
  /** Origins whose `/threads/<id>` pages are this app's thread links (the web page's own origin). */
  readonly appOrigins?: ReadonlyArray<string>;
}

function decode(part: string): string {
  try {
    return decodeURIComponent(part);
  } catch {
    return part;
  }
}

function cleanTitle(raw: string | undefined): string | null {
  const title = (raw ?? "").replace(/\s+/g, " ").trim();
  return title.length > 0 ? title : null;
}

/** Every thread link in `text`, in order. */
export function findPastedThreadLinks(text: string, options: PastedThreadLinkOptions = {}): PastedThreadLink[] {
  if (!text.includes("thread")) return [];
  const links: PastedThreadLink[] = [];
  for (const match of scanThreadLinkMatches(text)) {
    const { start, end, groups } = match;
    const goatId = groups.wrappedId ?? groups.id;
    if (goatId !== undefined) {
      links.push({ start, end, threadId: goatId, host: null, title: cleanTitle(groups.wrappedLabel ?? groups.label) });
    } else if (groups.chipFirst !== undefined) {
      const scoped = groups.chipSecond !== undefined;
      links.push({
        start,
        end,
        threadId: decode(scoped ? (groups.chipSecond ?? "") : groups.chipFirst),
        host: scoped ? decode(groups.chipFirst) : null,
        title: cleanTitle(groups.chipLabel),
      });
    } else if (groups.bareId !== undefined) {
      const labelled = bracketedLabelLink(text, start, end, groups.bareId);
      if (labelled) {
        links.push(labelled);
        continue;
      }
      // A bare link in prose keeps its sentence punctuation outside the id.
      const id = trimEndChars(groups.bareId, ".,;:!?'\"");
      if (id.length > 0)
        links.push({ start, end: end - (groups.bareId.length - id.length), threadId: id, host: null, title: null });
    }
  }
  return mergeByStart(links, findAppLinks(text, options.appOrigins ?? []));
}

function findAppLinks(text: string, appOrigins: ReadonlyArray<string>): PastedThreadLink[] {
  if (!text.includes("://threads/") && !(appOrigins.length > 0 && text.includes("/threads/"))) return [];
  const links: PastedThreadLink[] = [];
  for (const match of text.matchAll(appLinkPattern(appOrigins))) {
    const start = match.index ?? 0;
    const groups = match.groups ?? {};
    const labelled = groups.appWrappedHref ?? groups.appHref;
    if (labelled !== undefined) {
      const thread = appLinkThread(labelled);
      if (thread) links.push({ start, end: start + match[0].length, ...thread, title: cleanTitle(groups.appWrappedLabel ?? groups.appLabel) });
      continue;
    }
    const bare = trimEndChars(groups.appBare ?? "", ".,;:!?'\"");
    if (bare.length === 0) continue;
    const end = start + bare.length;
    const thread = appLinkThread(bare);
    if (!thread) continue;
    const bracketed = bracketedLabelLink(text, start, end, thread.threadId);
    links.push(bracketed ? { ...bracketed, ...thread } : { start, end, ...thread, title: null });
  }
  return links;
}

/** Both lists in text order; a link inside another (none in practice) is left to the first. */
function mergeByStart(first: PastedThreadLink[], second: PastedThreadLink[]): PastedThreadLink[] {
  if (second.length === 0) return first;
  const merged: PastedThreadLink[] = [];
  let end = -1;
  for (const link of [...first, ...second].sort((a, b) => a.start - b.start)) {
    if (link.start < end) continue;
    merged.push(link);
    end = link.end;
  }
  return merged;
}

/** `[Fix [the] build](goat-thread://v1/<id>)`: a label holding brackets, written by an older "Copy thread". */
function bracketedLabelLink(text: string, start: number, end: number, id: string): PastedThreadLink | null {
  if (text.slice(start - 2, start) !== "](" || text[end] !== ")") return null;
  let depth = 0;
  for (let index = start - 2; index >= 0; index -= 1) {
    const ch = text[index];
    if (ch === "\n") return null;
    if (ch === "]") depth += 1;
    else if (ch === "[") {
      depth -= 1;
      if (depth === 0) {
        return { start: index, end: end + 1, threadId: id, host: null, title: cleanTitle(text.slice(index + 1, start - 2)) };
      }
    }
  }
  return null;
}

/**
 * `text` cut into text and thread links. When the text is only links and whitespace, the whitespace between them
 * collapses to one space so the chips stack in one row, with a space after the last.
 */
export function splitPastedThreadLinks(text: string, options: PastedThreadLinkOptions = {}): PastedThreadSegment[] {
  const links = findPastedThreadLinks(text, options);
  if (links.length === 0) return [{ kind: "text", text }];
  let previousEnd = 0;
  let onlyLinks = true;
  for (const link of links) {
    if (text.slice(previousEnd, link.start).trim().length > 0) onlyLinks = false;
    previousEnd = link.end;
  }
  if (text.slice(previousEnd).trim().length > 0) onlyLinks = false;
  const segments: PastedThreadSegment[] = [];
  let cursor = 0;
  for (const [index, link] of links.entries()) {
    if (onlyLinks) {
      if (index > 0) segments.push({ kind: "text", text: " " });
    } else if (link.start > cursor) {
      segments.push({ kind: "text", text: text.slice(cursor, link.start) });
    }
    segments.push({ kind: "thread", link });
    cursor = link.end;
  }
  const tail = onlyLinks ? " " : text.slice(cursor);
  if (tail.length > 0) segments.push({ kind: "text", text: tail });
  return segments;
}

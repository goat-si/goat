// Finds the thread links a person pastes into a composer so each becomes a thread chip instead of raw markdown:
// - GOAT's thread link, `[Title](goat-thread://v1/<id>)` (also `<...>`-wrapped and legacy `t3-thread`), as agents and
//   "Copy thread" write it for a thread on the same machine;
// - the machine-scoped chip link `[Thread: Title](thread:<node>:<id>)` (parts URI-encoded) "Copy thread" writes for a
//   thread on another machine, and `[Thread: Title](thread:<id>)`;
// - a bare `goat-thread://v1/<id>`;
// - #5665: the link "Copy > Thread link" writes for opening outside GOAT, `[Title](goat2-nightly://threads/<id>)` (any
//   goat2 channel scheme, the mobile `threads/<environment>/<id>` shape too) or, for the origins a caller names, a web
//   page's `[Title](https://<origin>/threads/<id>)`, both with an optional `?machine=<node id>`, labelled or bare.
// Pure: no imports, safe for Hermes and the web alike.

export interface PastedThreadLink {
  readonly start: number;
  readonly end: number;
  /** The thread's id on its machine, as written in the link. */
  readonly threadId: string;
  /** The machine node id a machine-scoped link names; null for GOAT's thread link. */
  readonly host: string | null;
  /** The title the link carries; null for a bare link. */
  readonly title: string | null;
}

export type PastedThreadSegment =
  | { readonly kind: "text"; readonly text: string }
  | { readonly kind: "thread"; readonly link: PastedThreadLink };

const PROTOCOL = String.raw`(?:goat-thread|t3-thread):\/\/v1\/`;
const LABEL = String.raw`[^[\]\n]*`;
const ID = String.raw`[^\s()<>[\]]+`;
const LINK = new RegExp(
  [
    String.raw`\[(?<wrappedLabel>${LABEL})\]\(<${PROTOCOL}(?<wrappedId>[^<>\s]+)>\)`,
    String.raw`\[(?<label>${LABEL})\]\(${PROTOCOL}(?<id>${ID})\)`,
    String.raw`\[Thread:\s*(?<chipLabel>${LABEL})\]\(thread:(?<chipFirst>[^\s():]+)(?::(?<chipSecond>[^\s()]+))?\)`,
    String.raw`${PROTOCOL}(?<bareId>${ID})`,
  ].join("|"),
  "g",
);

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
  const prefixes = [String.raw`goat2(?:-[a-z0-9]+)?:\/\/threads\/`, ...appOrigins.map((origin) => escapeRegExp(origin) + String.raw`\/threads\/`)];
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

/** The thread an app link names: its last path part, and the machine parameter as the host. */
function appLinkThread(href: string): { readonly threadId: string; readonly host: string | null } {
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
  for (const match of text.matchAll(LINK)) {
    const start = match.index ?? 0;
    const end = start + match[0].length;
    const groups = match.groups ?? {};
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
      const id = groups.bareId.replace(/[.,;:!?'"]+$/, "");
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
      links.push({ start, end: start + match[0].length, ...appLinkThread(labelled), title: cleanTitle(groups.appWrappedLabel ?? groups.appLabel) });
      continue;
    }
    const bare = (groups.appBare ?? "").replace(/[.,;:!?'"]+$/, "");
    if (bare.length === 0) continue;
    const end = start + bare.length;
    const thread = appLinkThread(bare);
    const bracketed = bracketedLabelLink(text, start, end, thread.threadId);
    links.push(bracketed ? { ...bracketed, host: thread.host } : { start, end, ...thread, title: null });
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

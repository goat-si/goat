import {
  detectComposerTrigger,
  isCurrencyAmountQuery,
  replaceTextRange,
  type ComposerTrigger,
  type ComposerTriggerKind,
} from "@goat2/client/composer-trigger";
import { normalizeSearchQuery, scoreQueryMatch } from "@goat2/client/search-ranking";
import {
  computeMobileFrecency,
  computeMobileLatchBonus,
  type MobileMentionUsageRecord,
} from "./mobileMentionUsageStore";

const SKILL_TOKEN_START_PATTERN = /^[\p{L}_]/u;
const MENTION_MULTI_TOKEN_MAX_CHARS = 32;
const MENTION_MULTI_TOKEN_MAX_SPACES = 2;
const LATIN_COMBINING_MARKS = /[\u0300-\u036f]/g;

const HANGUL_CHOSEONG = [
  "ㄱ",
  "ㄲ",
  "ㄴ",
  "ㄷ",
  "ㄸ",
  "ㄹ",
  "ㅁ",
  "ㅂ",
  "ㅃ",
  "ㅅ",
  "ㅆ",
  "ㅇ",
  "ㅈ",
  "ㅉ",
  "ㅊ",
  "ㅋ",
  "ㅌ",
  "ㅍ",
  "ㅎ",
] as const;
const HANGUL_CHOSEONG_SET: ReadonlySet<string> = new Set(HANGUL_CHOSEONG);
const HANGUL_SYLLABLE_START = 0xac00;
const HANGUL_SYLLABLE_END = 0xd7a3;
const HANGUL_CHOSEONG_STRIDE = 588;

export const MENTION_GLOBAL_CAP = 8;
export const MENTION_PER_KIND_CAP = 3;
export const MENTION_PREFIX_CAP = 20;
export const MIN_MODEL_MENTION_QUERY_LENGTH = 2;

export type MobileMentionPrefixKind = "capability" | "skill" | "app" | "file" | "thread";
export type MobileMentionRankKind = "capability" | "skill" | "app" | "thread" | "file" | "model";

export interface ParsedMobileMentionQuery {
  readonly prefix: MobileMentionPrefixKind | null;
  readonly query: string;
  readonly rawQuery: string;
}

const PREFIX_MAP: Readonly<Record<string, MobileMentionPrefixKind>> = {
  capability: "capability",
  capabilities: "capability",
  skill: "skill",
  skills: "skill",
  app: "app",
  apps: "app",
  file: "file",
  files: "file",
  thread: "thread",
  threads: "thread",
};

const PREFIX_PATTERN = /^([a-z]+):(.*)$/i;

export const MOBILE_MENTION_SECTION_LABEL: Readonly<Record<MobileMentionRankKind, string>> = {
  capability: "Capabilities",
  skill: "Skills",
  app: "Apps",
  thread: "Threads",
  file: "Files & folders",
  model: "Models",
};

/** Kind priors matching desktop `apps/web/src/composer/mentionRanking.ts:94-103`. */
const KIND_PRIOR: Readonly<Record<MobileMentionRankKind, number>> = {
  capability: 7,
  skill: 6,
  app: 4,
  thread: 3,
  file: 2,
  model: 1,
};

export interface MobileMentionCategoryItem {
  readonly id: string;
  readonly type: "category";
  readonly section?: string;
  readonly prefix: "@skill:" | "@app:" | "@file:" | "@thread:";
  readonly label: string;
  readonly description: string;
}

export const MOBILE_BARE_AT_CATEGORIES: ReadonlyArray<MobileMentionCategoryItem> = [
  {
    id: "category:skill",
    type: "category",
    section: "Categories",
    prefix: "@skill:",
    label: "Skills",
    description: "Browse available skills",
  },
  {
    id: "category:app",
    type: "category",
    section: "Categories",
    prefix: "@app:",
    label: "Apps",
    description: "Mention a running application",
  },
  {
    id: "category:file",
    type: "category",
    section: "Categories",
    prefix: "@file:",
    label: "Files",
    description: "Search files and folders in this workspace",
  },
  {
    id: "category:thread",
    type: "category",
    section: "Categories",
    prefix: "@thread:",
    label: "Threads",
    description: "Reference another conversation thread",
  },
];

function isTriggerBoundaryBefore(text: string, index: number): boolean {
  if (index <= 0) return true;
  const ch = text[index - 1] ?? "";
  return ch === " " || ch === "\t" || ch === "\n" || ch === "\r" || ch === "(";
}

/**
 * Returns true when `cursorInput` sits inside a Markdown inline code span (`` `...` `` /
 * ``` ``...`` ```) or inside a fenced code block (```` ``` ```` / `~~~`).
 * Follows CommonMark fence and inline code rules:
 * - Fenced blocks open at a line start with 0..3 leading spaces and >=3 backticks or tildes
 *   (backtick fence info strings cannot contain backticks) and close on a line with 0..3 spaces,
 *   >= opening length of the same fence char, and only optional trailing spaces/tabs.
 * - Inline code spans open with N backticks outside fences and close only on an exact run of N
 *   backticks; backslashes escape backticks only outside inline code, and unclosed inline spans
 *   do not cross blank-line paragraph breaks.
 */
function stripContainerPrefixes(
  text: string,
  lineStart: number,
  lineEnd: number,
  stripLists: boolean,
  listIndent: number,
): { pos: number; quoteDepth: number; listIndent: number } {
  let p = lineStart;
  let quoteDepth = 0;
  let nextListIndent = 0;
  const maxLeadingSpaces = stripLists ? 3 : listIndent + 3;
  while (p < lineEnd) {
    let s = p;
    let spaces = 0;
    const limit = p === lineStart ? maxLeadingSpaces : 3;
    while (s < lineEnd && text[s] === " " && spaces < limit) {
      s += 1;
      spaces += 1;
    }
    if (s < lineEnd && text[s] === ">") {
      quoteDepth += 1;
      p = s + 1;
      if (p < lineEnd && (text[p] === " " || text[p] === "\t")) p += 1;
      continue;
    }
    if (
      stripLists &&
      s < lineEnd &&
      (text[s] === "-" || text[s] === "*" || text[s] === "+") &&
      s + 1 < lineEnd &&
      (text[s + 1] === " " || text[s + 1] === "\t")
    ) {
      p = s + 2;
      nextListIndent = p - lineStart;
      continue;
    }
    if (stripLists && s < lineEnd && text[s]! >= "0" && text[s]! <= "9") {
      let d = s;
      while (d < lineEnd && d - s < 9 && text[d]! >= "0" && text[d]! <= "9") d += 1;
      if (
        d < lineEnd &&
        (text[d] === "." || text[d] === ")") &&
        d + 1 < lineEnd &&
        (text[d + 1] === " " || text[d + 1] === "\t")
      ) {
        p = d + 2;
        nextListIndent = p - lineStart;
        continue;
      }
    }
    p = s;
    break;
  }
  return { pos: p, quoteDepth, listIndent: nextListIndent };
}

export function isCursorInMarkdownCodeContext(text: string, cursorInput: number): boolean {
  const cursor = Number.isFinite(cursorInput)
    ? Math.max(0, Math.min(text.length, Math.floor(cursorInput)))
    : text.length;
  if (cursor <= 0) return false;

  let fenceChar: "`" | "~" | null = null;
  let fenceLength = 0;
  let fenceQuoteDepth = 0;
  let fenceListIndent = 0;
  let inlineBacktickLength = 0;
  let i = 0;

  while (i < cursor) {
    const atLineStart = i === 0 || text[i - 1] === "\n";
    if (atLineStart) {
      let lineEnd = text.indexOf("\n", i);
      if (lineEnd === -1) lineEnd = text.length;

      // Blank line resets any unclosed inline code span (paragraph break).
      if (fenceChar === null && inlineBacktickLength > 0 && i > 0) {
        let p = i;
        while (p < lineEnd && (text[p] === " " || text[p] === "\t" || text[p] === "\r")) {
          p += 1;
        }
        if (p === lineEnd && lineEnd < cursor) {
          inlineBacktickLength = 0;
          i = lineEnd + 1;
          continue;
        }
      }

      if (inlineBacktickLength === 0) {
        // Strip CommonMark container prefixes (block quotes `> `, bullet/ordered list markers)
        // plus up to 3 leading spaces so fenced code blocks inside quotes/lists are recognized.
        let stripped = stripContainerPrefixes(
          text,
          i,
          lineEnd,
          fenceChar === null,
          fenceListIndent,
        );
        // In CommonMark, a fenced code block inside a block quote terminates when the
        // enclosing block quote ends (fewer `>` markers than when the fence opened).
        if (fenceChar !== null && fenceQuoteDepth > 0 && stripped.quoteDepth < fenceQuoteDepth) {
          fenceChar = null;
          fenceLength = 0;
          fenceQuoteDepth = 0;
          fenceListIndent = 0;
          stripped = stripContainerPrefixes(text, i, lineEnd, true, 0);
        }
        const p = stripped.pos;
        const marker = text[p];
        if (fenceChar !== null) {
          // Check for closing fence of same character and >= opening length.
          if (marker === fenceChar) {
            let run = 0;
            while (p + run < lineEnd && text[p + run] === fenceChar) run += 1;
            if (run >= fenceLength) {
              let tail = p + run;
              while (
                tail < lineEnd &&
                (text[tail] === " " || text[tail] === "\t" || text[tail] === "\r")
              ) {
                tail += 1;
              }
              if (tail === lineEnd) {
                // Closing fence line ends the block once the cursor is past its newline.
                if (lineEnd >= cursor) return true;
                fenceChar = null;
                fenceLength = 0;
                fenceQuoteDepth = 0;
                fenceListIndent = 0;
                i = lineEnd + 1;
                continue;
              }
            }
          }
          // Still inside the fenced block; skip to next line.
          if (lineEnd >= cursor) return true;
          i = lineEnd + 1;
          continue;
        } else if (marker === "`" || marker === "~") {
          let run = 0;
          while (p + run < lineEnd && text[p + run] === marker) run += 1;
          if (run >= 3) {
            const infoStart = p + run;
            const hasBacktickInInfo =
              marker === "`" && text.slice(infoStart, lineEnd).includes("`");
            if (!hasBacktickInInfo) {
              fenceChar = marker;
              fenceLength = run;
              fenceQuoteDepth = stripped.quoteDepth;
              fenceListIndent = stripped.listIndent;
              if (lineEnd >= cursor) return true;
              i = lineEnd + 1;
              continue;
            }
          }
        }
      }
    }

    const ch = text[i] ?? "";
    if (inlineBacktickLength === 0) {
      if (ch === "\\" && i + 1 < cursor) {
        i += 2;
        continue;
      }
      if (ch === "`") {
        let run = 0;
        while (i + run < cursor && text[i + run] === "`") run += 1;
        inlineBacktickLength = run;
        i += run;
        continue;
      }
    } else if (ch === "`") {
      let run = 0;
      while (i + run < cursor && text[i + run] === "`") run += 1;
      if (run === inlineBacktickLength) {
        inlineBacktickLength = 0;
      }
      i += run;
      continue;
    }

    i += 1;
  }

  return fenceChar !== null || inlineBacktickLength > 0;
}

/**
 * GOAT 2 desktop-aligned composer trigger detection (`apps/web/src/composer/composerTriggerEngine.ts:61-130`):
 * - Suppressed inside Markdown inline code spans and fenced code blocks
 * - `@` and `$` trigger at start of input, after whitespace, or after `(` (prevents `a@b.com`, `foo$bar`)
 * - `$` requires empty query or letter/`_` start and rejects currency amounts (`$5`, `$10k`, `$9.99`, `($5)`, `$!`)
 * - `@` supports bounded multi-token queries up to 2 spaces / 32 chars (rejects newlines, tabs, double spaces)
 * - `/` and `#` delegate to shared `detectComposerTrigger` (preserving path guard & `#` PR trigger)
 */
export function detectMobileComposerTrigger(
  text: string,
  cursorInput: number,
): ComposerTrigger | null {
  const cursor = Number.isFinite(cursorInput)
    ? Math.max(0, Math.min(text.length, Math.floor(cursorInput)))
    : text.length;
  if (cursor <= 0) return null;
  if (isCursorInMarkdownCodeContext(text, cursor)) return null;

  // 1. `@` trigger with bounded multi-token support (`@pr 123`, `@visual studio`).
  let scan = cursor - 1;
  let spacesSeen = 0;
  let prevWasSpace = false;
  while (scan >= 0 && cursor - scan <= MENTION_MULTI_TOKEN_MAX_CHARS + 1) {
    const ch = text[scan] ?? "";
    if (ch === "\n" || ch === "\r" || ch === "\t") break;
    if (ch === " ") {
      if (prevWasSpace) break;
      spacesSeen += 1;
      if (spacesSeen > MENTION_MULTI_TOKEN_MAX_SPACES) break;
      prevWasSpace = true;
      scan -= 1;
      continue;
    }
    prevWasSpace = false;
    if (ch === "@" && isTriggerBoundaryBefore(text, scan)) {
      const query = text.slice(scan + 1, cursor);
      if (!query.includes("  ")) {
        return {
          kind: "path",
          query,
          rangeStart: scan,
          rangeEnd: cursor,
        };
      }
      break;
    }
    scan -= 1;
  }

  // 2. `$` (and currency-symbol) trigger, allowing `(` boundary (`($cxc`) and rejecting `$!`/`$5`.
  let tokStart = cursor - 1;
  while (tokStart >= 0) {
    const ch = text[tokStart] ?? "";
    if (ch === " " || ch === "\t" || ch === "\n" || ch === "\r" || ch === "(") break;
    tokStart -= 1;
  }
  const tokenStart = tokStart + 1;
  const token = text.slice(tokenStart, cursor);
  const currencyPrefix = /^\p{Sc}/u.exec(token);
  if (currencyPrefix && isTriggerBoundaryBefore(text, tokenStart)) {
    const query = token.slice(currencyPrefix[0].length);
    if (isCurrencyAmountQuery(query)) return null;
    if (query.length > 0 && !SKILL_TOKEN_START_PATTERN.test(query)) return null;
    return {
      kind: "skill",
      query,
      rangeStart: tokenStart,
      rangeEnd: cursor,
    };
  }

  // 3. Delegate `/` and `#` to shared `detectComposerTrigger`.
  const fallback = detectComposerTrigger(text, cursor);
  if (!fallback) return null;
  if (fallback.kind === "path" || fallback.kind === "skill") return null;
  return fallback;
}

/**
 * Replaces a trigger range cleanly, swallowing a single existing trailing space when requested
 * so accepting a suggestion mid-sentence never creates double spaces (matches desktop
 * `composerTriggerEngine.ts:452-465` and `ComposerPromptEditor.tsx:755-808`).
 */
export function replaceTriggerRangeCleanly(
  text: string,
  rangeStart: number,
  rangeEnd: number,
  insertion: string,
  options?: { readonly appendSpace?: boolean; readonly swallowTrailingSpace?: boolean },
): { readonly text: string; readonly cursor: number } {
  const safeStart = Math.max(0, Math.min(text.length, rangeStart));
  const safeEnd = Math.max(safeStart, Math.min(text.length, rangeEnd));
  const appendSpace = options?.appendSpace ?? true;
  const swallow = options?.swallowTrailingSpace ?? appendSpace;
  const swallowEnd = swallow && text[safeEnd] === " " ? safeEnd + 1 : safeEnd;
  const replacement = appendSpace ? `${insertion} ` : insertion;
  return replaceTextRange(text, safeStart, swallowEnd, replacement);
}

export function isSameMobileTrigger(
  a: Pick<ComposerTrigger, "kind" | "rangeStart"> | null,
  b: Pick<ComposerTrigger, "kind" | "rangeStart"> | null,
): boolean {
  if (a === null || b === null) return false;
  return a.kind === b.kind && a.rangeStart === b.rangeStart;
}

export function parseMobileMentionQuery(rawQuery: string): ParsedMobileMentionQuery {
  const trimmedStart = rawQuery.replace(/^\s+/, "");
  const match = PREFIX_PATTERN.exec(trimmedStart);
  if (match) {
    const token = (match[1] ?? "").toLowerCase();
    const mapped = PREFIX_MAP[token];
    if (mapped) {
      return {
        prefix: mapped,
        query: (match[2] ?? "").trimStart(),
        rawQuery,
      };
    }
  }
  return {
    prefix: null,
    query: trimmedStart,
    rawQuery,
  };
}

/**
 * Bare `@` MUST NOT trigger Computer Use app queries (matches desktop `mentionSections.ts:78-87`).
 */
export function shouldFetchMobileComputerUseTargets(rawQuery: string): boolean {
  const parsed = parseMobileMentionQuery(rawQuery);
  if (parsed.prefix === "app") return true;
  if (parsed.prefix !== null) return false;
  return parsed.query.trim().length > 0;
}

/** NFD diacritic folding + NFC Hangul recomposition + lowercase (preserves Hangul compatibility choseong Jamo). */
export function foldMobileSearchText(value: string): string {
  if (!value) return "";
  return value.normalize("NFD").replace(LATIN_COMBINING_MARKS, "").normalize("NFC").toLowerCase();
}

export function extractHangulChoseong(text: string): string {
  if (!text) return "";
  const nfc = text.normalize("NFC");
  const out: string[] = [];
  for (let i = 0; i < nfc.length; i += 1) {
    const code = nfc.charCodeAt(i);
    if (code >= HANGUL_SYLLABLE_START && code <= HANGUL_SYLLABLE_END) {
      const idx = Math.floor((code - HANGUL_SYLLABLE_START) / HANGUL_CHOSEONG_STRIDE);
      out.push(HANGUL_CHOSEONG[idx] ?? "");
    } else {
      out.push(nfc[i] ?? "");
    }
  }
  return out.join("");
}

export function isHangulChoseongQuery(query: string): boolean {
  const compact = query.replace(/\s+/g, "");
  if (compact.length === 0) return false;
  for (let i = 0; i < compact.length; i += 1) {
    if (!HANGUL_CHOSEONG_SET.has(compact[i] ?? "")) return false;
  }
  return true;
}

function normalizeTriggerSearchQuery(query: string, trimLeadingPattern?: RegExp): string {
  const base = normalizeSearchQuery(
    query,
    trimLeadingPattern ? { trimLeadingPattern } : undefined,
  );
  if (!base) return "";
  return foldMobileSearchText(base).replace(/\s+/g, " ").trim();
}

function extractAcronym(text: string): string {
  const nfc = text.normalize("NFC");
  const out: string[] = [];
  for (let i = 0; i < nfc.length; i += 1) {
    const ch = nfc[i] ?? "";
    if (/[\s\-_./\\:()[\]]/.test(ch)) continue;
    const prev = i > 0 ? (nfc[i - 1] ?? "") : "";
    const isStart =
      i === 0 ||
      /[\s\-_./\\:()[\]]/.test(prev) ||
      (ch >= "A" && ch <= "Z" && prev >= "a" && prev <= "z");
    if (isStart) out.push(foldMobileSearchText(ch)[0] ?? "");
  }
  return out.join("");
}

const DEFAULT_BOUNDARIES = [" ", "-", "_", "/", ".", ":", "\\"] as const;

/**
 * Scores a single query token against a field string. Returns a normalized match quality in `(0, 1]`
 * (higher is better), or `null` when unmatched. Supports exact, prefix, word-boundary, Hangul choseong,
 * acronym, substring, and fuzzy subsequence matching.
 */
function scoreSingleFieldToken(rawValue: string, token: string): number | null {
  if (!rawValue) return null;
  const folded = foldMobileSearchText(rawValue);
  if (!folded) return null;

  if (isHangulChoseongQuery(token)) {
    const compactQuery = token.replace(/\s+/g, "");
    const choseong = extractHangulChoseong(rawValue).replace(/\s+/g, "");
    if (choseong === compactQuery) return 0.92;
    if (choseong.startsWith(compactQuery)) return 0.84;
    if (choseong.includes(compactQuery)) return 0.72;
    return null;
  }

  if (folded === token) return 1.0;
  if (folded.startsWith(token)) return 0.92;

  const base = scoreQueryMatch({
    value: folded,
    query: token,
    exactBase: 0,
    prefixBase: 2,
    boundaryBase: 4,
    includesBase: 10,
    fuzzyBase: 40,
    boundaryMarkers: DEFAULT_BOUNDARIES,
  });

  let best: number | null = null;
  if (base !== null) {
    if (base < 4) best = 0.9;
    else if (base < 10) best = 0.82;
    else if (base < 40) best = 0.62;
    else best = Math.max(0.25, 0.5 - (base - 40) * 0.005);
  }

  const acronym = extractAcronym(rawValue);
  if (acronym.length >= 2 && acronym.startsWith(token)) {
    best = Math.max(best ?? 0, 0.78);
  }

  return best;
}

export interface MobileSearchableFields {
  readonly primary: string;
  readonly aliases?: ReadonlyArray<string>;
  readonly secondary?: ReadonlyArray<{ readonly text: string; readonly weight: number }>;
}

/**
 * Computes a desktop-style multi-token match score in `(0, 1]` (higher is better) or `null` when unmatched.
 */
export function scoreMobileCandidateText(
  rawQuery: string,
  fields: MobileSearchableFields,
  trimLeadingPattern?: RegExp,
): number | null {
  const normalized = normalizeTriggerSearchQuery(rawQuery, trimLeadingPattern);
  if (!normalized) return 0.5;

  const scoreToken = (token: string): number | null => {
    let best = scoreSingleFieldToken(fields.primary, token);
    for (const alias of fields.aliases ?? []) {
      const s = scoreSingleFieldToken(alias, token);
      if (s !== null) {
        const weighted = s * 0.96;
        if (best === null || weighted > best) best = weighted;
      }
    }
    for (const sec of fields.secondary ?? []) {
      const s = scoreSingleFieldToken(sec.text, token);
      if (s !== null) {
        const weighted = s * sec.weight;
        if (best === null || weighted > best) best = weighted;
      }
    }
    return best;
  };

  const tokens = normalized.split(" ").filter((t) => t.length > 0);
  if (tokens.length <= 1) {
    return scoreToken(normalized);
  }

  const phraseScore = scoreToken(normalized);
  let sum = 0;
  for (const token of tokens) {
    const ts = scoreToken(token);
    if (ts === null) return null;
    sum += ts;
  }
  const avg = (sum / tokens.length) * 0.94;
  return phraseScore !== null ? Math.max(phraseScore, avg) : avg;
}

export interface MobileMentionCandidate<TItem> {
  readonly id?: string;
  readonly kind: MobileMentionRankKind;
  readonly item: TItem;
  readonly fields: MobileSearchableFields;
  readonly sortKey: string;
  readonly recencyMs?: number;
  readonly usage?: MobileMentionUsageRecord;
}

/**
 * Ranks and sections unified `@` candidates following desktop `mentionSections.ts`:
 * - Prefixed `@<kind>:q`: narrowed to that kind, cap 20.
 * - Typed `@q`: unified formula `100 * M + min(30, K + B + 20 * F) + L`, per-kind pre-cap 3,
 *   global cap 8, grouped into sections ordered by FIRST APPEARANCE (best item's score order).
 */
export function rankMobileUnifiedMentions<TItem>(input: {
  readonly parsed: ParsedMobileMentionQuery;
  readonly candidates: ReadonlyArray<MobileMentionCandidate<TItem>>;
  readonly getUsage?: (id: string) => MobileMentionUsageRecord | undefined;
  readonly now?: number;
}): Array<{ readonly section: string; readonly kind: MobileMentionRankKind; readonly item: TItem }> {
  const { parsed, candidates, getUsage } = input;
  const now = input.now ?? Date.now();
  const query = parsed.query.trim();

  const scoreEntry = (
    cand: MobileMentionCandidate<TItem>,
    q: string,
  ): { readonly cand: MobileMentionCandidate<TItem>; readonly score: number } | null => {
    const textMatch = q.length === 0 ? 0.5 : scoreMobileCandidateText(q, cand.fields);
    if (textMatch === null) return null;
    let recencyBonus = 0;
    if (cand.recencyMs !== undefined && Number.isFinite(cand.recencyMs)) {
      const ageDays = Math.max(0, (now - cand.recencyMs) / 86_400_000);
      recencyBonus = 5 * Math.pow(0.5, ageDays / 3);
    }
    const usage = cand.usage ?? (cand.id ? getUsage?.(cand.id) : undefined);
    const frecency = computeMobileFrecency(cand.kind, usage, now);
    const latchBonus = computeMobileLatchBonus(q, textMatch, usage, now);
    const priorBlock = Math.min(30, KIND_PRIOR[cand.kind] + recencyBonus + 20 * frecency);
    const score = 100 * textMatch + priorBlock + latchBonus;
    return { cand, score };
  };

  if (parsed.prefix !== null) {
    const targetKind = parsed.prefix;
    const filtered = candidates.filter((c) => c.kind === targetKind);
    const scored = filtered
      .map((c) => scoreEntry(c, query))
      .filter((entry): entry is NonNullable<typeof entry> => entry !== null)
      .sort((a, b) => b.score - a.score || a.cand.sortKey.localeCompare(b.cand.sortKey))
      .slice(0, MENTION_PREFIX_CAP);
    const section = MOBILE_MENTION_SECTION_LABEL[targetKind];
    return scored.map(({ cand }) => ({ section, kind: targetKind, item: cand.item }));
  }

  const scored = candidates
    .map((c) => scoreEntry(c, query))
    .filter((entry): entry is NonNullable<typeof entry> => entry !== null)
    .sort((a, b) => b.score - a.score || a.cand.sortKey.localeCompare(b.cand.sortKey));

  const kindCounts = new Map<MobileMentionRankKind, number>();
  const kept: Array<MobileMentionCandidate<TItem>> = [];
  for (const { cand } of scored) {
    if (kept.length >= MENTION_GLOBAL_CAP) break;
    const count = kindCounts.get(cand.kind) ?? 0;
    if (count >= MENTION_PER_KIND_CAP) continue;
    kindCounts.set(cand.kind, count + 1);
    kept.push(cand);
  }

  const sectionOrder: MobileMentionRankKind[] = [];
  const buckets = new Map<MobileMentionRankKind, Array<MobileMentionCandidate<TItem>>>();
  for (const cand of kept) {
    let bucket = buckets.get(cand.kind);
    if (!bucket) {
      bucket = [];
      buckets.set(cand.kind, bucket);
      sectionOrder.push(cand.kind);
    }
    bucket.push(cand);
  }

  const out: Array<{
    readonly section: string;
    readonly kind: MobileMentionRankKind;
    readonly item: TItem;
  }> = [];
  for (const kind of sectionOrder) {
    const section = MOBILE_MENTION_SECTION_LABEL[kind];
    for (const cand of buckets.get(kind) ?? []) {
      out.push({ section, kind, item: cand.item });
    }
  }
  return out;
}

export function scoreMobileSlashCommand(
  commandName: string,
  description: string,
  rawQuery: string,
): number | null {
  const normalized = normalizeTriggerSearchQuery(rawQuery, /^\/+/);
  if (!normalized) return 1;
  return scoreMobileCandidateText(normalized, {
    primary: commandName,
    secondary:
      normalized.length >= 2 && description ? [{ text: description, weight: 0.45 }] : undefined,
  });
}

export function isUnsupportedHostMethodError(error: string | null | undefined): boolean {
  if (!error) return false;
  const lower = error.toLowerCase();
  return (
    lower.includes("is not supported by this host") ||
    lower.includes("unknown request tag") ||
    lower.includes("unknown command") ||
    lower.includes("not_available") ||
    lower.includes("unknown_command")
  );
}

export function mobileTriggerEmptyMessage(
  triggerKind: ComposerTriggerKind | null,
  isLoading: boolean,
  query?: string,
): string {
  if (isLoading) {
    return triggerKind === "path" ? "Searching files…" : "Loading…";
  }
  const trimmed = query?.trim() ?? "";
  switch (triggerKind) {
    case "pull-request":
      return trimmed ? `No pull requests matching "#${trimmed}".` : "No matching pull requests.";
    case "path":
      return trimmed ? `No matching mentions for "@${trimmed}".` : "No matching mentions.";
    case "skill":
      return trimmed ? `No skills matching "$${trimmed}".` : "No skills found.";
    case "slash-command":
      return trimmed ? `No command or skill matching "/${trimmed}".` : "No matching commands.";
    default:
      return "No results.";
  }
}

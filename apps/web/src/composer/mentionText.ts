// Text matching for the composer's "@", "$" and "/" menus: folding, the match tiers and their scores.
// A menu scores thousands of thread titles per keystroke, so everything that depends only on the text being searched
// (its folded form, word starts and letter mask) is prepared once and kept with the candidate (mentionRanking.ts).
// Pure, deterministic, zero DOM/IO dependencies.

export type TextMatchTier =
  | "none"
  | "empty"
  | "exact"
  | "prefix"
  | "word-prefix"
  | "acronym"
  | "choseong"
  | "boundary-substring"
  | "segment-fuzzy"
  | "midword-substring"
  | "scattered";

export type SecondaryFieldKind = "description" | "path" | "title" | "other";

export type MatchedFieldKind = "primary" | "alias" | "secondary";

const MAX_FZF_TARGET_LENGTH = 256;

const LATIN_COMBINING_MARKS = /[\u0300-\u036f]/g;
// ASCII, Hangul syllables, common Han ideographs and a few punctuation marks: Unicode normalization leaves such text as it
// is and lowercasing keeps every index, so folding it is toLowerCase alone.
const PLAIN_TEXT = /^[\u0000-\u007f\u00b7\u2013\u2014\u2018\u2019\u201c\u201d\u2022\u2192\u4e00-\u9fff\uac00-\ud7a3]*$/;

/** Full 19-choseong Hangul initial consonant table (Unicode 0xAC00..0xD7A3). */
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
const HANGUL_CHOSEONG_STRIDE = 588; // 21 jungseong * 28 jongseong

/**
 * NFKD-folds Latin diacritics, recomposes Hangul/CJK to NFC, and lowercases.
 */
export function foldSearchText(value: string): string {
  if (!value) return "";
  if (PLAIN_TEXT.test(value)) return value.toLowerCase();
  return value.normalize("NFKD").replace(LATIN_COMBINING_MARKS, "").normalize("NFC").toLowerCase();
}

/** Extracts Hangul choseong initials for every Hangul syllable while leaving other characters intact. */
export function extractHangulChoseong(text: string): string {
  if (!text) return "";
  const nfc = text.normalize("NFC");
  const parts: string[] = [];
  for (let i = 0; i < nfc.length; i += 1) {
    const code = nfc.charCodeAt(i);
    if (code >= HANGUL_SYLLABLE_START && code <= HANGUL_SYLLABLE_END) {
      const idx = Math.floor((code - HANGUL_SYLLABLE_START) / HANGUL_CHOSEONG_STRIDE);
      parts.push(HANGUL_CHOSEONG[idx] ?? "");
    } else {
      parts.push(nfc[i] ?? "");
    }
  }
  return parts.join("");
}

/** True when `query` is non-empty and consists only of Hangul choseong consonants (ignoring spaces). */
function isHangulChoseongQuery(query: string): boolean {
  const compact = query.replace(/\s+/g, "");
  if (compact.length === 0) return false;
  for (let i = 0; i < compact.length; i += 1) {
    if (!HANGUL_CHOSEONG_SET.has(compact[i] ?? "")) return false;
  }
  return true;
}

function isSeparatorChar(ch: string): boolean {
  return (
    ch === " " ||
    ch === "\t" ||
    ch === "-" ||
    ch === "_" ||
    ch === "." ||
    ch === "/" ||
    ch === "\\" ||
    ch === ":" ||
    ch === "#" ||
    ch === "(" ||
    ch === ")" ||
    ch === "[" ||
    ch === "]"
  );
}

function isAsciiUpper(ch: string): boolean {
  return ch >= "A" && ch <= "Z";
}

function isAsciiLower(ch: string): boolean {
  return ch >= "a" && ch <= "z";
}

function isAsciiDigit(ch: string): boolean {
  return ch >= "0" && ch <= "9";
}

interface WordStart {
  /** Position in the NFC text. */
  readonly index: number;
  readonly char: string;
  /** The folded text from this word on: an offset into the folded target, or the text itself where folding moved it. */
  readonly rest: number | string;
}

/** A text to search in, with everything a match needs that does not depend on the query. */
export interface PreparedText {
  readonly raw: string;
  readonly nfc: string;
  readonly folded: string;
  readonly plain: boolean;
  /** One bit per letter present; a query with a bit missing here cannot match a plain text. */
  readonly letters: number;
  /** Word starts, made by the first query that has to look at words. */
  words?: ReadonlyArray<WordStart>;
  /** The words' first letters, made by the first query that finds no substring. */
  initials?: string;
  /** Choseong of the raw text, made by the first choseong query. */
  choseong?: string;
}

/** A query token, prepared once per ranking pass. */
export interface PreparedToken {
  readonly folded: string;
  readonly letters: number;
  /** The query without spaces when it is choseong only, else null. */
  readonly choseong: string | null;
}

export interface FieldMatchResult {
  readonly m: number;
  readonly tier: TextMatchTier;
  readonly span: number;
  readonly matchedField?: MatchedFieldKind | undefined;
}

/** a-z take 26 bits, digits one, everything else shares the last five. */
function lettersOf(folded: string): number {
  let letters = 0;
  for (let i = 0; i < folded.length; i += 1) {
    const code = folded.charCodeAt(i);
    const bit = code >= 97 && code <= 122 ? code - 97 : code >= 48 && code <= 57 ? 26 : 27 + (code % 5);
    letters |= 1 << bit;
  }
  return letters;
}

/**
 * Word starts on the original (case-preserving, NFC-normalized) text, so camelCase (`VisualStudioCode`, `VSCode`) and
 * `-_./:` boundaries both register cleanly.
 */
function wordStartsOf(nfc: string, folded: string, plain: boolean): WordStart[] {
  const starts: WordStart[] = [];
  for (let i = 0; i < nfc.length; i += 1) {
    const ch = nfc[i] ?? "";
    if (isSeparatorChar(ch)) continue;
    const prev = i > 0 ? (nfc[i - 1] ?? "") : "";
    const next = i + 1 < nfc.length ? (nfc[i + 1] ?? "") : "";
    const isStart =
      i === 0 ||
      isSeparatorChar(prev) ||
      (isAsciiUpper(ch) && isAsciiLower(prev)) ||
      (isAsciiUpper(ch) && isAsciiUpper(prev) && isAsciiLower(next)) ||
      (isAsciiDigit(ch) && !isAsciiDigit(prev));
    if (!isStart) continue;
    if (plain) {
      starts.push({ index: i, char: folded[i] ?? "", rest: i });
      continue;
    }
    const foldedChar = foldSearchText(ch);
    if (foldedChar.length === 0) continue;
    const rest = foldSearchText(nfc.slice(i));
    starts.push({ index: i, char: foldedChar[0] ?? "", rest: folded.endsWith(rest) ? folded.length - rest.length : rest });
  }
  return starts;
}

export function prepareText(raw: string): PreparedText {
  const plain = PLAIN_TEXT.test(raw);
  const folded = foldSearchText(raw);
  const nfc = plain ? raw : raw.normalize("NFC");
  return { raw, nfc, folded, plain, letters: lettersOf(folded) };
}

function wordsOf(text: PreparedText): ReadonlyArray<WordStart> {
  return (text.words ??= wordStartsOf(text.nfc, text.folded, text.plain));
}

export function prepareToken(raw: string, folded: string): PreparedToken {
  return { folded, letters: lettersOf(folded), choseong: isHangulChoseongQuery(raw) ? raw.replace(/\s+/g, "") : null };
}

function matchAcronym(query: string, target: PreparedText): { readonly span: number } | null {
  if (query.length < 2) return null;
  // Match contiguous word/camelCase/separator initials (e.g. `vsc` -> Visual Studio Code, `gd` -> goat-discipline).
  const words = wordsOf(target);
  const at = (target.initials ??= words.map((word) => word.char).join("")).indexOf(query);
  const first = words[at];
  const last = words[at + query.length - 1];
  return at >= 0 && first && last ? { span: last.index - first.index + 1 } : null;
}

function matchHangulChoseong(compactQuery: string, target: PreparedText): { readonly span: number } | null {
  const targetChoseong = (target.choseong ??= extractHangulChoseong(target.raw));
  // 1. Direct match in target choseong (preserves exact spacing / contiguity).
  const directIdx = targetChoseong.indexOf(compactQuery);
  if (directIdx >= 0) {
    return { span: compactQuery.length };
  }
  // 2. Match ignoring spaces in target choseong (e.g., `ㅋㅋㅇ` across spaced Korean titles).
  let qi = 0;
  let firstIdx = -1;
  let lastIdx = -1;
  for (let ti = 0; ti < targetChoseong.length && qi < compactQuery.length; ti += 1) {
    const ch = targetChoseong[ti] ?? "";
    if (ch === " ") continue;
    if (ch === compactQuery[qi]) {
      if (firstIdx === -1) firstIdx = ti;
      lastIdx = ti;
      qi += 1;
    } else if (qi > 0) {
      // Restart contiguous choseong match from current position
      qi = ch === compactQuery[0] ? 1 : 0;
      firstIdx = qi === 1 ? ti : -1;
      lastIdx = firstIdx;
    }
  }
  if (qi === compactQuery.length && firstIdx >= 0) {
    return { span: lastIdx - firstIdx + 1 };
  }
  return null;
}

function fzfBoundaryBonus(rawTarget: string, index: number): number {
  if (index === 0) return 10;
  const prev = rawTarget[index - 1] ?? "";
  const curr = rawTarget[index] ?? "";
  if (prev === " " || prev === "\t") return 10;
  if (prev === "/" || prev === "\\") return 9;
  if (prev === "-" || prev === "_" || prev === "." || prev === ":" || prev === "#") return 8;
  if ((isAsciiLower(prev) && isAsciiUpper(curr)) || (!isAsciiDigit(prev) && isAsciiDigit(curr))) {
    return 7;
  }
  return 0;
}

/** True when `text` holds `query` as a subsequence within some window of at most `maxSpan` characters. */
function fitsWindow(query: string, text: string, maxSpan: number): boolean {
  const first = query.charCodeAt(0);
  for (let start = 0; start <= text.length - query.length; start += 1) {
    if (text.charCodeAt(start) !== first) continue;
    const end = Math.min(text.length, start + maxSpan);
    let matched = 1;
    for (let i = start + 1; i < end && matched < query.length; i += 1) {
      if (text.charCodeAt(i) === query.charCodeAt(matched)) matched += 1;
    }
    if (matched === query.length) return true;
  }
  return false;
}

// The scorer's rows, reused by every call: thousands of titles per keystroke would each allocate them.
const fzfRow = () => new Int32Array(MAX_FZF_TARGET_LENGTH);
const FZF_ROWS = [fzfRow(), fzfRow(), fzfRow(), fzfRow(), fzfRow(), fzfRow(), fzfRow(), fzfRow()] as const;
const FZF_BONUSES = fzfRow();

/**
 * Bounded fzf-v2 style DP scorer for scattered subsequence matches.
 * Constants: char +16, boundary +10 (start/ws) / +9 (path) / +8 (sep), camel/digit +7,
 * consecutive +4, first-char bonus x2, gap -3 open / -1 extend. Target capped at 256 chars.
 * Normalized into [0.20, 0.49] (strictly < 0.50 so scattered never beats mid-word or triggers latches).
 */
export function scoreFzfScattered(
  foldedQuery: string,
  rawTarget: string,
  foldedTargetInput?: string,
): { readonly score: number; readonly span: number } | null {
  if (!foldedQuery || !rawTarget) return null;
  const cappedRaw = rawTarget.slice(0, MAX_FZF_TARGET_LENGTH);
  const foldedTarget = (foldedTargetInput ?? foldSearchText(cappedRaw)).slice(
    0,
    MAX_FZF_TARGET_LENGTH,
  );
  const qLen = foldedQuery.length;
  const tLen = foldedTarget.length;
  if (qLen === 0 || qLen > tLen) return null;

  // The best match spans at least the shortest window holding the query, so a sprawling one (rejected below) and a
  // target without the query never reach the DP.
  if (!fitsWindow(foldedQuery, foldedTarget, qLen * 3)) return null;

  const NEG_INF = -1_000_000;
  // M[j] = best score matching query[0..i] ending WITH target[j] matched
  // D[j] = best score matching query[0..i] within target[0..j] (ending at or before j)
  let [prevM, prevD, prevFirst, prevDFirst, currM, currD, currFirst, currDFirst] = FZF_ROWS;
  prevM.fill(NEG_INF, 0, tLen);
  prevD.fill(NEG_INF, 0, tLen);
  prevFirst.fill(-1, 0, tLen);
  prevDFirst.fill(-1, 0, tLen);

  const bonuses = FZF_BONUSES;
  for (let j = 0; j < tLen; j += 1) {
    bonuses[j] = fzfBoundaryBonus(cappedRaw, j);
  }

  for (let i = 0; i < qLen; i += 1) {
    currM.fill(NEG_INF, 0, tLen);
    currD.fill(NEG_INF, 0, tLen);
    currFirst.fill(-1, 0, tLen);
    currDFirst.fill(-1, 0, tLen);
    const qCh = foldedQuery[i];

    for (let j = i; j < tLen; j += 1) {
      if (foldedTarget[j] === qCh) {
        const b = bonuses[j] ?? 0;
        if (i === 0) {
          currM[j] = 16 + b * 2;
          currFirst[j] = j;
        } else {
          // Option 1: consecutive match from (i - 1, j - 1)
          const consecPrev = prevM[j - 1] ?? NEG_INF;
          let best = NEG_INF;
          let bestStart = -1;
          if (consecPrev > NEG_INF / 2) {
            best = consecPrev + 16 + Math.max(4, b);
            bestStart = prevFirst[j - 1] ?? -1;
          }
          // Option 2: gapped match from best D at j - 1 (already includes gap penalties up to j - 1)
          const gapPrev = prevD[j - 1] ?? NEG_INF;
          if (gapPrev > NEG_INF / 2) {
            // If gapPrev came from j - 1 directly (no gap yet), we open a gap (-3) only if j - 1 was NOT consecutive.
            // Specifically prevD[j - 1] tracks gap extension from the last match; open gap penalty is applied on transition.
            const candidateScore = gapPrev + 16 + b;
            if (candidateScore > best) {
              best = candidateScore;
              bestStart = prevDFirst[j - 1] ?? -1;
            }
          }
          currM[j] = best;
          currFirst[j] = bestStart;
        }
      }

      // Propagate D[j] = max(currM[j], currD[j - 1] - 1, currM[j - 1] - 3)
      // Wait: to accurately distinguish opening a gap (-3) vs extending (-1):
      // From currM[j] (just matched at j): score is currM[j].
      // To carry forward to j + 1:
      //   - from currM[j - 1] (opening 1-char gap at j): currM[j - 1] - 3
      //   - from currD[j - 1] (extending existing gap at j): currD[j - 1] - 1
      let dBest = currM[j] ?? NEG_INF;
      let dFirst = currFirst[j] ?? -1;
      if (j > 0) {
        const openGap = (currM[j - 1] ?? NEG_INF) - 3;
        if (openGap > dBest) {
          dBest = openGap;
          dFirst = currFirst[j - 1] ?? -1;
        }
        const extendGap = (currD[j - 1] ?? NEG_INF) - 1;
        if (extendGap > dBest) {
          dBest = extendGap;
          dFirst = currDFirst[j - 1] ?? -1;
        }
      }
      currD[j] = dBest;
      currDFirst[j] = dFirst;
    }

    [prevM, currM] = [currM, prevM];
    [prevD, currD] = [currD, prevD];
    [prevFirst, currFirst] = [currFirst, prevFirst];
    [prevDFirst, currDFirst] = [currDFirst, prevDFirst];
  }

  let bestScore = NEG_INF;
  let bestSpan = tLen;
  for (let j = qLen - 1; j < tLen; j += 1) {
    const score = prevM[j] ?? NEG_INF;
    if (score > bestScore) {
      bestScore = score;
      const start = prevFirst[j] ?? 0;
      bestSpan = Math.max(qLen, j - start + 1);
    }
  }
  if (bestScore <= NEG_INF / 2) return null;
  // Reject sprawling cross-word scattered matches (span > qLen * 3).
  if (bestSpan > qLen * 3) return null;

  // Normalize into [0.20, 0.49] relative to theoretical best consecutive match for this query length.
  const maxPossible = 16 * qLen + 20 + Math.max(0, qLen - 1) * 10;
  const minFloor = Math.min(0, 16 * qLen - 3 * qLen - Math.min(64, tLen - qLen));
  const denom = Math.max(1, maxPossible - minFloor);
  const norm = Math.max(0, Math.min(1, (bestScore - minFloor) / denom));
  return {
    score: 0.2 + 0.29 * norm,
    span: bestSpan,
  };
}

/**
 * Tight single-segment boundary-anchored fuzzy match (e.g. `lop` in `cxc-loop` or `loop`):
 * starts at a word/segment boundary, never crosses any separator char, and `span <= qLen + 2`
 * (at most 2 skipped chars within a single word segment).
 */
function matchSegmentFuzzy(
  foldedQuery: string,
  target: PreparedText,
): { readonly span: number } | null {
  const qLen = foldedQuery.length;
  if (qLen < 3) return null;
  const { nfc } = target;
  const firstCh = foldedQuery[0] ?? "";
  let bestSpan = -1;

  for (const ws of wordsOf(target)) {
    if (ws.char !== firstCh) continue;
    let segEnd = ws.index;
    while (segEnd < nfc.length && !isSeparatorChar(nfc[segEnd] ?? "")) {
      segEnd += 1;
    }
    const segment = target.plain ? target.folded.slice(ws.index, segEnd) : foldSearchText(nfc.slice(ws.index, segEnd));
    if (segment.length < qLen || segment[0] !== firstCh) continue;

    let qi = 1;
    let lastIdx = 0;
    for (let si = 1; si < segment.length && qi < qLen; si += 1) {
      if (segment[si] === foldedQuery[qi]) {
        lastIdx = si;
        qi += 1;
      }
    }
    if (qi === qLen) {
      const span = lastIdx + 1;
      if (span <= qLen + 2 && (bestSpan === -1 || span < bestSpan)) {
        bestSpan = span;
      }
    }
  }

  return bestSpan >= 0 ? { span: bestSpan } : null;
}

function findBoundarySubstring(foldedTarget: string, foldedQuery: string): boolean {
  let idx = foldedTarget.indexOf(foldedQuery);
  while (idx >= 0) {
    if (idx === 0 || isSeparatorChar(foldedTarget[idx - 1] ?? "")) {
      return true;
    }
    idx = foldedTarget.indexOf(foldedQuery, idx + 1);
  }
  return false;
}

/** Scores one prepared query token against one prepared text; null when no tier matches. */
export function scoreText(
  query: PreparedToken,
  target: PreparedText,
  weight: number,
  allowScattered: boolean,
  fieldKind: MatchedFieldKind,
  secondaryKind?: SecondaryFieldKind,
): FieldMatchResult | null {
  const { folded: foldedQuery } = query;
  const { folded: foldedTarget } = target;
  if (!foldedTarget) return null;

  const isDescription = fieldKind === "secondary" && secondaryKind === "description";
  if (isDescription && foldedQuery.length < 3) {
    return null;
  }

  // Every tier except choseong needs all of the query's letters. Where folding is not one-to-one (accents, ligatures,
  // decomposed text) a word can fold differently on its own, so only plain text is rejected by its letters.
  const lettersMissing = target.plain && (query.letters & ~target.letters) !== 0;
  if (lettersMissing && (query.choseong === null || isDescription)) return null;
  const at = lettersMissing ? -1 : foldedTarget.indexOf(foldedQuery);

  if (at === 0) {
    // 1. Exact match: 1.00
    if (foldedTarget.length === foldedQuery.length) {
      return { m: 1.0 * weight, tier: "exact", span: foldedTarget.length, matchedField: fieldKind };
    }
    // 2. Prefix of target: 0.90 + 0.05 * (len(q) / len(target))
    const ratio = foldedQuery.length / Math.max(1, foldedTarget.length);
    return {
      m: (0.9 + 0.05 * Math.min(1, ratio)) * weight,
      tier: "prefix",
      span: foldedQuery.length,
      matchedField: fieldKind,
    };
  }

  // 3. Prefix of any word: 0.85
  if (at > 0 || !target.plain) {
    for (const { index, rest } of wordsOf(target)) {
      if (index === 0) continue;
      if (typeof rest === "number" ? foldedTarget.startsWith(foldedQuery, rest) : rest.startsWith(foldedQuery)) {
        return { m: 0.85 * weight, tier: "word-prefix", span: foldedQuery.length, matchedField: fieldKind };
      }
    }
  }

  // Descriptions allow ONLY exact, prefix, word-prefix, or boundary-substring (never acronym, midword, or scattered).
  if (isDescription) {
    if (at > 0 && findBoundarySubstring(foldedTarget, foldedQuery)) {
      return { m: 0.7 * weight, tier: "boundary-substring", span: foldedQuery.length, matchedField: fieldKind };
    }
    return null;
  }

  // 4. Acronym over word / camelCase / -_./ starts: 0.80
  const acronym = lettersMissing ? null : matchAcronym(foldedQuery, target);
  if (acronym) {
    return { m: 0.8 * weight, tier: "acronym", span: acronym.span, matchedField: fieldKind };
  }

  // 5. Hangul Choseong initials: 0.78
  const choseong = query.choseong === null ? null : matchHangulChoseong(query.choseong, target);
  if (choseong) {
    return { m: 0.78 * weight, tier: "choseong", span: choseong.span, matchedField: fieldKind };
  }
  if (lettersMissing) return null;

  // 6. Contiguous substring at a word/separator boundary: 0.70
  if (at > 0 && findBoundarySubstring(foldedTarget, foldedQuery)) {
    return { m: 0.7 * weight, tier: "boundary-substring", span: foldedQuery.length, matchedField: fieldKind };
  }

  // 7. Tight single-segment boundary-anchored match (0.62): strictly above midword-substring (0.55),
  // strictly gated off for apps (`allowScattered === false`) and secondary fields.
  if (allowScattered && fieldKind !== "secondary") {
    const segFuzzy = matchSegmentFuzzy(foldedQuery, target);
    if (segFuzzy) {
      return { m: 0.62 * weight, tier: "segment-fuzzy", span: segFuzzy.span, matchedField: fieldKind };
    }
  }

  // 8. Contiguous mid-word substring: 0.55
  if (at > 0) {
    return { m: 0.55 * weight, tier: "midword-substring", span: foldedQuery.length, matchedField: fieldKind };
  }

  // 9. Scattered subsequence (fzf-v2 DP, normalized into 0.20..0.49), primary/alias ONLY.
  if (!allowScattered || fieldKind === "secondary") return null;
  const fzf = scoreFzfScattered(foldedQuery, target.raw, foldedTarget);
  if (fzf) {
    return { m: fzf.score * weight, tier: "scattered", span: fzf.span, matchedField: fieldKind };
  }

  return null;
}

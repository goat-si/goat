// Pure unified mention & skill ranking engine for GOAT 2 (G37 + D-2026-12-01-Q).
// Formula (higher is better):
//   score = 100 * M + min(30, K + B + 20 * F) + L
//
// Pure, deterministic, zero DOM/IO dependencies.
import type { MentionLatchRecord, MentionUsageMetadata } from "./composerCatalogTypes.ts";

export type MentionKind = "capability" | "skill" | "app" | "window" | "tab" | "thread" | "file" | "model";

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

export interface SecondaryField {
  readonly text: string;
  /** Weight multiplier: description 0.6, path/URL 0.5, window title 0.85. */
  readonly weight: number;
  readonly kind?: SecondaryFieldKind | undefined;
}

export interface MentionStateFlags {
  readonly running?: boolean | undefined;
  readonly frontmostBeforeGoat?: boolean | undefined;
  readonly hasOnScreenWindow?: boolean | undefined;
  readonly alwaysAllowed?: boolean | undefined;
  readonly workspaceSkill?: boolean | undefined;
  readonly activeHarnessSkill?: boolean | undefined;
  readonly tabAttachedToThread?: boolean | undefined;
  readonly threadInCurrentProject?: boolean | undefined;
}

export interface MentionPickEvent {
  readonly timestamp: number;
  readonly weight?: number | undefined;
}

export interface MentionCandidateUsage {
  readonly picks?: ReadonlyArray<MentionPickEvent> | undefined;
  readonly lastUsedAt?: number | undefined;
  /** OS Spotlight / LaunchServices usage count (for apps). */
  readonly osUseCount?: number | undefined;
  /** OS Spotlight / LaunchServices last-used timestamp in epoch ms (for apps). */
  readonly osLastUsedAt?: number | undefined;
  /** Learned query latches keyed by folded query (<= 32 chars). */
  readonly latches?: Readonly<Record<string, MentionLatchRecord>> | undefined;
}

export interface RankingCandidate<T = unknown> {
  readonly id: string;
  readonly kind: MentionKind;
  readonly primary: string;
  readonly aliases?: ReadonlyArray<string> | undefined;
  readonly secondary?: ReadonlyArray<SecondaryField> | undefined;
  readonly label?: string | undefined;
  readonly state?: MentionStateFlags | undefined;
  readonly usage?: MentionCandidateUsage | undefined;
  readonly data?: T | undefined;
}

export interface RankedMention<T = unknown> {
  readonly candidate: RankingCandidate<T>;
  readonly score: number;
  readonly textMatch: number;
  readonly matchTier: TextMatchTier;
  readonly matchSpan: number;
  readonly matchedField?: MatchedFieldKind | undefined;
  readonly kindPrior: number;
  readonly stateBonus: number;
  readonly frecency: number;
  readonly latchBonus: number;
  readonly lastUsedAt: number;
}

export interface RankMentionsOptions {
  readonly now?: number | undefined;
  /** Optional usage store lookup by candidate id; merged with candidate.usage when both are present. */
  readonly getUsage?: ((id: string) => MentionUsageMetadata | null | undefined) | undefined;
}

/** Kind priors (K). */
export const KIND_PRIOR: Readonly<Record<MentionKind, number>> = {
  capability: 7,
  skill: 6,
  app: 4,
  window: 3,
  tab: 3,
  thread: 3,
  file: 2,
  model: 1,
};

/** Frecency half-lives in days (h). */
export const FRECENCY_HALF_LIFE_DAYS: Readonly<Record<MentionKind, number>> = {
  capability: 30,
  window: 1,
  tab: 1,
  thread: 3,
  app: 7,
  file: 14,
  skill: 30,
  model: 14,
};

export const SECONDARY_WEIGHT_DESCRIPTION = 0.6;
export const SECONDARY_WEIGHT_PATH_OR_URL = 0.5;
export const SECONDARY_WEIGHT_WINDOW_TITLE = 0.85;

export const MAX_LATCH_QUERY_LENGTH = 32;
export const MAX_FZF_TARGET_LENGTH = 256;
export const LATCH_DECAY_PER_DAY = 0.975;
export const LATCH_MIN_TEXT_MATCH = 0.5;
export const MAX_LATCH_BONUS = 25;

const MS_PER_DAY = 86_400_000;
const LATIN_COMBINING_MARKS = /[\u0300-\u036f]/g;
const SCORE_EPSILON = 1e-9;

/** Full 19-choseong Hangul initial consonant table (Unicode 0xAC00..0xD7A3). */
export const HANGUL_CHOSEONG = [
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
  return value.normalize("NFKD").replace(LATIN_COMBINING_MARKS, "").normalize("NFC").toLowerCase();
}

export function normalizeQueryForLatch(query: string): string {
  return foldSearchText(query).replace(/\s+/g, " ").trim().slice(0, MAX_LATCH_QUERY_LENGTH);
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
export function isHangulChoseongQuery(query: string): boolean {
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

interface WordStartInfo {
  readonly index: number;
  readonly char: string;
}

/**
 * Extracts word-start indices on the original (case-preserving, NFC-normalized) target string
 * so camelCase (`VisualStudioCode`, `VSCode`) and `-_./:` boundaries both register cleanly.
 */
function extractWordStarts(rawTarget: string): ReadonlyArray<WordStartInfo> {
  const nfc = rawTarget.normalize("NFC");
  const starts: WordStartInfo[] = [];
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
    if (isStart) {
      const folded = foldSearchText(ch);
      if (folded.length > 0) {
        starts.push({ index: i, char: folded[0] ?? "" });
      }
    }
  }
  return starts;
}

function matchAcronym(
  foldedQuery: string,
  wordStarts: ReadonlyArray<WordStartInfo>,
): { readonly span: number } | null {
  if (foldedQuery.length < 2 || wordStarts.length < foldedQuery.length) return null;
  // Match contiguous word/camelCase/separator initials (e.g. `vsc` -> Visual Studio Code, `gd` -> goat-discipline).
  const initials = wordStarts.map((w) => w.char).join("");
  const directIdx = initials.indexOf(foldedQuery);
  if (directIdx >= 0) {
    const first = wordStarts[directIdx];
    const last = wordStarts[directIdx + foldedQuery.length - 1];
    if (first && last) {
      return { span: last.index - first.index + 1 };
    }
  }
  return null;
}

function matchHangulChoseong(
  query: string,
  rawTarget: string,
): { readonly span: number } | null {
  if (!isHangulChoseongQuery(query)) return null;
  const compactQuery = query.replace(/\s+/g, "");
  const targetChoseong = extractHangulChoseong(rawTarget);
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

  // Fast subsequence pre-check before allocating DP buffers.
  let checkQ = 0;
  for (let ti = 0; ti < tLen && checkQ < qLen; ti += 1) {
    if (foldedTarget[ti] === foldedQuery[checkQ]) {
      checkQ += 1;
    }
  }
  if (checkQ < qLen) return null;

  const NEG_INF = -1_000_000;
  // M[j] = best score matching query[0..i] ending WITH target[j] matched
  // D[j] = best score matching query[0..i] within target[0..j] (ending at or before j)
  let prevM = new Int32Array(tLen).fill(NEG_INF);
  let prevD = new Int32Array(tLen).fill(NEG_INF);
  let prevFirst = new Int32Array(tLen).fill(-1);
  let prevDFirst = new Int32Array(tLen).fill(-1);

  const bonuses = new Int32Array(tLen);
  for (let j = 0; j < tLen; j += 1) {
    bonuses[j] = fzfBoundaryBonus(cappedRaw, j);
  }

  for (let i = 0; i < qLen; i += 1) {
    const currM = new Int32Array(tLen).fill(NEG_INF);
    const currD = new Int32Array(tLen).fill(NEG_INF);
    const currFirst = new Int32Array(tLen).fill(-1);
    const currDFirst = new Int32Array(tLen).fill(-1);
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

    prevM = currM;
    prevD = currD;
    prevFirst = currFirst;
    prevDFirst = currDFirst;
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
  rawTarget: string,
  wordStarts: ReadonlyArray<WordStartInfo>,
): { readonly span: number } | null {
  const qLen = foldedQuery.length;
  if (qLen < 3) return null;
  const nfc = rawTarget.normalize("NFC");
  const firstCh = foldedQuery[0] ?? "";
  let bestSpan = -1;

  for (const ws of wordStarts) {
    if (ws.char !== firstCh) continue;
    let segEnd = ws.index;
    while (segEnd < nfc.length && !isSeparatorChar(nfc[segEnd] ?? "")) {
      segEnd += 1;
    }
    const segment = foldSearchText(nfc.slice(ws.index, segEnd));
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

interface FieldMatchResult {
  readonly m: number;
  readonly tier: TextMatchTier;
  readonly span: number;
  readonly matchedField?: MatchedFieldKind | undefined;
}

function scoreFieldToken(
  foldedQuery: string,
  rawQuery: string,
  rawTarget: string,
  weight: number,
  allowScattered: boolean,
  fieldKind: MatchedFieldKind,
  secondaryKind?: SecondaryFieldKind,
): FieldMatchResult | null {
  if (!rawTarget) return null;
  const foldedTarget = foldSearchText(rawTarget);
  if (!foldedTarget) return null;

  const isDescription = fieldKind === "secondary" && secondaryKind === "description";
  if (isDescription && foldedQuery.length < 3) {
    return null;
  }

  // 1. Exact match: 1.00
  if (foldedTarget === foldedQuery) {
    return { m: 1.0 * weight, tier: "exact", span: foldedTarget.length, matchedField: fieldKind };
  }

  // 2. Prefix of target: 0.90 + 0.05 * (len(q) / len(target))
  if (foldedTarget.startsWith(foldedQuery)) {
    const ratio = foldedQuery.length / Math.max(1, foldedTarget.length);
    return {
      m: (0.9 + 0.05 * Math.min(1, ratio)) * weight,
      tier: "prefix",
      span: foldedQuery.length,
      matchedField: fieldKind,
    };
  }

  // 3. Prefix of any word: 0.85
  const wordStarts = extractWordStarts(rawTarget);
  for (const ws of wordStarts) {
    if (ws.index === 0) continue;
    // Check folded substring from this word start
    const slice = foldSearchText(rawTarget.normalize("NFC").slice(ws.index));
    if (slice.startsWith(foldedQuery)) {
      return { m: 0.85 * weight, tier: "word-prefix", span: foldedQuery.length, matchedField: fieldKind };
    }
  }

  // Descriptions allow ONLY exact, prefix, word-prefix, or boundary-substring (never acronym, midword, or scattered).
  if (isDescription) {
    if (findBoundarySubstring(foldedTarget, foldedQuery)) {
      return {
        m: 0.7 * weight,
        tier: "boundary-substring",
        span: foldedQuery.length,
        matchedField: fieldKind,
      };
    }
    return null;
  }

  // 4. Acronym over word / camelCase / -_./ starts: 0.80
  const acronym = matchAcronym(foldedQuery, wordStarts);
  if (acronym) {
    return { m: 0.8 * weight, tier: "acronym", span: acronym.span, matchedField: fieldKind };
  }

  // 5. Hangul Choseong initials: 0.78
  const choseong = matchHangulChoseong(rawQuery, rawTarget);
  if (choseong) {
    return { m: 0.78 * weight, tier: "choseong", span: choseong.span, matchedField: fieldKind };
  }

  // 6. Contiguous substring at a word/separator boundary: 0.70
  if (findBoundarySubstring(foldedTarget, foldedQuery)) {
    return {
      m: 0.7 * weight,
      tier: "boundary-substring",
      span: foldedQuery.length,
      matchedField: fieldKind,
    };
  }

  // 7. Tight single-segment boundary-anchored match (0.62): strictly above midword-substring (0.55),
  // strictly gated off for apps (`allowScattered === false`) and secondary fields.
  if (allowScattered && fieldKind !== "secondary") {
    const segFuzzy = matchSegmentFuzzy(foldedQuery, rawTarget, wordStarts);
    if (segFuzzy) {
      return {
        m: 0.62 * weight,
        tier: "segment-fuzzy",
        span: segFuzzy.span,
        matchedField: fieldKind,
      };
    }
  }

  // 8. Contiguous mid-word substring: 0.55
  if (foldedTarget.indexOf(foldedQuery) >= 0) {
    return {
      m: 0.55 * weight,
      tier: "midword-substring",
      span: foldedQuery.length,
      matchedField: fieldKind,
    };
  }

  // 9. Scattered subsequence (fzf-v2 DP, normalized into 0.20..0.49) — primary/alias ONLY.
  if (!allowScattered || fieldKind === "secondary") return null;
  const fzf = scoreFzfScattered(foldedQuery, rawTarget, foldedTarget);
  if (fzf) {
    return { m: fzf.score * weight, tier: "scattered", span: fzf.span, matchedField: fieldKind };
  }

  return null;
}

interface WeightedTargetField {
  readonly raw: string;
  readonly weight: number;
  readonly fieldKind: MatchedFieldKind;
  readonly secondaryKind?: SecondaryFieldKind | undefined;
}

const FIELD_KIND_PRIORITY: Readonly<Record<MatchedFieldKind, number>> = {
  primary: 0,
  alias: 1,
  secondary: 2,
};

function collectCandidateFields(candidate: RankingCandidate): ReadonlyArray<WeightedTargetField> {
  const fields: WeightedTargetField[] = [];
  if (candidate.primary) {
    fields.push({ raw: candidate.primary, weight: 1.0, fieldKind: "primary" });
  }
  if (candidate.aliases) {
    for (const alias of candidate.aliases) {
      if (alias) fields.push({ raw: alias, weight: 1.0, fieldKind: "alias" });
    }
  }
  if (candidate.secondary) {
    for (const sec of candidate.secondary) {
      if (sec.text) {
        fields.push({
          raw: sec.text,
          weight: sec.weight,
          fieldKind: "secondary",
          secondaryKind: sec.kind ?? "other",
        });
      }
    }
  }
  return fields;
}

function bestFieldMatch(
  foldedToken: string,
  rawToken: string,
  fields: ReadonlyArray<WeightedTargetField>,
  allowScattered: boolean,
): FieldMatchResult | null {
  let best: FieldMatchResult | null = null;
  for (const field of fields) {
    const fieldAllowScattered = allowScattered && field.fieldKind !== "secondary";
    const res = scoreFieldToken(
      foldedToken,
      rawToken,
      field.raw,
      field.weight,
      fieldAllowScattered,
      field.fieldKind,
      field.secondaryKind,
    );
    if (!res) continue;
    if (
      !best ||
      res.m > best.m + SCORE_EPSILON ||
      (Math.abs(res.m - best.m) <= SCORE_EPSILON &&
        (res.span < best.span ||
          (res.span === best.span &&
            FIELD_KIND_PRIORITY[res.matchedField ?? "secondary"] <
              FIELD_KIND_PRIORITY[best.matchedField ?? "secondary"])))
    ) {
      best = res;
    }
  }
  return best;
}

/**
 * Evaluates text match `M` (0..1) across a candidate's primary, alias, and secondary fields.
 * Enforces multi-token semantics, the noise gate (`M < 0.20`, or `M < 0.55` when `|q| <= 2`),
 * and the app gate (apps never match scattered subsequences).
 */
export function evaluateTextMatch(
  candidate: RankingCandidate,
  rawQuery: string,
): FieldMatchResult | null {
  const trimmedRaw = rawQuery.trim().replace(/\s+/g, " ");
  const foldedQuery = foldSearchText(trimmedRaw);
  if (!foldedQuery) {
    return { m: 0, tier: "empty", span: 0, matchedField: "primary" };
  }

  const fields = collectCandidateFields(candidate);
  const allowScattered = candidate.kind !== "app";
  const rawTokens = trimmedRaw.split(" ").filter((t) => t.length > 0);
  const foldedTokens = foldedQuery.split(" ").filter((t) => t.length > 0);

  let result: FieldMatchResult | null;
  if (foldedTokens.length <= 1) {
    result = bestFieldMatch(foldedQuery, trimmedRaw, fields, allowScattered);
  } else {
    // Multi-token query (e.g. `pr 123`): every token must hit some field.
    let tokenSum = 0;
    let totalSpan = 0;
    let allScattered = true;
    let bestTokenTier: TextMatchTier = "scattered";
    let allSecondary = true;
    let anyPrimary = false;
    for (let i = 0; i < foldedTokens.length; i += 1) {
      const ft = foldedTokens[i] ?? "";
      const rt = rawTokens[i] ?? ft;
      // Tokens after the first require non-scattered hits so natural prose like "@jun can you" never matches scattered letters.
      const hit = bestFieldMatch(ft, rt, fields, i === 0 ? allowScattered : false);
      if (!hit) return null;
      tokenSum += hit.m;
      totalSpan += hit.span;
      if (hit.tier !== "scattered") {
        allScattered = false;
        bestTokenTier = hit.tier;
      }
      if (hit.matchedField !== "secondary") {
        allSecondary = false;
      }
      if (hit.matchedField === "primary") {
        anyPrimary = true;
      }
    }
    const meanTokenM = tokenSum / foldedTokens.length;
    const phraseHit = bestFieldMatch(foldedQuery, trimmedRaw, fields, allowScattered);
    const phraseM = phraseHit ? phraseHit.m : 0;
    const isScatteredOnly = allScattered && (!phraseHit || phraseHit.tier === "scattered");
    const usePhrase = Boolean(phraseHit && phraseM > meanTokenM);
    const baseM = usePhrase ? phraseM : meanTokenM;
    const adjustedM = Math.max(0, baseM - (isScatteredOnly ? 0.05 : 0));
    const tokenMatchedField: MatchedFieldKind = allSecondary
      ? "secondary"
      : anyPrimary
        ? "primary"
        : "alias";
    result = {
      m: adjustedM,
      tier: usePhrase && phraseHit ? phraseHit.tier : bestTokenTier,
      span: usePhrase && phraseHit ? phraseHit.span : totalSpan,
      matchedField: usePhrase && phraseHit ? phraseHit.matchedField : tokenMatchedField,
    };
  }

  if (!result) return null;

  // Noise gate: drop M < 0.20; when |q| <= 2 keep only M >= 0.55.
  if (result.m < 0.2) return null;
  if (foldedQuery.length <= 2 && result.m < 0.55) return null;

  return result;
}

/** Computes state bonus (B) for a candidate. */
export function computeStateBonus(state: MentionStateFlags | undefined): number {
  if (!state) return 0;
  let bonus = 0;
  if (state.running) bonus += 6;
  if (state.frontmostBeforeGoat) bonus += 6;
  if (state.hasOnScreenWindow) bonus += 2;
  if (state.alwaysAllowed) bonus += 3;
  if (state.workspaceSkill) bonus += 3;
  if (state.activeHarnessSkill) bonus += 1;
  if (state.tabAttachedToThread) bonus += 4;
  if (state.threadInCurrentProject) bonus += 2;
  return bonus;
}

function mergeUsage(
  candidateUsage: MentionCandidateUsage | undefined,
  storeUsage: MentionUsageMetadata | null | undefined,
): MentionCandidateUsage | undefined {
  if (!candidateUsage && !storeUsage) return undefined;
  if (!storeUsage) return candidateUsage;
  const picks: MentionPickEvent[] = [];
  if (candidateUsage?.picks) {
    for (const p of candidateUsage.picks) picks.push(p);
  }
  if (storeUsage.pickTimestamps) {
    for (const ts of storeUsage.pickTimestamps) picks.push({ timestamp: ts, weight: 1 });
  }
  const latches: Record<string, MentionLatchRecord> = {};
  if (candidateUsage?.latches) {
    for (const [k, v] of Object.entries(candidateUsage.latches)) {
      latches[k] = v;
    }
  }
  if (storeUsage.latches) {
    for (const [k, v] of Object.entries(storeUsage.latches)) {
      const existing = latches[k];
      if (!existing || v.updatedAt >= existing.updatedAt) {
        latches[k] = v;
      }
    }
  }
  const lastUsedAt = Math.max(
    candidateUsage?.lastUsedAt ?? 0,
    storeUsage.lastUsedAt ?? 0,
  );
  return {
    picks,
    ...(lastUsedAt > 0 ? { lastUsedAt } : {}),
    ...(candidateUsage?.osUseCount !== undefined ? { osUseCount: candidateUsage.osUseCount } : {}),
    ...(candidateUsage?.osLastUsedAt !== undefined
      ? { osLastUsedAt: candidateUsage.osLastUsedAt }
      : {}),
    latches,
  };
}

/**
 * Computes frecency `F` in [0, 1].
 * - GOAT usage: `S = sum w_i * 2^(-age_i / h)`, `F_goat = min(1, log2(1 + S) / log2(9))`.
 * - For apps, also incorporates macOS Spotlight / OS usage:
 *   `F_os = min(1, 2^(-age_days / 7) * log2(1 + useCount) / log2(65))`,
 *   `F = max(F_goat, 0.6 * F_os)`.
 */
export function computeFrecency(
  kind: MentionKind,
  usage: MentionCandidateUsage | undefined,
  now: number,
): number {
  if (!usage) return 0;
  const halfLife = FRECENCY_HALF_LIFE_DAYS[kind];
  let sum = 0;
  if (usage.picks && usage.picks.length > 0) {
    for (const pick of usage.picks) {
      const ageDays = Math.max(0, (now - pick.timestamp) / MS_PER_DAY);
      const weight = pick.weight ?? 1;
      sum += weight * Math.pow(2, -ageDays / halfLife);
    }
  }
  const fGoat = sum > 0 ? Math.min(1, Math.log2(1 + sum) / Math.log2(9)) : 0;

  if (kind === "app" && usage.osUseCount && usage.osUseCount > 0) {
    const osLastUsed = usage.osLastUsedAt ?? usage.lastUsedAt ?? now;
    const osAgeDays = Math.max(0, (now - osLastUsed) / MS_PER_DAY);
    const fOs = Math.min(
      1,
      (Math.pow(2, -osAgeDays / 7) * Math.log2(1 + usage.osUseCount)) / Math.log2(65),
    );
    return Math.max(fGoat, 0.6 * fOs);
  }

  return fGoat;
}

/**
 * Computes learned query latch `L` in [0, 25].
 * Applied ONLY when `M >= 0.5` and match is non-scattered.
 * Decays `u` by `0.975^days`; `L = min(25, 2.5 * u * (exact ? 2 : 1))`.
 */
export function computeLatchBonus(
  foldedQuery: string,
  textMatch: number,
  matchTier: TextMatchTier,
  usage: MentionCandidateUsage | undefined,
  now: number,
): number {
  if (!foldedQuery || textMatch < LATCH_MIN_TEXT_MATCH || matchTier === "scattered") return 0;
  const latches = usage?.latches;
  if (!latches) return 0;

  const q = foldedQuery.slice(0, MAX_LATCH_QUERY_LENGTH);
  let best = 0;
  for (const [storedQuery, record] of Object.entries(latches)) {
    if (!storedQuery || record.u <= 0) continue;
    const isExact = storedQuery === q;
    const isPrefixMatch = !isExact && (q.startsWith(storedQuery) || storedQuery.startsWith(q));
    if (!isExact && !isPrefixMatch) continue;
    const ageDays = Math.max(0, (now - record.updatedAt) / MS_PER_DAY);
    const decayedU = record.u * Math.pow(LATCH_DECAY_PER_DAY, ageDays);
    const candidateL = Math.min(MAX_LATCH_BONUS, 2.5 * decayedU * (isExact ? 2 : 1));
    if (candidateL > best) best = candidateL;
  }
  return best;
}

/**
 * Ranks a list of candidates for `rawQuery` using the unified GOAT 2 scoring formula and tie-breakers.
 */
export function rankMentions<T>(
  candidates: ReadonlyArray<RankingCandidate<T>>,
  rawQuery: string,
  options?: RankMentionsOptions,
): RankedMention<T>[] {
  const now = options?.now ?? Date.now();
  const foldedQuery = normalizeQueryForLatch(rawQuery);
  const ranked: RankedMention<T>[] = [];

  for (const candidate of candidates) {
    const match = evaluateTextMatch(candidate, rawQuery);
    if (!match) continue;

    const usage = mergeUsage(candidate.usage, options?.getUsage?.(candidate.id));
    const kindPrior = KIND_PRIOR[candidate.kind];
    const stateBonus = computeStateBonus(candidate.state);
    const frecency = computeFrecency(candidate.kind, usage, now);
    const latchBonus = computeLatchBonus(foldedQuery, match.m, match.tier, usage, now);

    const priorBlock = Math.min(30, kindPrior + stateBonus + 20 * frecency);
    const score = 100 * match.m + priorBlock + latchBonus;
    const lastUsedAt = Math.max(usage?.lastUsedAt ?? 0, usage?.osLastUsedAt ?? 0);

    ranked.push({
      candidate,
      score,
      textMatch: match.m,
      matchTier: match.tier,
      matchSpan: match.span,
      ...(match.matchedField !== undefined ? { matchedField: match.matchedField } : {}),
      kindPrior,
      stateBonus,
      frecency,
      latchBonus,
      lastUsedAt,
    });
  }

  ranked.sort((a, b) => {
    if (Math.abs(b.score - a.score) > SCORE_EPSILON) return b.score - a.score;
    if (Math.abs(b.textMatch - a.textMatch) > SCORE_EPSILON) return b.textMatch - a.textMatch;
    if (a.matchSpan !== b.matchSpan) return a.matchSpan - b.matchSpan;
    const labelA = a.candidate.label ?? a.candidate.primary;
    const labelB = b.candidate.label ?? b.candidate.primary;
    if (labelA.length !== labelB.length) return labelA.length - labelB.length;
    const runA = a.candidate.state?.running ? 1 : 0;
    const runB = b.candidate.state?.running ? 1 : 0;
    if (runB !== runA) return runB - runA;
    if (b.lastUsedAt !== a.lastUsedAt) return b.lastUsedAt - a.lastUsedAt;
    const cmp = labelA.localeCompare(labelB);
    if (cmp !== 0) return cmp;
    return a.candidate.id.localeCompare(b.candidate.id);
  });

  return ranked;
}

/**
 * Legacy GOAT 1 alphabetical prefix filter retained for explicit regression comparison tests.
 */
export function rankMentionsV1Legacy<T>(
  candidates: ReadonlyArray<RankingCandidate<T>>,
  rawQuery: string,
): RankingCandidate<T>[] {
  const q = rawQuery.trim().toLowerCase();
  if (!q) {
    return [...candidates].sort((a, b) => a.primary.localeCompare(b.primary));
  }
  return candidates
    .filter((c) => c.primary.toLowerCase().startsWith(q))
    .sort((a, b) => a.primary.localeCompare(b.primary));
}

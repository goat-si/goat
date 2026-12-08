// Multi-token + NFKD diacritic-folded composer trigger search & ranking built on lifted GOAT v1
// `searchRanking.ts` (`scoreQueryMatch`, `normalizeSearchQuery`) and `providerSkillSearch.ts`
// (`scoreProviderSkill`), plus prompt-position slash filtering (`composerSlashCommandSearch.ts` @916b5ccc1b2).
import type { ServerProviderSkill } from "@goat/contracts";
import { formatProviderSkillDisplayName } from "../../../../../../../packages/v1/shared/src/inlineSkills.ts";
import {
  normalizeSearchQuery,
  scoreQueryMatch,
} from "../../../../../../../packages/v1/shared/src/searchRanking.ts";
import { scoreProviderSkill } from "../../../providerSkillSearch.ts";

/** Strips leading Unicode currency symbols (`$`, `€`, `£`, `¥`, `₹`, `₩`, `₿`, etc.) from skill queries. */
export const SKILL_QUERY_LEADING_PATTERN = /^\p{Sc}+/u;

/** Strips leading `/` characters from slash-command queries. */
export const SLASH_QUERY_LEADING_PATTERN = /^\/+/;

const LATIN_COMBINING_MARKS = /[\u0300-\u036f]/g;
const MULTI_TOKEN_SCATTER_PENALTY = 15;

/**
 * Folds accents (NFKD + stripping Latin combining marks), recomposes Hangul/CJK cleanly (NFC),
 * and lowercases so `"cafe"` matches `"Café"` and macOS NFD Korean matches NFC Korean queries.
 */
export function foldSearchText(value: string): string {
  if (!value) return "";
  return value.normalize("NFKD").replace(LATIN_COMBINING_MARKS, "").normalize("NFC").toLowerCase();
}

/** Normalizes a trigger query by trimming, stripping optional prefix markers, folding diacritics, and collapsing whitespace. */
export function normalizeTriggerQuery(query: string, trimLeadingPattern?: RegExp): string {
  const base = normalizeSearchQuery(
    query,
    trimLeadingPattern ? { trimLeadingPattern } : undefined,
  );
  if (!base) return "";
  return foldSearchText(base).replace(/\s+/g, " ").trim();
}

export function splitSearchTokens(normalizedQuery: string): ReadonlyArray<string> {
  if (!normalizedQuery) return [];
  return normalizedQuery.split(" ").filter((token) => token.length > 0);
}

export interface WeightedSearchFieldSpec {
  readonly value: string;
  readonly exactBase: number;
  readonly prefixBase?: number;
  readonly boundaryBase?: number;
  readonly includesBase?: number;
  readonly fuzzyBase?: number;
  readonly boundaryMarkers?: readonly string[];
  readonly ignorePosition?: boolean;
}

function scoreSingleTokenAcrossFields(
  token: string,
  foldedFields: ReadonlyArray<{ readonly spec: WeightedSearchFieldSpec; readonly folded: string }>,
): number | null {
  let best: number | null = null;
  for (const { spec, folded } of foldedFields) {
    if (!folded) continue;
    const score = scoreQueryMatch({
      value: folded,
      query: token,
      exactBase: spec.exactBase,
      ...(spec.prefixBase !== undefined ? { prefixBase: spec.prefixBase } : {}),
      ...(spec.boundaryBase !== undefined ? { boundaryBase: spec.boundaryBase } : {}),
      ...(spec.includesBase !== undefined ? { includesBase: spec.includesBase } : {}),
      ...(spec.fuzzyBase !== undefined ? { fuzzyBase: spec.fuzzyBase } : {}),
      ...(spec.boundaryMarkers !== undefined ? { boundaryMarkers: spec.boundaryMarkers } : {}),
      ...(spec.ignorePosition !== undefined ? { ignorePosition: spec.ignorePosition } : {}),
    });
    if (score !== null && (best === null || score < best)) {
      best = score;
    }
  }
  return best;
}

/**
 * Scores a candidate across weighted fields using GOAT 1's `scoreQueryMatch` (lower is better; `null` = unmatched).
 * Supports NFKD diacritic folding and whitespace-delimited multi-token queries where every token must match.
 */
export function scoreWeightedFields(
  queryRaw: string,
  fields: ReadonlyArray<WeightedSearchFieldSpec>,
  options?: { readonly trimLeadingPattern?: RegExp },
): number | null {
  const normalizedQuery = normalizeTriggerQuery(queryRaw, options?.trimLeadingPattern);
  if (!normalizedQuery) return 0;

  const foldedFields = fields.map((spec) => ({
    spec,
    folded: foldSearchText(spec.value),
  }));
  const tokens = splitSearchTokens(normalizedQuery);
  if (tokens.length <= 1) {
    return scoreSingleTokenAcrossFields(normalizedQuery, foldedFields);
  }

  const phraseScore = scoreSingleTokenAcrossFields(normalizedQuery, foldedFields);
  let tokenSum = 0;
  for (const token of tokens) {
    const tokenScore = scoreSingleTokenAcrossFields(token, foldedFields);
    if (tokenScore === null) return null;
    tokenSum += tokenScore;
  }
  const avgTokenScore = tokenSum / tokens.length;
  return phraseScore !== null
    ? Math.min(phraseScore, avgTokenScore)
    : avgTokenScore + MULTI_TOKEN_SCATTER_PENALTY;
}

function foldSkillForSearch(skill: ServerProviderSkill): ServerProviderSkill {
  const foldedDisplay = foldSearchText(formatProviderSkillDisplayName(skill));
  return {
    ...skill,
    name: foldSearchText(skill.name),
    displayName: foldedDisplay,
    ...(skill.shortDescription !== undefined
      ? { shortDescription: foldSearchText(skill.shortDescription) }
      : {}),
    ...(skill.description !== undefined ? { description: foldSearchText(skill.description) } : {}),
    ...(skill.scope !== undefined ? { scope: foldSearchText(skill.scope) } : {}),
  };
}

/**
 * Scores a `ServerProviderSkill` against a trigger query using lifted GOAT 1 `scoreProviderSkill`
 * with leading currency-symbol stripping (`^\p{Sc}+`), NFKD diacritic folding, and multi-token matching
 * (so Korean and multi-word queries like `"드라이브 동기화"` and `"pdf rag"` match across all skill fields).
 */
export function scoreProviderSkillMultiToken(
  skill: ServerProviderSkill,
  queryRaw: string,
): number | null {
  const normalizedQuery = normalizeTriggerQuery(queryRaw, SKILL_QUERY_LEADING_PATTERN);
  if (!normalizedQuery) return 0;

  const foldedSkill = foldSkillForSearch(skill);
  const tokens = splitSearchTokens(normalizedQuery);
  if (tokens.length <= 1) {
    return scoreProviderSkill(foldedSkill, normalizedQuery);
  }

  const phraseScore = scoreProviderSkill(foldedSkill, normalizedQuery);
  let tokenSum = 0;
  for (const token of tokens) {
    const tokenScore = scoreProviderSkill(foldedSkill, token);
    if (tokenScore === null) return null;
    tokenSum += tokenScore;
  }
  const avgTokenScore = tokenSum / tokens.length;
  return phraseScore !== null
    ? Math.min(phraseScore, avgTokenScore)
    : avgTokenScore + MULTI_TOKEN_SCATTER_PENALTY;
}

/**
 * Providers expand slash commands only at the start of the prompt (`rangeStart === 0`).
 * Matches GOAT 1 `composerSlashCommandSearch.ts:16-24`.
 */
export function slashCommandItemsForPromptPosition<T extends { readonly kind: string }>(
  items: ReadonlyArray<T>,
  isAtPromptStart: boolean,
): T[] {
  if (isAtPromptStart) {
    return [...items];
  }
  return items.filter((item) => item.kind !== "provider-slash-command");
}

/**
 * Backward-compatible higher-is-better trigger scorer (`-1` when unmatched) backed by `scoreWeightedFields`.
 */
export function scoreTriggerMatch(queryRaw: string, primaryRaw: string, secondaryRaw = ""): number {
  const normalizedQuery = normalizeTriggerQuery(queryRaw);
  if (!normalizedQuery) return 1;
  const rank = scoreWeightedFields(normalizedQuery, [
    {
      value: primaryRaw,
      exactBase: 0,
      prefixBase: 2,
      boundaryBase: 4,
      includesBase: 6,
      fuzzyBase: 100,
      boundaryMarkers: ["/", "\\", ".", "_", "-", " ", ":"],
    },
    ...(secondaryRaw
      ? [
          {
            value: secondaryRaw,
            exactBase: 20,
            prefixBase: 22,
            boundaryBase: 24,
            includesBase: 26,
            fuzzyBase: 120,
            boundaryMarkers: ["/", "\\", ".", "_", "-", " ", ":"],
          },
        ]
      : []),
  ]);
  if (rank === null) return -1;
  return Math.max(1, 1000 - rank);
}

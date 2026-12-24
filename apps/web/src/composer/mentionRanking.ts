// Pure unified mention & skill ranking engine for GOAT 2 (G37 + D-2026-12-01-Q).
// Formula (higher is better):
//   score = 100 * M + min(30, K + B + 20 * F) + L
//
// Pure, deterministic, zero DOM/IO dependencies.
import type { MentionLatchRecord, MentionUsageMetadata } from "./composerCatalogTypes.ts";
import {
  foldSearchText,
  prepareText,
  prepareToken,
  scoreText,
  type FieldMatchResult,
  type MatchedFieldKind,
  type PreparedText,
  type PreparedToken,
  type SecondaryFieldKind,
  type TextMatchTier,
} from "./mentionText.ts";

export { extractHangulChoseong, foldSearchText, scoreFzfScattered, type TextMatchTier } from "./mentionText.ts";

export type MentionKind = "bot" | "capability" | "skill" | "app" | "window" | "tab" | "thread" | "file" | "model";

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
  bot: 7,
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
  bot: 30,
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
export const LATCH_DECAY_PER_DAY = 0.975;
export const LATCH_MIN_TEXT_MATCH = 0.5;
export const MAX_LATCH_BONUS = 25;

const MS_PER_DAY = 86_400_000;
const SCORE_EPSILON = 1e-9;

export function normalizeQueryForLatch(query: string): string {
  return foldSearchText(query).replace(/\s+/g, " ").trim().slice(0, MAX_LATCH_QUERY_LENGTH);
}

interface WeightedTargetField {
  readonly text: PreparedText;
  readonly weight: number;
  readonly fieldKind: MatchedFieldKind;
  readonly secondaryKind?: SecondaryFieldKind | undefined;
}

const FIELD_KIND_PRIORITY: Readonly<Record<MatchedFieldKind, number>> = {
  primary: 0,
  alias: 1,
  secondary: 2,
};

// A candidate that is kept between keystrokes (a thread, a skill) has its text prepared by the first typed query.
const preparedFields = new WeakMap<RankingCandidate, ReadonlyArray<WeightedTargetField>>();

function fieldsOf(candidate: RankingCandidate): ReadonlyArray<WeightedTargetField> {
  const kept = preparedFields.get(candidate);
  if (kept) return kept;
  const fields: WeightedTargetField[] = [];
  if (candidate.primary) {
    fields.push({ text: prepareText(candidate.primary), weight: 1.0, fieldKind: "primary" });
  }
  for (const alias of candidate.aliases ?? []) {
    if (alias) fields.push({ text: prepareText(alias), weight: 1.0, fieldKind: "alias" });
  }
  for (const sec of candidate.secondary ?? []) {
    if (sec.text) {
      fields.push({ text: prepareText(sec.text), weight: sec.weight, fieldKind: "secondary", secondaryKind: sec.kind ?? "other" });
    }
  }
  preparedFields.set(candidate, fields);
  return fields;
}

function bestFieldMatch(
  token: PreparedToken,
  fields: ReadonlyArray<WeightedTargetField>,
  allowScattered: boolean,
): FieldMatchResult | null {
  let best: FieldMatchResult | null = null;
  for (const field of fields) {
    const res = scoreText(token, field.text, field.weight, allowScattered, field.fieldKind, field.secondaryKind);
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

interface PreparedQuery {
  readonly phrase: PreparedToken;
  readonly tokens: ReadonlyArray<PreparedToken>;
}

function prepareQuery(rawQuery: string): PreparedQuery {
  const trimmedRaw = rawQuery.trim().replace(/\s+/g, " ");
  const folded = foldSearchText(trimmedRaw);
  const rawTokens = trimmedRaw.split(" ").filter((t) => t.length > 0);
  return {
    phrase: prepareToken(trimmedRaw, folded),
    tokens: folded
      .split(" ")
      .filter((t) => t.length > 0)
      .map((token, i) => prepareToken(rawTokens[i] ?? token, token)),
  };
}

const EMPTY_QUERY_MATCH: FieldMatchResult = { m: 0, tier: "empty", span: 0, matchedField: "primary" };

/**
 * Evaluates text match `M` (0..1) across a candidate's primary, alias, and secondary fields.
 * Enforces multi-token semantics, the noise gate (`M < 0.20`, or `M < 0.55` when `|q| <= 2`),
 * and the app gate (apps never match scattered subsequences).
 */
function evaluateTextMatch(candidate: RankingCandidate, query: PreparedQuery): FieldMatchResult | null {
  const { phrase, tokens } = query;
  if (!phrase.folded) return EMPTY_QUERY_MATCH;

  const fields = fieldsOf(candidate);
  const allowScattered = candidate.kind !== "app";

  let result: FieldMatchResult | null;
  if (tokens.length <= 1) {
    // A scattered match scores under 0.5, which the noise gate below drops for one or two characters.
    result = bestFieldMatch(phrase, fields, allowScattered && phrase.folded.length > 2);
  } else {
    // Multi-token query (e.g. `pr 123`): every token must hit some field.
    let tokenSum = 0;
    let totalSpan = 0;
    let allScattered = true;
    let bestTokenTier: TextMatchTier = "scattered";
    let allSecondary = true;
    let anyPrimary = false;
    for (const [i, token] of tokens.entries()) {
      // Tokens after the first require non-scattered hits so natural prose like "@jun can you" never matches scattered letters.
      const hit = bestFieldMatch(token, fields, i === 0 ? allowScattered : false);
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
    const meanTokenM = tokenSum / tokens.length;
    const phraseHit = bestFieldMatch(phrase, fields, allowScattered);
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
  if (phrase.folded.length <= 2 && result.m < 0.55) return null;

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

/** Scores the candidates that match `rawQuery` with the unified GOAT 2 formula, in the order given. */
export function scoreMentions<T>(
  candidates: ReadonlyArray<RankingCandidate<T>>,
  rawQuery: string,
  options?: RankMentionsOptions,
): RankedMention<T>[] {
  const now = options?.now ?? Date.now();
  const query = prepareQuery(rawQuery);
  const foldedQuery = normalizeQueryForLatch(rawQuery);
  const ranked: RankedMention<T>[] = [];

  for (const candidate of candidates) {
    const match = evaluateTextMatch(candidate, query);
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
      matchedField: match.matchedField,
      kindPrior,
      stateBonus,
      frecency,
      latchBonus,
      lastUsedAt,
    });
  }

  return ranked;
}

/** The menu order of two scored mentions: score, then the tie-breakers. */
export function compareRankedMentions(a: RankedMention, b: RankedMention): number {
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
}

/** Ranks a list of candidates for `rawQuery` using the unified GOAT 2 scoring formula and tie-breakers. */
export function rankMentions<T>(
  candidates: ReadonlyArray<RankingCandidate<T>>,
  rawQuery: string,
  options?: RankMentionsOptions,
): RankedMention<T>[] {
  return scoreMentions(candidates, rawQuery, options).sort(compareRankedMentions);
}

/** Puts `mention` into `top`, the first `limit` of a sort by `compare` (equal mentions keep the order they came in). */
export function insertTopMention<T>(
  top: RankedMention<T>[],
  mention: RankedMention<T>,
  limit: number,
  compare: (a: RankedMention, b: RankedMention) => number,
): void {
  const last = top[limit - 1];
  if (last && compare(mention, last) >= 0) return;
  let at = top.length;
  while (at > 0 && compare(mention, top[at - 1] as RankedMention<T>) < 0) at -= 1;
  top.splice(at, 0, mention);
  if (top.length > limit) top.pop();
}

/** The first `limit` rows of rankMentions, without sorting every match. */
export function rankTopMentions<T>(
  candidates: ReadonlyArray<RankingCandidate<T>>,
  rawQuery: string,
  limit: number,
  options?: RankMentionsOptions,
): RankedMention<T>[] {
  const top: RankedMention<T>[] = [];
  for (const mention of scoreMentions(candidates, rawQuery, options)) insertTopMention(top, mention, limit, compareRankedMentions);
  return top;
}

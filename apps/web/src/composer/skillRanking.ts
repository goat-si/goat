// Pure multi-harness two-zone skill ranking & partitioning engine for GOAT 2.
// Zero React/DOM dependencies.
import {
  type ComposerSkillEntry,
  type MentionUsageMetadata,
  type SkillSourceKind,
  mergeSkillAliases,
} from "@goat2/client";
import {
  computeFrecency,
  rankMentions,
  type MentionCandidateUsage,
  type RankedMention,
  type TextMatchTier,
} from "./mentionRanking.ts";
import { dedupeComposerSkills, skillEntryToCandidate } from "./mentionSections.ts";
import {
  canonicalHarnessId,
  harnessPlaceFromPath,
  isZone1Place,
  resolveActiveHarness,
  skillAlternates,
  skillAtPlace,
  skillItemIdForCatalogEntry,
  skillPlace,
  skillPlaceLabel,
  skillScope,
  withAlternates,
  type SkillPlace,
} from "./skillHarness.ts";

export type SkillZone = "available" | "other";

/**
 * Zone 1 tiers (strictly ordered on empty `$`, tie-breaking equal match quality on typed `$query`):
 *   0 = Global & Workspace (`workspace`, `goat`)
 *   1 = The thread's harness and its plugins (`activeHarness`)
 *   2 = Shared by every harness (`agents`)
 *   3 = Built-in (`builtIn`)
 * Zone 2 (`other`):
 *   4 = Every other harness (strictly behind Zone 1, never interleaved)
 */
export type SkillTierRank = 0 | 1 | 2 | 3 | 4;

export interface ProviderSkillLike {
  readonly name: string;
  readonly description?: string | undefined;
  readonly shortDescription?: string | undefined;
  readonly path: string;
  readonly scope?: string | undefined;
  readonly enabled: boolean;
  readonly displayName?: string | undefined;
  readonly userInvocationOnly?: boolean | undefined;
  readonly userInvocable?: boolean | undefined;
  /** Wire spelling, so "builtin". */
  readonly source?: string | undefined;
  readonly harnessId?: string | undefined;
  readonly alsoIn?: ReadonlyArray<string> | undefined;
  readonly alsoInHarnesses?: ReadonlyArray<string> | undefined;
  readonly pluginName?: string | undefined;
  readonly aliases?: ReadonlyArray<string> | undefined;
}

export interface MergeCatalogAndProviderSkillsInput {
  readonly catalogSkills: ReadonlyArray<ComposerSkillEntry>;
  readonly providerSkills?: ReadonlyArray<ProviderSkillLike> | null | undefined;
  readonly disabledGlobalSkills?: ReadonlyArray<string> | undefined;
  readonly disabledBuiltInSkills?: ReadonlyArray<string> | undefined;
  /** The thread's harness when the caller knows it; else it is read from `providerDriver`. */
  readonly activeHarness?: string | null | undefined;
  readonly providerDriver?: string | null | undefined;
}

export interface PreparedHarnessSkills {
  readonly activeHarness: string | null;
  readonly zone1: ReadonlyArray<ComposerSkillEntry>;
  readonly zone2: ReadonlyArray<ComposerSkillEntry>;
}

export interface RankedSkillEntry {
  readonly skill: ComposerSkillEntry;
  readonly zone: SkillZone;
  readonly tierRank: SkillTierRank;
  readonly sectionTitle: string;
  readonly ranked?: RankedMention<ComposerSkillEntry> | undefined;
}

export interface OtherHarnessSkillGroup {
  readonly harness: string;
  readonly label: string;
  readonly skills: ReadonlyArray<ComposerSkillEntry>;
}

export interface RankSkillsTwoZoneInput {
  readonly skills: ReadonlyArray<ComposerSkillEntry>;
  readonly query: string;
  readonly activeHarness?: string | null | undefined;
  readonly providerDriver?: string | null | undefined;
  readonly getUsage?: ((id: string) => MentionUsageMetadata | null | undefined) | undefined;
  readonly now?: number | undefined;
}

export interface RankSkillsTwoZoneResult {
  readonly activeHarness: string | null;
  readonly isEmptyQuery: boolean;
  readonly available: ReadonlyArray<RankedSkillEntry>;
  readonly other: ReadonlyArray<RankedSkillEntry>;
  readonly otherHarnessGroups: ReadonlyArray<OtherHarnessSkillGroup>;
}

const SCORE_EPSILON = 1e-9;

const GLOBAL_WORKSPACE_ORDER: Readonly<Record<string, number>> = {
  workspace: 0,
  goat: 1,
};

const ZONE1_FALLBACK_PROMOTION_ORDER: ReadonlyArray<SkillSourceKind> = [
  "workspace",
  "goat",
  "agents",
  "builtIn",
];

/** Strong primary/alias tiers that prune weak scattered/description noise in Zone 1. */
const STRONG_PRIMARY_TIERS: ReadonlySet<TextMatchTier> = new Set([
  "exact",
  "prefix",
  "word-prefix",
  "acronym",
  "choseong",
  "boundary-substring",
  "segment-fuzzy",
]);

/** Strictly clean primary/alias tiers allowed for Zone 2 ("Other harnesses") on typed queries. */
const ZONE2_ALLOWED_TIERS: ReadonlySet<TextMatchTier> = new Set([
  "exact",
  "prefix",
  "word-prefix",
  "acronym",
  "choseong",
  "boundary-substring",
  "segment-fuzzy",
]);

function normalizeSkillPathKey(rawPath: string | undefined): string {
  if (!rawPath) return "";
  return rawPath
    .trim()
    .replace(/\\/g, "/")
    .replace(/\/skill\.md$/i, "")
    .replace(/\/+$/, "")
    .toLowerCase();
}

interface MergedCatalog {
  readonly providerSkills: ReadonlyArray<ProviderSkillLike> | null;
  readonly merged: ReadonlyArray<ComposerSkillEntry>;
}

// Per catalog, the last merge for each active harness and pair of disabled lists (the composer and the sent messages ask
// with different ones). The catalog and the provider's list are new arrays when they change; the disabled lists can be new
// arrays with the same names on every render, so they are compared by content.
const mergedCatalogs = new WeakMap<ReadonlyArray<ComposerSkillEntry>, Map<string, MergedCatalog>>();
const preparedCatalogs = new WeakMap<ReadonlyArray<ComposerSkillEntry>, Map<string | null, PreparedHarnessSkills>>();

/** The harness a caller names, else the one its provider driver names. */
export const activeHarnessOf = (input: { readonly activeHarness?: string | null | undefined; readonly providerDriver?: string | null | undefined }): string | null =>
  input.activeHarness === undefined ? resolveActiveHarness(input.providerDriver) : input.activeHarness;

/** mergeSkillCatalog, kept while its inputs are the same: a menu asks for it on every keystroke. */
export function mergeCatalogAndProviderSkills(input: MergeCatalogAndProviderSkillsInput): ReadonlyArray<ComposerSkillEntry> {
  const activeHarness = activeHarnessOf(input);
  const settingsKey = JSON.stringify([activeHarness, input.disabledGlobalSkills ?? [], input.disabledBuiltInSkills ?? []]);
  const providerSkills = input.providerSkills?.length ? input.providerSkills : null;
  let bySettings = mergedCatalogs.get(input.catalogSkills);
  if (!bySettings) mergedCatalogs.set(input.catalogSkills, (bySettings = new Map()));
  const kept = bySettings.get(settingsKey);
  if (kept && kept.providerSkills === providerSkills) return kept.merged;
  const merged = mergeSkillCatalog(input, activeHarness);
  bySettings.set(settingsKey, { providerSkills, merged });
  return merged;
}

/**
 * Merges runtime/provider-discovered skills into the host catalog without ever dropping
 * `providerSkills` when `catalogSkills` is non-empty.
 */
function mergeSkillCatalog(
  input: MergeCatalogAndProviderSkillsInput,
  activeHarness: string | null,
): ComposerSkillEntry[] {
  const disabledGlobal = new Set(input.disabledGlobalSkills ?? []);
  const disabledBuiltIn = new Set(input.disabledBuiltInSkills ?? []);

  const filteredCatalog = dedupeComposerSkills(input.catalogSkills.map((skill) => ({ ...skill, pickBehavior: skill.pickBehavior ?? "skill-chip" as const })), activeHarness).filter((skill) => {
    if (skill.source === "goat" && disabledGlobal.has(skill.name)) return false;
    if (skill.source === "builtIn" && disabledBuiltIn.has(skill.name)) return false;
    return true;
  });

  if (!input.providerSkills || input.providerSkills.length === 0) {
    return filteredCatalog;
  }

  const merged: Array<ComposerSkillEntry | null> = [...filteredCatalog];
  const indexByPath = new Map<string, number>();
  const indexByScopeName = new Map<string, number>();
  const index = (skill: ComposerSkillEntry, at: number) => {
    for (const key of [normalizeSkillPathKey(skill.realpath), normalizeSkillPathKey(skill.path)]) {
      if (key) indexByPath.set(key, at);
    }
    indexByScopeName.set(scopeNameKey(skill), at);
  };
  // Backwards, so the first of two rows with one path is the one found.
  for (let at = filteredCatalog.length - 1; at >= 0; at -= 1) {
    const skill = filteredCatalog[at];
    if (skill) index(skill, at);
  }

  for (const rawSkill of input.providerSkills) {
    if (!rawSkill.enabled || rawSkill.userInvocable === false) continue;
    const trimmedName = rawSkill.name.trim();
    if (!trimmedName) continue;
    const scopeLower = rawSkill.scope?.trim().toLowerCase() ?? "";
    // The `goat:` namespace belongs to GOAT alone.
    if (trimmedName.toLowerCase().startsWith("goat:") && scopeLower !== "goat") continue;

    const place = providerSkillPlace(rawSkill, scopeLower, activeHarness);
    if (place === "goat" && disabledGlobal.has(trimmedName)) continue;
    if (place === "builtIn" && disabledBuiltIn.has(trimmedName)) continue;

    // Two harnesses can each have a workspace skill of one name.
    const harnessId = place === "workspace" ? canonicalHarnessId(rawSkill.harnessId) : null;
    const origin = harnessId ? { source: "workspace" as const, harnessId } : placeFields(place);
    const displayName = rawSkill.displayName?.trim();
    const description = rawSkill.shortDescription?.trim() || rawSkill.description?.trim();
    const pluginName = rawSkill.pluginName?.trim();
    const entry = withAlternates(
      {
        pickBehavior: "skill-chip",
        name: trimmedName,
        ...(displayName ? { displayName } : {}),
        ...(description ? { description } : {}),
        ...origin,
        path: rawSkill.path,
        ...(pluginName ? { pluginName } : {}),
        ...(rawSkill.aliases?.length ? { aliases: rawSkill.aliases } : {}),
      },
      skillAlternates({ ...origin, alsoIn: rawSkill.alsoIn?.flatMap((source) => sourceOfWire(source) ?? []), alsoInHarnesses: rawSkill.alsoInHarnesses }),
    );
    // The catalog can hold this name and this file as two rows. The provider says they are one skill.
    const matches = new Set([indexByScopeName.get(scopeNameKey(entry)), indexByPath.get(normalizeSkillPathKey(rawSkill.path))]);
    const joined: ComposerSkillEntry[] = [];
    let at = merged.length;
    for (const match of matches) {
      const known = match === undefined ? null : merged[match];
      if (match === undefined || !known) continue;
      joined.push(known);
      merged[match] = null;
      at = Math.min(at, match);
    }
    merged[at] = joined.reduce(withCatalogDetails, entry);
    // Later entries find this row under the names and paths of every row it joined.
    for (const skill of [...joined, entry]) index(skill, at);
  }

  return merged.filter((skill) => skill !== null);
}

/** The provider's entry wins; what only the catalog knew about the same skill stays with it. */
function withCatalogDetails(entry: ComposerSkillEntry, known: ComposerSkillEntry): ComposerSkillEntry {
  const aliases = mergeSkillAliases(entry.aliases, known.aliases);
  const pluginName = entry.pluginName ?? (skillPlace(known) === skillPlace(entry) ? known.pluginName : undefined);
  return withAlternates(
    { ...entry, ...(pluginName ? { pluginName } : {}), ...(aliases.length > 0 ? { aliases } : {}) },
    [...skillAlternates(entry), skillPlace(known), ...skillAlternates(known)],
  );
}

const scopeNameKey = (skill: ComposerSkillEntry): string => `${skillScope(skill)}:${skill.name.trim().toLowerCase()}`;

const placeFields = (place: SkillPlace): Pick<ComposerSkillEntry, "source" | "harnessId"> => {
  const source = sourceOfWire(place);
  return source ? { source } : { source: "agents", harnessId: place };
};

function sourceOfWire(source: string): SkillSourceKind | null {
  switch (source) {
    case "builtin":
      return "builtIn";
    case "workspace":
    case "goat":
    case "antigravity":
    case "codex":
    case "claude":
    case "agents":
    case "builtIn":
      return source;
    default:
      return null;
  }
}

/** Where a skill the provider listed comes from: its scope, then the harness or source it names, then the thread's harness. */
function providerSkillPlace(skill: ProviderSkillLike, scope: string, activeHarness: string | null): SkillPlace {
  if (scope === "repo" || scope === "project" || scope === "workspace") return "workspace";
  if (scope === "goat") return "goat";
  if (scope === "builtin" || scope === "built_in" || scope === "built-in") return "builtIn";
  const source = skill.source === undefined ? null : sourceOfWire(skill.source);
  // Only the scope makes a skill GOAT's own: "goat" as a source alone names nothing.
  const named = canonicalHarnessId(skill.harnessId) ?? (source === "goat" ? null : source);
  return named ?? activeHarness ?? harnessPlaceFromPath(skill.path) ?? "agents";
}

function tierRankForPlace(place: SkillPlace, activeHarness: string | null): SkillTierRank {
  if (place === "workspace" || place === "goat") return 0;
  if (place === activeHarness) return 1;
  if (place === "agents") return 2;
  return place === "builtIn" ? 3 : 4;
}

function sectionTitleForTier(tierRank: SkillTierRank, activeHarness: string | null): string {
  if (tierRank === 0) return "Global & Workspace";
  if (tierRank === 1 && activeHarness) return skillPlaceLabel(activeHarness);
  if (tierRank === 2) return "Agents";
  return tierRank === 3 ? "Built-in" : "Other harnesses";
}

/**
 * Promotes shared/symlinked/identical entries into the active harness (or Zone 1 global root)
 * and partitions the catalog into Zone 1 ("Available in this thread") and Zone 2 ("Other harnesses")
 * while deduplicating exact physical or contentHash duplicates between Zone 1 and Zone 2.
 */
export function prepareSkillsForActiveHarness(
  skills: ReadonlyArray<ComposerSkillEntry>,
  activeHarness: string | null,
): PreparedHarnessSkills {
  let kept = preparedCatalogs.get(skills);
  if (!kept) preparedCatalogs.set(skills, (kept = new Map()));
  let prepared = kept.get(activeHarness);
  if (!prepared) kept.set(activeHarness, (prepared = partitionSkills(skills, activeHarness)));
  return prepared;
}

function partitionSkills(
  skills: ReadonlyArray<ComposerSkillEntry>,
  activeHarness: string | null,
): PreparedHarnessSkills {
  // A row of another harness that Zone 1 offers too is shown from there: the thread's harness first, then the shared places.
  const promoted = dedupeComposerSkills(skills, activeHarness).map((entry) => {
    if (isZone1Place(skillPlace(entry), activeHarness)) return entry;
    const alternates = skillAlternates(entry);
    const target = [activeHarness, ...ZONE1_FALLBACK_PROMOTION_ORDER].find((place) => place !== null && alternates.includes(place));
    return target ? skillAtPlace(entry, target) : entry;
  });

  // Again, as a promoted entry can meet one of its new place; this also joins Zone 2 copies with their Zone 1 row.
  const zone1: ComposerSkillEntry[] = [];
  const zone2: ComposerSkillEntry[] = [];
  const isAvailable = (entry: ComposerSkillEntry) => isZone1Place(skillPlace(entry), activeHarness);
  const zone1First = [...promoted.filter(isAvailable), ...promoted.filter((entry) => !isAvailable(entry))];
  for (const entry of dedupeComposerSkills(zone1First, activeHarness)) (isAvailable(entry) ? zone1 : zone2).push(entry);
  return { activeHarness, zone1, zone2 };
}

function skillFrecency(
  skill: ComposerSkillEntry,
  itemId: string,
  getUsage: ((id: string) => MentionUsageMetadata | null | undefined) | undefined,
  now: number,
): number {
  const storeMeta = getUsage?.(itemId);
  const picks: Array<{ readonly timestamp: number; readonly weight: number }> = [];
  for (const ts of skill.usage?.pickTimestamps ?? []) {
    picks.push({ timestamp: ts, weight: 1 });
  }
  for (const ts of storeMeta?.pickTimestamps ?? []) {
    picks.push({ timestamp: ts, weight: 1 });
  }
  if (picks.length === 0) return 0;
  const usage: MentionCandidateUsage = {
    picks,
    lastUsedAt: Math.max(skill.usage?.lastUsedAt ?? 0, storeMeta?.lastUsedAt ?? 0),
  };
  return computeFrecency("skill", usage, now);
}

function matchQualityBucket(ranked: RankedMention<ComposerSkillEntry>): number {
  if (ranked.matchedField === "secondary") return 10;
  switch (ranked.matchTier) {
    case "exact":
      return 0;
    case "prefix":
      return 1;
    case "word-prefix":
      return 2;
    case "acronym":
    case "choseong":
      return 3;
    case "boundary-substring":
      return 4;
    case "segment-fuzzy":
      return 5;
    case "midword-substring":
      return 6;
    case "scattered":
      return 7;
    case "empty":
    case "none":
      return 11;
  }
}

function skillSortLabel(skill: ComposerSkillEntry): string {
  return (skill.displayName?.trim() || skill.name).toLowerCase();
}

/**
 * Ranks and partitions skills into two strict zones:
 * - Zone 1 ("Available in this thread"): Global & Workspace, the thread's harness, shared, built-in (`tierRank` 0 to 3)
 * - Zone 2 ("Other harnesses"): non-active harnesses, strictly behind Zone 1 and never interleaved.
 */
export function rankSkillsTwoZone(input: RankSkillsTwoZoneInput): RankSkillsTwoZoneResult {
  const now = input.now ?? Date.now();
  const getItemId = skillItemIdForCatalogEntry;
  const trimmedQuery = input.query.trim();
  const { activeHarness, zone1, zone2 } = prepareSkillsForActiveHarness(input.skills, activeHarnessOf(input));
  const tierOf = (skill: ComposerSkillEntry) => tierRankForPlace(skillPlace(skill), activeHarness);

  // Empty `$`: structured Zone 1 sections + collapsed Zone 2 harness groups.
  if (trimmedQuery.length === 0) {
    const frecencies = new Map([...zone1, ...zone2].map((skill) => [skill, skillFrecency(skill, getItemId(skill), input.getUsage, now)]));
    const compare = (a: ComposerSkillEntry, b: ComposerSkillEntry): number => {
      const difference = (frecencies.get(b) ?? 0) - (frecencies.get(a) ?? 0);
      if (Math.abs(difference) > SCORE_EPSILON) return difference;
      const order = (GLOBAL_WORKSPACE_ORDER[a.source] ?? 9) - (GLOBAL_WORKSPACE_ORDER[b.source] ?? 9);
      return order || skillSortLabel(a).localeCompare(skillSortLabel(b)) || a.name.localeCompare(b.name);
    };
    const available = zone1
      .map((skill): RankedSkillEntry => {
        const tierRank = tierOf(skill);
        return { skill, zone: "available", tierRank, sectionTitle: sectionTitleForTier(tierRank, activeHarness) };
      })
      .sort((a, b) => a.tierRank - b.tierRank || compare(a.skill, b.skill));

    const byHarness = new Map<string, ComposerSkillEntry[]>();
    for (const skill of zone2) {
      const harness = skillPlace(skill);
      const group = byHarness.get(harness);
      if (group) group.push(skill);
      else byHarness.set(harness, [skill]);
    }
    const otherHarnessGroups = [...byHarness]
      .map(([harness, skills]): OtherHarnessSkillGroup => ({ harness, label: skillPlaceLabel(harness), skills: skills.sort(compare) }))
      .sort((a, b) => a.label.localeCompare(b.label) || a.harness.localeCompare(b.harness));

    return { activeHarness, isEmptyQuery: true, available, other: [], otherHarnessGroups };
  }

  // Typed `$query`: rank Zone 1 and Zone 2 independently (STRICT WALL — never interleave).
  const includePath = trimmedQuery.startsWith("/");

  const z1Candidates = zone1.map((skill) =>
    skillEntryToCandidate(skill, getItemId(skill), { includePath }),
  );
  const z1RankedRaw = rankMentions(z1Candidates, trimmedQuery, { now, getUsage: input.getUsage });

  // Noise pruning: when Zone 1 has at least one strong primary/alias match, drop secondary-only
  // description hits and generic weak scattered hits from Zone 1.
  const hasStrongPrimary = z1RankedRaw.some(
    (r) => r.matchedField !== "secondary" && STRONG_PRIMARY_TIERS.has(r.matchTier),
  );
  const z1Filtered = hasStrongPrimary
    ? z1RankedRaw.filter((r) => r.matchedField !== "secondary" && r.matchTier !== "scattered")
    : z1RankedRaw;

  const z1Entries: RankedSkillEntry[] = [];
  for (const ranked of z1Filtered) {
    const skill = ranked.candidate.data;
    if (!skill) continue;
    z1Entries.push({
      skill,
      zone: "available",
      tierRank: tierOf(skill),
      sectionTitle: "Skills",
      ranked,
    });
  }
  z1Entries.sort((a, b) => {
    const ra = a.ranked;
    const rb = b.ranked;
    if (!ra || !rb) return 0;
    const bucketA = matchQualityBucket(ra);
    const bucketB = matchQualityBucket(rb);
    if (bucketA !== bucketB) return bucketA - bucketB;
    if (a.tierRank !== b.tierRank) return a.tierRank - b.tierRank;
    if (Math.abs(rb.frecency - ra.frecency) > SCORE_EPSILON) return rb.frecency - ra.frecency;
    if (Math.abs(rb.score - ra.score) > SCORE_EPSILON) return rb.score - ra.score;
    if (Math.abs(rb.textMatch - ra.textMatch) > SCORE_EPSILON) return rb.textMatch - ra.textMatch;
    if (ra.matchSpan !== rb.matchSpan) return ra.matchSpan - rb.matchSpan;
    return skillSortLabel(a.skill).localeCompare(skillSortLabel(b.skill)) || a.skill.name.localeCompare(b.skill.name);
  });

  // Zone 2: STRICT FILTER — only clean primary/alias matches (no scattered, no midword, no description).
  const z2Candidates = zone2.map((skill) =>
    skillEntryToCandidate(skill, getItemId(skill), { includePath }),
  );
  const z2RankedRaw = rankMentions(z2Candidates, trimmedQuery, { now, getUsage: input.getUsage });
  const z2Filtered = z2RankedRaw.filter(
    (r) => r.matchedField !== "secondary" && ZONE2_ALLOWED_TIERS.has(r.matchTier),
  );

  const z2Entries: RankedSkillEntry[] = [];
  for (const ranked of z2Filtered) {
    const skill = ranked.candidate.data;
    if (!skill) continue;
    z2Entries.push({
      skill,
      zone: "other",
      tierRank: 4,
      sectionTitle: "Other harnesses",
      ranked,
    });
  }
  z2Entries.sort((a, b) => {
    const ra = a.ranked;
    const rb = b.ranked;
    if (!ra || !rb) return 0;
    const bucketA = matchQualityBucket(ra);
    const bucketB = matchQualityBucket(rb);
    if (bucketA !== bucketB) return bucketA - bucketB;
    if (Math.abs(rb.frecency - ra.frecency) > SCORE_EPSILON) return rb.frecency - ra.frecency;
    if (Math.abs(rb.score - ra.score) > SCORE_EPSILON) return rb.score - ra.score;
    if (ra.matchSpan !== rb.matchSpan) return ra.matchSpan - rb.matchSpan;
    return skillSortLabel(a.skill).localeCompare(skillSortLabel(b.skill)) || a.skill.name.localeCompare(b.skill.name);
  });

  return {
    activeHarness,
    isEmptyQuery: false,
    available: z1Entries,
    other: z2Entries,
    otherHarnessGroups: [],
  };
}

// Pure multi-harness two-zone skill ranking & partitioning engine for GOAT 2.
// Zero React/DOM dependencies.
import {
  SKILL_SOURCE_LABELS,
  type ComposerSkillEntry,
  type MentionUsageMetadata,
  type SkillSourceKind,
} from "./composerCatalogTypes.ts";
import {
  computeFrecency,
  rankMentions,
  type MentionCandidateUsage,
  type RankedMention,
  type TextMatchTier,
} from "./mentionRanking.ts";
import { dedupeComposerSkills, skillEntryToCandidate } from "./mentionSections.ts";

export type HarnessSkillSource = "antigravity" | "codex" | "claude";

export const HARNESS_SKILL_SOURCES: ReadonlyArray<HarnessSkillSource> = [
  "antigravity",
  "codex",
  "claude",
];

export type SkillZone = "available" | "other";

/**
 * Zone 1 tiers (strictly ordered on empty `$`, tie-breaking equal match quality on typed `$query`):
 *   0 = Global & Workspace (`workspace`, `goat`, `agents`)
 *   1 = Active Harness (`activeSource`)
 *   2 = Built-in (`builtIn`)
 * Zone 2 (`other`):
 *   3 = Non-active harnesses (strictly behind Zone 1, never interleaved)
 */
export type SkillTierRank = 0 | 1 | 2 | 3;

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
}

export interface MergeCatalogAndProviderSkillsInput {
  readonly catalogSkills: ReadonlyArray<ComposerSkillEntry>;
  readonly providerSkills?: ReadonlyArray<ProviderSkillLike> | null | undefined;
  readonly disabledGlobalSkills?: ReadonlyArray<string> | undefined;
  readonly disabledBuiltInSkills?: ReadonlyArray<string> | undefined;
  readonly activeSource?: SkillSourceKind | null | undefined;
  readonly providerDriver?: string | null | undefined;
}

export interface PreparedHarnessSkills {
  readonly activeSource: SkillSourceKind | null;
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
  readonly harness: SkillSourceKind;
  readonly label: string;
  readonly skills: ReadonlyArray<ComposerSkillEntry>;
}

export interface RankSkillsTwoZoneInput {
  readonly skills: ReadonlyArray<ComposerSkillEntry>;
  readonly query: string;
  readonly providerDriver?: string | null | undefined;
  readonly getUsage?: ((id: string) => MentionUsageMetadata | null | undefined) | undefined;
  readonly getItemId?: ((skill: ComposerSkillEntry) => string) | undefined;
  readonly now?: number | undefined;
}

export interface RankSkillsTwoZoneResult {
  readonly activeSource: SkillSourceKind | null;
  readonly isEmptyQuery: boolean;
  readonly available: ReadonlyArray<RankedSkillEntry>;
  readonly other: ReadonlyArray<RankedSkillEntry>;
  readonly otherHarnessGroups: ReadonlyArray<OtherHarnessSkillGroup>;
}

const SCORE_EPSILON = 1e-9;

const GLOBAL_WORKSPACE_ORDER: Readonly<Record<string, number>> = {
  workspace: 0,
  goat: 1,
  agents: 2,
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

/** Maps a thread's provider driver onto its corresponding skill catalog harness source. */
export function resolveActiveSkillSource(providerDriver?: string | null): SkillSourceKind | null {
  if (!providerDriver) return null;
  const normalized = providerDriver.trim().toLowerCase();
  if (normalized === "antigravity" || normalized === "gemini") return "antigravity";
  if (normalized === "codex") return "codex";
  if (
    normalized === "claude" ||
    normalized === "claudeagent" ||
    normalized === "claude-code" ||
    normalized === "claude_code"
  ) {
    return "claude";
  }
  return null;
}

function inferSkillSourceFromPath(path: string): SkillSourceKind | null {
  const norm = path.replace(/\\/g, "/").toLowerCase();
  if (norm.includes("/.antigravity/") || norm.includes("/antigravity/")) return "antigravity";
  if (norm.includes("/.codex/") || norm.includes("/codex/")) return "codex";
  if (norm.includes("/.claude/") || norm.includes("/claude/")) return "claude";
  if (norm.includes("/.goat2/") || norm.includes("/.goat/")) return "goat";
  if (norm.includes("/.agents/")) return "agents";
  return null;
}

function normalizeSkillPathKey(rawPath: string | undefined): string {
  if (!rawPath) return "";
  return rawPath
    .trim()
    .replace(/\\/g, "/")
    .replace(/\/skill\.md$/i, "")
    .replace(/\/+$/, "")
    .toLowerCase();
}

function mergeSources(
  exclude: SkillSourceKind,
  ...lists: ReadonlyArray<ReadonlyArray<SkillSourceKind> | undefined>
): SkillSourceKind[] {
  const seen = new Set<SkillSourceKind>();
  const out: SkillSourceKind[] = [];
  for (const list of lists) {
    if (!list) continue;
    for (const src of list) {
      if (src === exclude || seen.has(src)) continue;
      seen.add(src);
      out.push(src);
    }
  }
  return out;
}

function mergeAliases(
  first: ReadonlyArray<string> | undefined,
  second: ReadonlyArray<string> | undefined,
): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const list of [first, second]) {
    if (!list) continue;
    for (const raw of list) {
      const trimmed = raw.trim();
      if (!trimmed) continue;
      const key = trimmed.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      out.push(trimmed);
    }
  }
  return out;
}

function normalizeEntryAlternateSources(skill: ComposerSkillEntry): ComposerSkillEntry {
  const merged = mergeSources(skill.source, skill.shadowed, skill.alsoIn);
  if (merged.length === 0) return skill;
  return {
    ...skill,
    alsoIn: merged,
    shadowed: merged,
  };
}

interface MergedCatalog {
  readonly providerSkills: ReadonlyArray<ProviderSkillLike> | null;
  readonly merged: ReadonlyArray<ComposerSkillEntry>;
}

// Per catalog, the last merge for each active harness and pair of disabled lists (the composer and the sent messages ask
// with different ones). The catalog and the provider's list are new arrays when they change; the disabled lists can be new
// arrays with the same names on every render, so they are compared by content.
const mergedCatalogs = new WeakMap<ReadonlyArray<ComposerSkillEntry>, Map<string, MergedCatalog>>();
const preparedCatalogs = new WeakMap<ReadonlyArray<ComposerSkillEntry>, Map<SkillSourceKind | null, PreparedHarnessSkills>>();

/** mergeSkillCatalog, kept while its inputs are the same: a menu asks for it on every keystroke. */
export function mergeCatalogAndProviderSkills(input: MergeCatalogAndProviderSkillsInput): ReadonlyArray<ComposerSkillEntry> {
  const activeSource =
    input.activeSource !== undefined ? input.activeSource : resolveActiveSkillSource(input.providerDriver);
  const settingsKey = JSON.stringify([activeSource, input.disabledGlobalSkills ?? [], input.disabledBuiltInSkills ?? []]);
  const providerSkills = input.providerSkills?.length ? input.providerSkills : null;
  let bySettings = mergedCatalogs.get(input.catalogSkills);
  if (!bySettings) mergedCatalogs.set(input.catalogSkills, (bySettings = new Map()));
  const kept = bySettings.get(settingsKey);
  if (kept && kept.providerSkills === providerSkills) return kept.merged;
  const merged = mergeSkillCatalog(input, activeSource);
  bySettings.set(settingsKey, { providerSkills, merged });
  return merged;
}

/**
 * Merges runtime/provider-discovered skills into the host catalog without ever dropping
 * `providerSkills` when `catalogSkills` is non-empty.
 */
function mergeSkillCatalog(
  input: MergeCatalogAndProviderSkillsInput,
  activeSource: SkillSourceKind | null,
): ComposerSkillEntry[] {
  const disabledGlobal = new Set(input.disabledGlobalSkills ?? []);
  const disabledBuiltIn = new Set(input.disabledBuiltInSkills ?? []);

  const filteredCatalog = dedupeComposerSkills(input.catalogSkills.map((skill) => ({ ...skill, pickBehavior: skill.pickBehavior ?? "skill-chip" as const }))).filter((skill) => {
    if (skill.source === "goat" && disabledGlobal.has(skill.name)) return false;
    if (skill.source === "builtIn" && disabledBuiltIn.has(skill.name)) return false;
    return true;
  });

  if (!input.providerSkills || input.providerSkills.length === 0) {
    return filteredCatalog;
  }

  const merged: ComposerSkillEntry[] = [...filteredCatalog];
  const seenPaths = new Set<string>();
  const seenSourceNames = new Set<string>();

  for (const skill of merged) {
    const rpKey = normalizeSkillPathKey(skill.realpath);
    const pKey = normalizeSkillPathKey(skill.path);
    if (rpKey) seenPaths.add(rpKey);
    if (pKey) seenPaths.add(pKey);
    const nameKey = skill.name.trim().toLowerCase();
    if (nameKey) {
      seenSourceNames.add(`${skill.source}:${nameKey}`);
      for (const alt of mergeSources(skill.source, skill.alsoIn, skill.shadowed)) {
        seenSourceNames.add(`${alt}:${nameKey}`);
      }
    }
  }

  for (const rawSkill of input.providerSkills) {
    if (!rawSkill.enabled || rawSkill.userInvocable === false) continue;
    const trimmedName = rawSkill.name.trim();
    if (!trimmedName) continue;
    const scopeLower = rawSkill.scope?.trim().toLowerCase() ?? "";
    // The `goat:` namespace belongs to GOAT alone.
    if (trimmedName.toLowerCase().startsWith("goat:") && scopeLower !== "goat") continue;

    let mappedSource: SkillSourceKind;
    if (scopeLower === "repo" || scopeLower === "project" || scopeLower === "workspace") {
      mappedSource = "workspace";
    } else if (scopeLower === "goat") {
      mappedSource = "goat";
    } else if (scopeLower === "builtin" || scopeLower === "built_in" || scopeLower === "built-in") {
      mappedSource = "builtIn";
    } else {
      mappedSource = activeSource ?? inferSkillSourceFromPath(rawSkill.path) ?? "agents";
    }

    if (mappedSource === "goat" && disabledGlobal.has(trimmedName)) continue;
    if (mappedSource === "builtIn" && disabledBuiltIn.has(trimmedName)) continue;

    const pathKey = normalizeSkillPathKey(rawSkill.path);
    const sourceNameKey = `${mappedSource}:${trimmedName.toLowerCase()}`;
    const displayName = rawSkill.displayName?.trim();
    const description = rawSkill.shortDescription?.trim() || rawSkill.description?.trim();
    const entry: ComposerSkillEntry = {
      pickBehavior: "skill-chip",
      name: trimmedName,
      ...(displayName ? { displayName } : {}),
      ...(description ? { description } : {}),
      source: mappedSource,
      path: rawSkill.path,
    };
    const collision = merged.findIndex((skill) =>
      (skill.source === mappedSource && skill.name.trim().toLowerCase() === trimmedName.toLowerCase()) ||
      Boolean(pathKey && [skill.path, skill.realpath].some((path) => normalizeSkillPathKey(path) === pathKey)),
    );
    if (collision >= 0) {
      merged[collision] = entry;
      continue;
    }
    if ((pathKey && seenPaths.has(pathKey)) || seenSourceNames.has(sourceNameKey)) continue;
    merged.push(entry);
    if (pathKey) seenPaths.add(pathKey);
    seenSourceNames.add(sourceNameKey);
  }

  return merged;
}

function isZone1Source(source: SkillSourceKind, activeSource: SkillSourceKind | null): boolean {
  if (
    source === "workspace" ||
    source === "goat" ||
    source === "agents" ||
    source === "builtIn"
  ) {
    return true;
  }
  return activeSource !== null && source === activeSource;
}

function tierRankForSource(
  source: SkillSourceKind,
  activeSource: SkillSourceKind | null,
): SkillTierRank {
  if (source === "workspace" || source === "goat" || source === "agents") return 0;
  if (activeSource !== null && source === activeSource) return 1;
  if (source === "builtIn") return 2;
  return 3;
}

function emptySectionTitleForTier(
  tierRank: SkillTierRank,
  activeSource: SkillSourceKind | null,
): string {
  if (tierRank === 0) return "Global & Workspace";
  if (tierRank === 1 && activeSource) return SKILL_SOURCE_LABELS[activeSource];
  if (tierRank === 2) return "Built-in";
  return "Other harnesses";
}

/**
 * Promotes shared/symlinked/identical entries into the active harness (or Zone 1 global root)
 * and partitions the catalog into Zone 1 ("Available in this thread") and Zone 2 ("Other harnesses")
 * while deduplicating exact physical or contentHash duplicates between Zone 1 and Zone 2.
 */
export function prepareSkillsForActiveHarness(
  skills: ReadonlyArray<ComposerSkillEntry>,
  providerDriver?: string | null,
): PreparedHarnessSkills {
  const activeSource = resolveActiveSkillSource(providerDriver);
  let kept = preparedCatalogs.get(skills);
  if (!kept) preparedCatalogs.set(skills, (kept = new Map()));
  let prepared = kept.get(activeSource);
  if (!prepared) kept.set(activeSource, (prepared = partitionSkills(skills, activeSource)));
  return prepared;
}

function partitionSkills(
  skills: ReadonlyArray<ComposerSkillEntry>,
  activeSource: SkillSourceKind | null,
): PreparedHarnessSkills {
  const deduped = dedupeComposerSkills(skills);

  // 1. Active-harness (and Zone 1) `alsoIn` / `shadowed` promotion.
  const promoted: ComposerSkillEntry[] = [];
  for (const rawEntry of deduped) {
    const entry = normalizeEntryAlternateSources(rawEntry);
    const alts = mergeSources(entry.source, entry.alsoIn, entry.shadowed);
    if (!isZone1Source(entry.source, activeSource) && alts.length > 0) {
      let targetSource: SkillSourceKind | null = null;
      if (activeSource !== null && alts.includes(activeSource)) {
        targetSource = activeSource;
      } else {
        for (const fallback of ZONE1_FALLBACK_PROMOTION_ORDER) {
          if (alts.includes(fallback)) {
            targetSource = fallback;
            break;
          }
        }
      }
      if (targetSource !== null) {
        const nextAlts = mergeSources(targetSource, alts, [entry.source]);
        promoted.push({
          ...entry,
          source: targetSource,
          ...(nextAlts.length > 0 ? { alsoIn: nextAlts, shadowed: nextAlts } : {}),
        });
        continue;
      }
    }
    promoted.push(entry);
  }

  // Re-dedupe after promotion in case promoted entry collides on (source, name).
  const normalized = dedupeComposerSkills(promoted).map(normalizeEntryAlternateSources);

  // 2. Partition into Zone 1 and Zone 2.
  const zone1: ComposerSkillEntry[] = [];
  const zone2Raw: ComposerSkillEntry[] = [];
  for (const entry of normalized) {
    if (isZone1Source(entry.source, activeSource)) {
      zone1.push(entry);
    } else {
      zone2Raw.push(entry);
    }
  }

  // 3. Zone 1 vs Zone 2 identical-content / physical-realpath dedupe.
  const z1ByRealpath = new Map<string, number>();
  const z1ByNameHash = new Map<string, number>();
  for (let i = 0; i < zone1.length; i += 1) {
    const entry = zone1[i];
    if (!entry) continue;
    const rp = entry.realpath?.trim() || "";
    if (rp && !z1ByRealpath.has(rp)) z1ByRealpath.set(rp, i);
    const hash = entry.contentHash?.trim() || "";
    if (hash) {
      const nh = `${entry.name.trim().toLowerCase()}:${hash}`;
      if (!z1ByNameHash.has(nh)) z1ByNameHash.set(nh, i);
    }
  }

  const zone2: ComposerSkillEntry[] = [];
  for (const entry of zone2Raw) {
    const rp = entry.realpath?.trim() || "";
    const hash = entry.contentHash?.trim() || "";
    const nh = hash ? `${entry.name.trim().toLowerCase()}:${hash}` : "";
    const z1Idx =
      (rp ? z1ByRealpath.get(rp) : undefined) ?? (nh ? z1ByNameHash.get(nh) : undefined);
    if (z1Idx !== undefined) {
      const z1 = zone1[z1Idx];
      if (z1) {
        const nextAlts = mergeSources(
          z1.source,
          z1.alsoIn,
          z1.shadowed,
          entry.alsoIn,
          entry.shadowed,
          [entry.source],
        );
        const nextAliases = mergeAliases(z1.aliases, entry.aliases);
        zone1[z1Idx] = {
          ...z1,
          ...(nextAliases.length > 0 ? { aliases: nextAliases } : {}),
          ...(nextAlts.length > 0 ? { alsoIn: nextAlts, shadowed: nextAlts } : {}),
        };
      }
      continue;
    }
    zone2.push(entry);
  }

  return { activeSource, zone1, zone2 };
}

function defaultSkillItemId(skill: ComposerSkillEntry): string {
  if (skill.source === "goat") return `skill:global:${skill.name}`;
  if (skill.source === "builtIn") return `skill:builtin:${skill.name}`;
  return `skill:catalog:${skill.source}:${skill.name}`;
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
 * - Zone 1 ("Available in this thread"): Global & Workspace (`tierRank 0`), Active Harness (`tierRank 1`), Built-in (`tierRank 2`)
 * - Zone 2 ("Other harnesses"): non-active harnesses, strictly behind Zone 1 and never interleaved.
 */
export function rankSkillsTwoZone(input: RankSkillsTwoZoneInput): RankSkillsTwoZoneResult {
  const now = input.now ?? Date.now();
  const getItemId = input.getItemId ?? defaultSkillItemId;
  const trimmedQuery = input.query.trim();
  const { activeSource, zone1, zone2 } = prepareSkillsForActiveHarness(
    input.skills,
    input.providerDriver,
  );

  // Empty `$`: structured Zone 1 sections + collapsed Zone 2 harness groups.
  if (trimmedQuery.length === 0) {
    const frecencyCache = new Map<string, number>();
    const getFrec = (skill: ComposerSkillEntry): number => {
      const id = getItemId(skill);
      const cached = frecencyCache.get(id);
      if (cached !== undefined) return cached;
      const val = skillFrecency(skill, id, input.getUsage, now);
      frecencyCache.set(id, val);
      return val;
    };

    const globalWorkspace = zone1
      .filter((s) => tierRankForSource(s.source, activeSource) === 0)
      .sort((a, b) => {
        const fb = getFrec(b);
        const fa = getFrec(a);
        if (Math.abs(fb - fa) > SCORE_EPSILON) return fb - fa;
        const oa = GLOBAL_WORKSPACE_ORDER[a.source] ?? 9;
        const ob = GLOBAL_WORKSPACE_ORDER[b.source] ?? 9;
        if (oa !== ob) return oa - ob;
        return skillSortLabel(a).localeCompare(skillSortLabel(b)) || a.name.localeCompare(b.name);
      });

    const activeHarnessSkills =
      activeSource !== null
        ? zone1
            .filter((s) => tierRankForSource(s.source, activeSource) === 1)
            .sort((a, b) => {
              const fb = getFrec(b);
              const fa = getFrec(a);
              if (Math.abs(fb - fa) > SCORE_EPSILON) return fb - fa;
              return skillSortLabel(a).localeCompare(skillSortLabel(b)) || a.name.localeCompare(b.name);
            })
        : [];

    const builtInSkills = zone1
      .filter((s) => tierRankForSource(s.source, activeSource) === 2)
      .sort((a, b) => {
        const fb = getFrec(b);
        const fa = getFrec(a);
        if (Math.abs(fb - fa) > SCORE_EPSILON) return fb - fa;
        return skillSortLabel(a).localeCompare(skillSortLabel(b)) || a.name.localeCompare(b.name);
      });

    const available: RankedSkillEntry[] = [
      ...globalWorkspace.map((skill) => ({
        skill,
        zone: "available" as const,
        tierRank: 0 as const,
        sectionTitle: emptySectionTitleForTier(0, activeSource),
      })),
      ...activeHarnessSkills.map((skill) => ({
        skill,
        zone: "available" as const,
        tierRank: 1 as const,
        sectionTitle: emptySectionTitleForTier(1, activeSource),
      })),
      ...builtInSkills.map((skill) => ({
        skill,
        zone: "available" as const,
        tierRank: 2 as const,
        sectionTitle: emptySectionTitleForTier(2, activeSource),
      })),
    ];

    const otherHarnesses = HARNESS_SKILL_SOURCES.filter((h) => h !== activeSource);
    const otherHarnessGroups: OtherHarnessSkillGroup[] = [];
    for (const harness of otherHarnesses) {
      const groupSkills = zone2
        .filter((s) => s.source === harness)
        .sort((a, b) => {
          const fb = getFrec(b);
          const fa = getFrec(a);
          if (Math.abs(fb - fa) > SCORE_EPSILON) return fb - fa;
          return skillSortLabel(a).localeCompare(skillSortLabel(b)) || a.name.localeCompare(b.name);
        });
      if (groupSkills.length > 0) {
        otherHarnessGroups.push({
          harness,
          label: SKILL_SOURCE_LABELS[harness],
          skills: groupSkills,
        });
      }
    }

    return {
      activeSource,
      isEmptyQuery: true,
      available,
      other: [],
      otherHarnessGroups,
    };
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
      tierRank: tierRankForSource(skill.source, activeSource),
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
      tierRank: 3,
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
    activeSource,
    isEmptyQuery: false,
    available: z1Entries,
    other: z2Entries,
    otherHarnessGroups: [],
  };
}

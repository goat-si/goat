// Section grouping, type-prefix parser, deduplication, and app-window nesting for unified `@` mentions.
// Pure module — zero React/DOM dependencies.
import {
  extractBundleIdAlias,
  type ComposerSkillEntry,
  type ComputerUseTargets,
  type CuApp,
  type CuWindow,
  type MentionUsageMetadata,
  type SkillSourceKind,
} from "./composerCatalogTypes.ts";
import {
  compareRankedMentions,
  foldSearchText,
  insertTopMention,
  rankMentions,
  rankTopMentions,
  scoreMentions,
  SECONDARY_WEIGHT_DESCRIPTION,
  SECONDARY_WEIGHT_PATH_OR_URL,
  SECONDARY_WEIGHT_WINDOW_TITLE,
  type MentionCandidateUsage,
  type MentionKind,
  type RankedMention,
  type RankingCandidate,
  type SecondaryField,
} from "./mentionRanking.ts";

export type MentionPrefixKind = "bot" | "capability" | "skill" | "app" | "window" | "file" | "thread" | "tab";

export interface ParsedMentionQuery {
  readonly prefix: MentionPrefixKind | null;
  readonly query: string;
  readonly rawQuery: string;
}

const PREFIX_MAP: Readonly<Record<string, MentionPrefixKind>> = {
  bot: "bot",
  bots: "bot",
  capability: "capability",
  capabilities: "capability",
  skill: "skill",
  skills: "skill",
  app: "app",
  apps: "app",
  window: "window",
  windows: "window",
  file: "file",
  files: "file",
  thread: "thread",
  threads: "thread",
  tab: "tab",
  tabs: "tab",
};

const PREFIX_PATTERN = /^([a-z]+):(.*)$/i;

export function parseMentionQuery(rawQuery: string): ParsedMentionQuery {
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
 * Bare `@` MUST NOT trigger CUA helper calls.
 * Fetches CUA targets only on `@app:`/`@window:` prefix or a non-empty unprefixed `@q`.
 */
export function shouldFetchComputerUseTargets(rawQuery: string): boolean {
  const parsed = parseMentionQuery(rawQuery);
  if (parsed.prefix === "app" || parsed.prefix === "window") {
    return true;
  }
  if (parsed.prefix !== null) {
    return false;
  }
  return parsed.query.trim().length > 0;
}

export const MENTION_GLOBAL_CAP = 8;
export const MENTION_PER_KIND_CAP = 3;
export const MENTION_PREFIX_CAP = 20;
export const MENTION_RECENT_CAP = 5;
export const MENTION_NESTED_WINDOW_CAP = 3;

export const MENTION_SECTION_LABEL: Readonly<Record<MentionKind, string>> = {
  bot: "Bots",
  capability: "Capabilities",
  skill: "Skills",
  app: "Apps",
  window: "Windows",
  file: "Files & folders",
  tab: "Open tabs",
  thread: "Threads",
  model: "Models",
};

export interface MentionCategoryRow {
  readonly id: string;
  readonly kind: "category";
  readonly section: "Categories";
  readonly prefix: "@skill:" | "@app:" | "@file:" | "@thread:" | "@tab:";
  readonly label: string;
  readonly description: string;
}

export const BARE_AT_CATEGORY_ROWS: ReadonlyArray<MentionCategoryRow> = [
  {
    id: "category:skill",
    kind: "category",
    section: "Categories",
    prefix: "@skill:",
    label: "Skills",
    description: "Browse all installed and built-in skills",
  },
  {
    id: "category:app",
    kind: "category",
    section: "Categories",
    prefix: "@app:",
    label: "Apps",
    description: "Mention a running or installed application",
  },
  {
    id: "category:file",
    kind: "category",
    section: "Categories",
    prefix: "@file:",
    label: "Files",
    description: "Search files and folders in this workspace",
  },
  {
    id: "category:thread",
    kind: "category",
    section: "Categories",
    prefix: "@thread:",
    label: "Threads",
    description: "Reference another conversation thread",
  },
  {
    id: "category:tab",
    kind: "category",
    section: "Categories",
    prefix: "@tab:",
    label: "Tabs",
    description: "Reference an open browser tab",
  },
];

export interface MentionUnavailableNoticeRow {
  readonly id: string;
  readonly kind: "cua-notice";
  readonly section: "Apps";
  readonly reason: string;
  readonly settingsAction?: string | undefined;
}

export interface MentionAppEntry {
  readonly app: CuApp;
  readonly nestedWindows: ReadonlyArray<CuWindow>;
}

/** Deduplicates apps by `bundleId`, merging running state, windows, and aliases. */
export function dedupeCuApps(apps: ReadonlyArray<CuApp>): CuApp[] {
  const byBundle = new Map<string, CuApp>();
  for (const app of apps) {
    const key = app.bundleId.trim().toLowerCase();
    if (!key) continue;
    const prev = byBundle.get(key);
    if (!prev) {
      byBundle.set(key, app);
      continue;
    }
    const mergedAliases = Array.from(
      new Set([...(prev.aliases ?? []), ...(app.aliases ?? [])]),
    );
    const windowMap = new Map<string, CuWindow>();
    for (const w of [...(prev.windows ?? []), ...(app.windows ?? [])]) {
      if (!windowMap.has(w.windowId)) {
        windowMap.set(w.windowId, w);
      }
    }
    const lastUsedAt = Math.max(prev.lastUsedAt ?? 0, app.lastUsedAt ?? 0);
    const useCount = Math.max(prev.useCount ?? 0, app.useCount ?? 0);
    byBundle.set(key, {
      ...prev,
      ...app,
      name: app.running ? app.name : prev.name || app.name,
      localizedName: app.localizedName ?? prev.localizedName,
      aliases: mergedAliases,
      running: prev.running || app.running,
      frontmostBeforeGoat: Boolean(prev.frontmostBeforeGoat || app.frontmostBeforeGoat),
      hidden: Boolean(prev.hidden && app.hidden),
      alwaysAllowed: Boolean(prev.alwaysAllowed || app.alwaysAllowed),
      ...(lastUsedAt > 0 ? { lastUsedAt } : {}),
      ...(useCount > 0 ? { useCount } : {}),
      windows: [...windowMap.values()],
      usage: app.usage ?? prev.usage,
    });
  }
  return [...byBundle.values()];
}

function mergeSkillAliasLists(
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

function mergeSkillSourceLists(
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

/**
 * Deduplicates skills WITHOUT collapsing distinct same-named skills across different harnesses.
 * Collapses only:
 *   1. Exact physical symlink duplicates (same non-empty `realpath`)
 *   2. Same harness + name (`(source, name.toLowerCase())`)
 *   3. Exact identical content across harnesses (same non-empty `(name.toLowerCase(), contentHash)`)
 */
export function dedupeComposerSkills(
  skills: ReadonlyArray<ComposerSkillEntry>,
): ComposerSkillEntry[] {
  const result: ComposerSkillEntry[] = [];
  const byRealpath = new Map<string, number>();
  const bySourceName = new Map<string, number>();
  const byNameHash = new Map<string, number>();

  for (const skill of skills) {
    const nameKey = skill.name.trim().toLowerCase();
    if (!nameKey) continue;
    const rpKey = skill.realpath?.trim() || "";
    const sourceNameKey = `${skill.source}:${nameKey}`;
    const hashKey = skill.contentHash?.trim() ? `${nameKey}:${skill.contentHash.trim()}` : "";

    const existingIdx =
      (rpKey ? byRealpath.get(rpKey) : undefined) ??
      bySourceName.get(sourceNameKey) ??
      (hashKey ? byNameHash.get(hashKey) : undefined);

    if (existingIdx === undefined) {
      const idx = result.length;
      result.push(skill);
      bySourceName.set(sourceNameKey, idx);
      if (rpKey) byRealpath.set(rpKey, idx);
      if (hashKey) byNameHash.set(hashKey, idx);
      continue;
    }

    const prev = result[existingIdx];
    if (!prev) continue;
    const extraSource = skill.source !== prev.source ? [skill.source] : undefined;
    const aliases = mergeSkillAliasLists(prev.aliases, skill.aliases);
    const alsoIn = mergeSkillSourceLists(prev.source, prev.alsoIn, skill.alsoIn, extraSource);
    const shadowed = mergeSkillSourceLists(
      prev.source,
      prev.shadowed,
      skill.shadowed,
      prev.alsoIn,
      skill.alsoIn,
      extraSource,
    );
    const displayName = prev.displayName ?? skill.displayName;
    const description = prev.description ?? skill.description;
    const realpath = prev.realpath ?? skill.realpath;
    const contentHash = prev.contentHash ?? skill.contentHash;
    const pluginName = prev.pluginName ?? skill.pluginName;
    result[existingIdx] = {
      ...prev,
      ...(displayName !== undefined ? { displayName } : {}),
      ...(description !== undefined ? { description } : {}),
      ...(realpath !== undefined ? { realpath } : {}),
      ...(contentHash !== undefined ? { contentHash } : {}),
      ...(pluginName !== undefined ? { pluginName } : {}),
      ...(aliases.length > 0 ? { aliases } : {}),
      ...(alsoIn.length > 0 ? { alsoIn } : {}),
      ...(shadowed.length > 0 ? { shadowed } : {}),
    };
    if (rpKey && !byRealpath.has(rpKey)) byRealpath.set(rpKey, existingIdx);
    if (hashKey && !byNameHash.has(hashKey)) byNameHash.set(hashKey, existingIdx);
  }
  return result;
}

function toUsage(
  meta: MentionUsageMetadata | undefined,
  extra?: { readonly osUseCount?: number | undefined; readonly osLastUsedAt?: number | undefined },
): MentionCandidateUsage | undefined {
  if (!meta && !extra?.osUseCount && !extra?.osLastUsedAt) return undefined;
  return {
    ...(meta?.pickTimestamps
      ? { picks: meta.pickTimestamps.map((timestamp) => ({ timestamp, weight: 1 })) }
      : {}),
    ...(meta?.lastUsedAt !== undefined ? { lastUsedAt: meta.lastUsedAt } : {}),
    ...(meta?.latches ? { latches: meta.latches } : {}),
    ...(extra?.osUseCount !== undefined ? { osUseCount: extra.osUseCount } : {}),
    ...(extra?.osLastUsedAt !== undefined ? { osLastUsedAt: extra.osLastUsedAt } : {}),
  };
}

// One candidate per skill entry and options, so its prepared search text outlives a keystroke.
const skillCandidates = new WeakMap<ComposerSkillEntry, Map<string, RankingCandidate<ComposerSkillEntry>>>();

export interface SkillCandidateOptions {
  readonly includePath?: boolean | undefined;
  readonly activeHarnessSkill?: boolean | undefined;
}

export function skillEntryToCandidate(
  skill: ComposerSkillEntry,
  id?: string,
  options?: SkillCandidateOptions,
): RankingCandidate<ComposerSkillEntry> {
  const key = `${options?.includePath === true}:${options?.activeHarnessSkill === true}:${id ?? ""}`;
  let kept = skillCandidates.get(skill);
  if (!kept) skillCandidates.set(skill, (kept = new Map()));
  let candidate = kept.get(key);
  if (!candidate) kept.set(key, (candidate = buildSkillCandidate(skill, id, options)));
  return candidate;
}

function buildSkillCandidate(
  skill: ComposerSkillEntry,
  id: string | undefined,
  options: SkillCandidateOptions | undefined,
): RankingCandidate<ComposerSkillEntry> {
  const displayName = skill.displayName?.trim() || skill.name;
  const aliases: string[] = [];
  const seenAliases = new Set<string>([displayName.toLowerCase()]);
  const pushAlias = (raw: string | undefined) => {
    const trimmed = raw?.trim();
    if (!trimmed) return;
    const key = trimmed.toLowerCase();
    if (seenAliases.has(key)) return;
    seenAliases.add(key);
    aliases.push(trimmed);
  };
  pushAlias(skill.name);
  if (skill.name.startsWith("goat:")) {
    pushAlias(skill.name.slice("goat:".length));
  }
  for (const alias of skill.aliases ?? []) {
    pushAlias(alias);
  }
  const secondary: SecondaryField[] = [];
  if (skill.description?.trim()) {
    secondary.push({
      text: skill.description.trim(),
      weight: SECONDARY_WEIGHT_DESCRIPTION,
      kind: "description",
    });
  }
  if (options?.includePath === true && skill.path?.trim()) {
    secondary.push({
      text: skill.path.trim(),
      weight: SECONDARY_WEIGHT_PATH_OR_URL,
      kind: "path",
    });
  }
  return {
    id: id ?? `skill:${skill.source}:${skill.name}`,
    kind: "skill",
    primary: displayName,
    aliases,
    secondary,
    label: displayName,
    state: {
      workspaceSkill: skill.source === "workspace",
      ...(options?.activeHarnessSkill ? { activeHarnessSkill: true } : {}),
    },
    usage: toUsage(skill.usage),
    data: skill,
  };
}

export function cuAppToCandidate(app: CuApp): RankingCandidate<CuApp> {
  const aliases: string[] = [];
  if (app.localizedName?.trim() && app.localizedName.trim() !== app.name) {
    aliases.push(app.localizedName.trim());
  }
  const bundleAlias = extractBundleIdAlias(app.bundleId);
  if (bundleAlias && bundleAlias !== app.name) {
    aliases.push(bundleAlias);
  }
  for (const alias of app.aliases ?? []) {
    if (alias.trim() && !aliases.includes(alias.trim())) {
      aliases.push(alias.trim());
    }
  }
  const hasOnScreenWindow = Boolean(app.windows?.some((w) => w.onScreen !== false));
  const secondary: SecondaryField[] = [];
  if (app.bundleId) {
    secondary.push({ text: app.bundleId, weight: SECONDARY_WEIGHT_PATH_OR_URL });
  }
  return {
    id: `app:${app.bundleId}`,
    kind: "app",
    primary: app.localizedName?.trim() || app.name,
    aliases: app.localizedName?.trim() && app.localizedName.trim() !== app.name
      ? [app.name, ...aliases]
      : aliases,
    secondary,
    label: app.localizedName?.trim() || app.name,
    state: {
      running: app.running,
      frontmostBeforeGoat: app.frontmostBeforeGoat,
      hasOnScreenWindow,
      alwaysAllowed: app.alwaysAllowed,
    },
    usage: toUsage(app.usage, {
      osUseCount: app.useCount,
      osLastUsedAt: app.lastUsedAt,
    }),
    data: app,
  };
}

export interface WindowCandidatePayload {
  readonly app: CuApp;
  readonly window: CuWindow;
}

export function cuWindowToCandidate(
  app: CuApp,
  win: CuWindow,
): RankingCandidate<WindowCandidatePayload> {
  const secondary: SecondaryField[] = [
    { text: app.name, weight: SECONDARY_WEIGHT_DESCRIPTION },
  ];
  if (app.localizedName?.trim() && app.localizedName.trim() !== app.name) {
    secondary.push({ text: app.localizedName.trim(), weight: SECONDARY_WEIGHT_DESCRIPTION });
  }
  return {
    id: `window:${app.bundleId}:${win.windowId}`,
    kind: "window",
    primary: win.title,
    secondary: [
      { text: win.title, weight: SECONDARY_WEIGHT_WINDOW_TITLE },
      ...secondary,
    ],
    label: win.title,
    state: {
      running: app.running,
      frontmostBeforeGoat: app.frontmostBeforeGoat,
      hasOnScreenWindow: win.onScreen !== false,
      alwaysAllowed: app.alwaysAllowed,
    },
    usage: win.lastFocusedAt ? { lastUsedAt: win.lastFocusedAt } : undefined,
    data: { app, window: win },
  };
}

export interface MentionSection<TItem = unknown> {
  readonly title: string;
  readonly kind: MentionKind | "recent" | "category" | "cua-notice";
  readonly items: ReadonlyArray<TItem>;
}

export interface BuildMentionSectionsInput<TItem = unknown> {
  readonly rawQuery: string;
  readonly candidates: ReadonlyArray<RankingCandidate<TItem>>;
  readonly apps?: ReadonlyArray<CuApp> | undefined;
  readonly computerUseStatus?: ComputerUseTargets["status"] | undefined;
  readonly computerUseReason?: string | undefined;
  readonly computerUseSettingsAction?: string | undefined;
  readonly now?: number | undefined;
  readonly getUsage?: ((id: string) => MentionUsageMetadata | null | undefined) | undefined;
}

export type UnifiedSectionEntry<TItem = unknown> =
  | {
      readonly entryType: "candidate";
      readonly ranked: RankedMention<TItem>;
      readonly nestedWindows?: ReadonlyArray<RankedMention<WindowCandidatePayload>> | undefined;
    }
  | {
      readonly entryType: "window";
      readonly ranked: RankedMention<WindowCandidatePayload>;
    }
  | {
      readonly entryType: "category";
      readonly category: MentionCategoryRow;
    }
  | {
      readonly entryType: "cua-notice";
      readonly notice: MentionUnavailableNoticeRow;
    };

export interface BuildMentionSectionsResult<TItem = unknown> {
  readonly parsed: ParsedMentionQuery;
  readonly isBare: boolean;
  readonly sections: ReadonlyArray<MentionSection<UnifiedSectionEntry<TItem>>>;
  /** Flat ordered entries (used for keyboard navigation indexing). */
  readonly flatEntries: ReadonlyArray<UnifiedSectionEntry<TItem>>;
}

function prefixToKind(prefix: MentionPrefixKind): MentionKind {
  switch (prefix) {
    case "bot":
      return "bot";
    case "capability":
      return "capability";
    case "skill":
      return "skill";
    case "app":
      return "app";
    case "window":
      return "window";
    case "file":
      return "file";
    case "thread":
      return "thread";
    case "tab":
      return "tab";
  }
}

interface AppCandidates {
  readonly byBundle: ReadonlyMap<string, CuApp>;
  readonly apps: ReadonlyArray<RankingCandidate<CuApp>>;
  readonly windows: ReadonlyArray<RankingCandidate<WindowCandidatePayload>>;
}

const appCandidates = new WeakMap<ReadonlyArray<CuApp>, AppCandidates>();
const NO_APPS: ReadonlyArray<CuApp> = [];

/** The deduplicated apps of one listing and their windows as candidates, kept while the listing is the same array. */
function appCandidatesOf(listing: ReadonlyArray<CuApp>): AppCandidates {
  let kept = appCandidates.get(listing);
  if (!kept) {
    const deduped = dedupeCuApps(listing);
    kept = {
      byBundle: new Map(deduped.map((app) => [app.bundleId.toLowerCase(), app])),
      apps: deduped.map(cuAppToCandidate),
      windows: deduped.flatMap((app) => (app.windows ?? []).map((win) => cuWindowToCandidate(app, win))),
    };
    appCandidates.set(listing, kept);
  }
  return kept;
}

/** The order the merged `@query` list shows its rows in. */
function compareMergedMentions(a: RankedMention, b: RankedMention): number {
  if (Math.abs(b.score - a.score) > 1e-9) return b.score - a.score;
  if (Math.abs(b.textMatch - a.textMatch) > 1e-9) return b.textMatch - a.textMatch;
  return a.candidate.id.localeCompare(b.candidate.id);
}

/**
 * The matches the merged `@query` list can show, in rankMentions order. A kind shows MENTION_PER_KIND_CAP rows, so only that
 * many are kept while scoring; every matched app stays, because a matching window is listed under its app.
 */
export function topOfEachKind<TItem>(scored: ReadonlyArray<RankedMention<TItem>>): RankedMention<TItem>[] {
  const kept: RankedMention<TItem>[] = [];
  const topByKind = new Map<MentionKind, RankedMention<TItem>[]>();
  for (const mention of scored) {
    const { kind } = mention.candidate;
    if (kind === "app") {
      kept.push(mention);
      continue;
    }
    let top = topByKind.get(kind);
    if (!top) topByKind.set(kind, (top = []));
    insertTopMention(top, mention, MENTION_PER_KIND_CAP, (a, b) => compareMergedMentions(a, b) || compareRankedMentions(a, b));
  }
  for (const top of topByKind.values()) kept.push(...top);
  return kept.sort(compareRankedMentions);
}

/**
 * Builds the sectioned `@` mention result:
 * - Bare `@`: `Recent` (<= 5 items by frecency) + `Categories` (`@skill:`, `@app:`, `@file:`, `@thread:`, `@tab:`)
 * - Prefixed `@<kind>:q`: single section narrowed to that kind with cap 20
 * - Typed `@q`: unified ranking, per-kind pre-cap 3, global cap 8 (nested windows <= 3 under their app
 *   do NOT consume the 8-row cap), sections ordered by first appearance (best item's score order).
 */
export function buildMentionSections<TItem = unknown>(
  input: BuildMentionSectionsInput<TItem>,
): BuildMentionSectionsResult<TItem> {
  const now = input.now ?? Date.now();
  const parsed = parseMentionQuery(input.rawQuery);
  const { byBundle: appByBundle, apps, windows } = appCandidatesOf(input.apps ?? NO_APPS);

  // App & window candidates from the listing, unless `candidates` already provides them.
  const provided = new Set<string>();
  for (const candidate of input.candidates) {
    if (candidate.kind === "app" || candidate.kind === "window") provided.add(candidate.id);
  }
  const allAppCandidates = provided.size === 0 ? apps : apps.filter((candidate) => !provided.has(candidate.id));
  const allWindowCandidates = provided.size === 0 ? windows : windows.filter((candidate) => !provided.has(candidate.id));

  // Case 1: Bare `@` (empty query, no prefix)
  if (parsed.prefix === null && parsed.query.trim().length === 0) {
    // Only what was picked before has a frecency: drop the rest (every other thread) before sorting.
    const recentScored = scoreMentions(input.candidates, "", { now, getUsage: input.getUsage })
      .filter((entry) => entry.frecency > 0)
      .sort(compareRankedMentions)
      .sort((a, b) => b.frecency - a.frecency || b.lastUsedAt - a.lastUsedAt || b.score - a.score)
      .slice(0, MENTION_RECENT_CAP);

    const sections: MentionSection<UnifiedSectionEntry<TItem>>[] = [];
    if (recentScored.length > 0) {
      sections.push({
        title: "Recent",
        kind: "recent",
        items: recentScored.map((ranked) => ({ entryType: "candidate" as const, ranked })),
      });
    }
    // Bots come right after what was used last; one already listed there is not listed twice.
    const recentIds = new Set(recentScored.map((ranked) => ranked.candidate.id));
    const botCandidates = input.candidates.filter((c) => c.kind === "bot" && !recentIds.has(c.id));
    if (botCandidates.length > 0) {
      sections.push({
        title: MENTION_SECTION_LABEL.bot,
        kind: "bot",
        items: rankMentions(botCandidates, "", { now, getUsage: input.getUsage })
          .slice(0, MENTION_RECENT_CAP)
          .map((ranked) => ({ entryType: "candidate" as const, ranked })),
      });
    }
    const capabilityCandidates = input.candidates.filter((c) => c.kind === "capability");
    if (capabilityCandidates.length > 0) {
      const rankedCapabilities = rankMentions(capabilityCandidates, "", {
        now,
        getUsage: input.getUsage,
      });
      sections.push({
        title: MENTION_SECTION_LABEL.capability,
        kind: "capability",
        items: rankedCapabilities.map((ranked) => ({
          entryType: "candidate" as const,
          ranked,
        })),
      });
    }
    sections.push({
      title: "Categories",
      kind: "category",
      items: BARE_AT_CATEGORY_ROWS.map((category) => ({
        entryType: "category" as const,
        category,
      })),
    });

    return {
      parsed,
      isBare: true,
      sections,
      flatEntries: sections.flatMap((s) => s.items),
    };
  }

  const cuaNotice: MentionUnavailableNoticeRow | null =
    input.computerUseStatus === "unavailable" && input.computerUseReason
      ? {
          id: "cua:unavailable",
          kind: "cua-notice",
          section: "Apps",
          reason: input.computerUseReason,
          ...(input.computerUseSettingsAction
            ? { settingsAction: input.computerUseSettingsAction }
            : {}),
        }
      : null;

  // Case 2: Type prefix active (`@skill:`, `@app:`, `@window:`, `@file:`, `@thread:`, `@tab:`)
  if (parsed.prefix !== null) {
    const targetKind = prefixToKind(parsed.prefix);
    const sections: MentionSection<UnifiedSectionEntry<TItem>>[] = [];

    if (targetKind === "window") {
      const windowPool = [
        ...(input.candidates.filter((c) => c.kind === "window") as unknown as RankingCandidate<
          WindowCandidatePayload
        >[]),
        ...allWindowCandidates,
      ];
      const rankedWindows = rankTopMentions(windowPool, parsed.query, MENTION_PREFIX_CAP, {
        now,
        getUsage: input.getUsage,
      });

      const items: UnifiedSectionEntry<TItem>[] = rankedWindows.map((ranked) => ({
        entryType: "window" as const,
        ranked,
      }));
      if (cuaNotice && items.length === 0) {
        items.push({ entryType: "cua-notice", notice: cuaNotice });
      }
      if (items.length > 0) {
        sections.push({
          title: MENTION_SECTION_LABEL.window,
          kind: "window",
          items,
        });
      }
      return {
        parsed,
        isBare: false,
        sections,
        flatEntries: sections.flatMap((s) => s.items),
      };
    }

    if (targetKind === "app") {
      const appPool = [
        ...input.candidates.filter((c) => c.kind === "app"),
        ...(allAppCandidates as unknown as RankingCandidate<TItem>[]),
      ];
      const rankedApps = rankTopMentions(appPool, parsed.query, MENTION_PREFIX_CAP, {
        now,
        getUsage: input.getUsage,
      });

      const rankedWindows =
        parsed.query.trim().length > 0
          ? rankMentions(allWindowCandidates, parsed.query, { now, getUsage: input.getUsage })
          : [];
      const windowsByBundle = new Map<string, RankedMention<WindowCandidatePayload>[]>();
      for (const rw of rankedWindows) {
        const bKey = rw.candidate.data?.app.bundleId.toLowerCase();
        if (!bKey) continue;
        const list = windowsByBundle.get(bKey) ?? [];
        if (list.length < MENTION_NESTED_WINDOW_CAP) {
          list.push(rw);
          windowsByBundle.set(bKey, list);
        }
      }

      const items: UnifiedSectionEntry<TItem>[] = [];
      for (const ranked of rankedApps) {
        const bundleKey = ranked.candidate.id.startsWith("app:")
          ? ranked.candidate.id.slice("app:".length).toLowerCase()
          : "";
        const nested = bundleKey ? windowsByBundle.get(bundleKey) : undefined;
        items.push({
          entryType: "candidate" as const,
          ranked,
          ...(nested && nested.length > 0 ? { nestedWindows: nested } : {}),
        });
        if (nested) {
          for (const nw of nested) {
            items.push({ entryType: "window" as const, ranked: nw });
          }
        }
      }

      if (cuaNotice) {
        items.push({ entryType: "cua-notice", notice: cuaNotice });
      }

      if (items.length > 0) {
        sections.push({
          title: MENTION_SECTION_LABEL.app,
          kind: "app",
          items,
        });
      }
      return {
        parsed,
        isBare: false,
        sections,
        flatEntries: sections.flatMap((s) => s.items),
      };
    }

    const filteredPool = input.candidates.filter((c) => c.kind === targetKind);
    const ranked = rankTopMentions(filteredPool, parsed.query, MENTION_PREFIX_CAP, {
      now,
      getUsage: input.getUsage,
    });

    if (ranked.length > 0) {
      sections.push({
        title: MENTION_SECTION_LABEL[targetKind],
        kind: targetKind,
        items: ranked.map((r) => ({ entryType: "candidate" as const, ranked: r })),
      });
    }
    return {
      parsed,
      isBare: false,
      sections,
      flatEntries: sections.flatMap((s) => s.items),
    };
  }

  // Case 3: Typed unprefixed `@q`
  const query = parsed.query;
  const nonWindowPool: RankingCandidate<TItem>[] = [
    ...input.candidates.filter((c) => c.kind !== "window"),
    ...(allAppCandidates as unknown as RankingCandidate<TItem>[]),
  ];
  const windowPool: RankingCandidate<WindowCandidatePayload>[] = [
    ...(input.candidates.filter((c) => c.kind === "window") as unknown as RankingCandidate<
      WindowCandidatePayload
    >[]),
    ...allWindowCandidates,
  ];

  const rankedTop = topOfEachKind(scoreMentions(nonWindowPool, query, { now, getUsage: input.getUsage }));
  const rankedWindows = rankMentions(windowPool, query, { now, getUsage: input.getUsage });

  // Group matched windows under their parent app bundleId (<= 3 per app).
  const windowsByBundle = new Map<string, RankedMention<WindowCandidatePayload>[]>();
  for (const rw of rankedWindows) {
    const bKey = rw.candidate.data?.app.bundleId.toLowerCase();
    if (!bKey) continue;
    const list = windowsByBundle.get(bKey) ?? [];
    if (list.length < MENTION_NESTED_WINDOW_CAP) {
      list.push(rw);
      windowsByBundle.set(bKey, list);
    }
  }

  // Ensure any app with matching windows is present in the top-level pool so windows nest cleanly under it.
  const matchedAppBundles = new Set<string>();
  const mergedTop: Array<{
    readonly ranked: RankedMention<TItem>;
    readonly nestedWindows?: ReadonlyArray<RankedMention<WindowCandidatePayload>> | undefined;
  }> = [];

  for (const ranked of rankedTop) {
    if (ranked.candidate.kind === "app") {
      const bundleKey = ranked.candidate.id.startsWith("app:")
        ? ranked.candidate.id.slice("app:".length).toLowerCase()
        : "";
      if (bundleKey) matchedAppBundles.add(bundleKey);
      const nested = bundleKey ? windowsByBundle.get(bundleKey) : undefined;
      mergedTop.push({
        ranked,
        ...(nested && nested.length > 0 ? { nestedWindows: nested } : {}),
      });
    } else {
      mergedTop.push({ ranked });
    }
  }

  for (const [bundleKey, winList] of windowsByBundle.entries()) {
    if (matchedAppBundles.has(bundleKey)) continue;
    const app = appByBundle.get(bundleKey) ?? winList[0]?.candidate.data?.app;
    const bestWin = winList[0];
    if (!app || !bestWin) continue;
    const appCandidate = cuAppToCandidate(app) as unknown as RankingCandidate<TItem>;
    // Materialize parent app row scored by its best matching child window so Chrome appears with PR #123 nested under it.
    mergedTop.push({
      ranked: {
        ...bestWin,
        candidate: appCandidate,
      },
      nestedWindows: winList,
    });
  }

  // Re-sort after materializing parent apps for window hits.
  mergedTop.sort((a, b) => compareMergedMentions(a.ranked, b.ranked));

  // Apply per-kind pre-cap (3) and global cap (8); nested windows do NOT consume the 8-row cap!
  const kindCounts = new Map<MentionKind, number>();
  const kept: Array<{
    readonly ranked: RankedMention<TItem>;
    readonly nestedWindows?: ReadonlyArray<RankedMention<WindowCandidatePayload>> | undefined;
  }> = [];

  for (const entry of mergedTop) {
    if (kept.length >= MENTION_GLOBAL_CAP) break;
    const kind = entry.ranked.candidate.kind;
    const count = kindCounts.get(kind) ?? 0;
    if (count >= MENTION_PER_KIND_CAP) continue;
    kindCounts.set(kind, count + 1);
    kept.push(entry);
  }

  // Group into sections ordered by FIRST APPEARANCE (best item's score order).
  const sectionOrder: MentionKind[] = [];
  const sectionBuckets = new Map<MentionKind, UnifiedSectionEntry<TItem>[]>();

  for (const entry of kept) {
    const kind = entry.ranked.candidate.kind;
    let bucket = sectionBuckets.get(kind);
    if (!bucket) {
      bucket = [];
      sectionBuckets.set(kind, bucket);
      sectionOrder.push(kind);
    }
    bucket.push({
      entryType: "candidate",
      ranked: entry.ranked,
      ...(entry.nestedWindows ? { nestedWindows: entry.nestedWindows } : {}),
    });
    // Emit nested windows as selectable rows right beneath their parent app (without counting toward the 8-row cap).
    if (entry.nestedWindows) {
      for (const nw of entry.nestedWindows) {
        bucket.push({
          entryType: "window",
          ranked: nw,
        });
      }
    }
  }

  // A bot and a thread of the same name: the bot is the one to talk to, so its section comes first.
  const threadAt = sectionOrder.indexOf("thread");
  const botAt = sectionOrder.indexOf("bot");
  if (threadAt !== -1 && botAt > threadAt) {
    sectionOrder.splice(botAt, 1);
    sectionOrder.splice(threadAt, 0, "bot");
  }

  const sections: MentionSection<UnifiedSectionEntry<TItem>>[] = sectionOrder.map((kind) => ({
    title: MENTION_SECTION_LABEL[kind],
    kind,
    items: sectionBuckets.get(kind) ?? [],
  }));

  // If CUA is unavailable and user typed an unprefixed query, surface a compact notice row under Apps
  // when Apps isn't already showing results (or append to Apps section).
  if (cuaNotice && foldSearchText(query).length >= 2) {
    const appSection = sections.find((s) => s.kind === "app");
    if (!appSection) {
      sections.push({
        title: MENTION_SECTION_LABEL.app,
        kind: "cua-notice",
        items: [{ entryType: "cua-notice", notice: cuaNotice }],
      });
    }
  }

  return {
    parsed,
    isBare: false,
    sections,
    flatEntries: sections.flatMap((s) => s.items),
  };
}

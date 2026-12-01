// Live & client-local data sources for GOAT 2 composer triggers (@ / # / $ / /, W5-S2).
// - @ Files & folders: pluggable WorkspacePathSearchPort with bounded per-cwd cached BFS over client.workspaceListEntries
// - @ Open browser tabs: client-local useGoat2BrowserTabsStore for the active thread key
// - @ Threads: client-local HostClient cards (excluding active thread, bots, archived, side chats)
// - @ Models: live provider entries (enabled && probe.status !== "disabled" && !m.isLegacy, >= 2 query chars)
// - $ Skills: live GlobalSkills (client.rescanGlobalSkills() + HostSettings.disabledGlobalSkills) + message-invocable BUILTIN_SKILL_ITEMS
// - / Slash commands: /side (existing P3-T handoff), /model (ModelChip picker), /fork (live fork_thread)
// - # Pull requests: pluggable source slot with honest empty state until P3-G WS frames land
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type {
  BuiltInSkillName,
  GlobalSkillEntry,
  ServerProviderEntry,
  ServerProviderModel,
  ThreadCard,
  WorkspaceEntry,
} from "@goat2/contracts-rs";
import { scopedThreadKey } from "@goat/client-runtime/environment";
import type { HostClient } from "../../../../host/client.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { resolveModelShortName } from "../../../packages/client-runtime/src/modelShortName.ts";
import { useGoat2BrowserTabsStore, type Goat2BrowserTab } from "../../previewStateStore.ts";
import { useClientSettings } from "../../hooks/useSettings.ts";
import { useHostSettingsFeed } from "../hostSettingsFeed.ts";
import { BUILTIN_SKILL_ITEMS } from "../skillsMcpLogic.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import { basenameForChipPath } from "./composerChipNodes.tsx";
import type { ComposerTrigger, ComposerTriggerKind } from "./composerTriggerEngine.ts";

export interface WorkspacePathEntry {
  readonly path: string;
  readonly kind: "file" | "directory";
}

export interface WorkspacePathSearchResult {
  readonly entries: ReadonlyArray<WorkspacePathEntry>;
  readonly truncated: boolean;
}

/** Pluggable workspace path search port (interim BFS today; swap in dedicated WS search RPC when available). */
export interface WorkspacePathSearchPort {
  search(input: {
    readonly cwd: string;
    readonly query: string;
    readonly signal?: AbortSignal;
  }): Promise<WorkspacePathSearchResult>;
}

export interface ComposerPullRequestSuggestion {
  readonly number: number;
  readonly title: string;
  readonly url: string;
  readonly state?: "open" | "draft" | "merged" | "closed";
}

export type ComposerSlashCommandName = "side" | "model" | "fork";

export type ComposerTriggerItem =
  | {
      readonly id: string;
      readonly kind: "path";
      readonly category: "Files & folders";
      readonly path: string;
      readonly pathKind: "file" | "directory";
      readonly label: string;
      readonly description: string;
    }
  | {
      readonly id: string;
      readonly kind: "tab";
      readonly category: "Open tabs";
      readonly tabId: string;
      readonly title: string;
      readonly url: string;
      readonly label: string;
      readonly description: string;
    }
  | {
      readonly id: string;
      readonly kind: "thread";
      readonly category: "Threads";
      readonly threadId: string;
      readonly title: string;
      readonly label: string;
      readonly description: string;
    }
  | {
      readonly id: string;
      readonly kind: "model";
      readonly category: "Models";
      readonly instanceId: string;
      readonly model: string;
      readonly driver: string;
      readonly label: string;
      readonly description: string;
    }
  | {
      readonly id: string;
      readonly kind: "skill";
      readonly category: "Global skills" | "Built-in skills";
      readonly name: string;
      readonly sourceKind: "global" | "builtin";
      readonly label: string;
      readonly description: string;
    }
  | {
      readonly id: string;
      readonly kind: "slash-command";
      readonly category: "Commands";
      readonly command: ComposerSlashCommandName;
      readonly label: string;
      readonly description: string;
    }
  | {
      readonly id: string;
      readonly kind: "pull-request";
      readonly category: "Pull requests";
      readonly number: number;
      readonly title: string;
      readonly url: string;
      readonly state?: "open" | "draft" | "merged" | "closed";
      readonly label: string;
      readonly description: string;
    };

export const BFS_MAX_DEPTH = 3;
export const BFS_MAX_DIRS = 40;
export const BFS_MAX_ENTRIES = 600;
export const WORKSPACE_CACHE_TTL_MS = 30_000;
export const MIN_MODEL_MENTION_QUERY_LENGTH = 2;

const MAX_FILE_RESULTS = 20;
const MAX_TAB_RESULTS = 6;
const MAX_THREAD_RESULTS = 6;
const MAX_MODEL_RESULTS = 8;

/** Built-in skills that can be invoked directly in a composer message via `$<name>` (matching BUILTIN_SKILL_ITEMS). */
export const MESSAGE_INVOCABLE_BUILTIN_SKILLS: ReadonlySet<BuiltInSkillName> = new Set([
  "goat-discipline",
  "goat-docs",
]);

export const BFS_SKIP_DIR_NAMES: ReadonlySet<string> = new Set([
  "node_modules",
  ".git",
  "target",
  "dist",
  ".next",
  ".turbo",
  ".cache",
  "build",
  "coverage",
  ".venv",
  "__pycache__",
]);

export const PULL_REQUESTS_UNCONNECTED_MESSAGE =
  "Pull requests aren't connected to the composer yet";

interface CachedWorkspaceIndex {
  readonly entries: ReadonlyArray<WorkspacePathEntry>;
  readonly truncated: boolean;
  readonly fetchedAt: number;
}

const workspaceIndexCache = new Map<string, CachedWorkspaceIndex>();
const globalSkillsCache = new WeakMap<
  HostClient,
  { readonly skills: ReadonlyArray<GlobalSkillEntry>; readonly fetchedAt: number }
>();

export function __resetComposerTriggerCachesForTests(): void {
  workspaceIndexCache.clear();
}

export type WorkspaceListDirFn = (
  cwd: string,
  directoryPath: string,
) => Promise<{
  readonly ok: boolean;
  readonly entries?: ReadonlyArray<WorkspaceEntry>;
  readonly truncated?: boolean;
}>;

function isSkippedDirName(path: string): boolean {
  const base = basenameForChipPath(path);
  return BFS_SKIP_DIR_NAMES.has(base);
}

/**
 * Scores a candidate string against a lowercase query. Returns -1 when unmatched; higher is better.
 * Supports exact match, prefix, word/segment boundary, substring, and ordered fuzzy subsequence.
 */
export function scoreTriggerMatch(queryRaw: string, primaryRaw: string, secondaryRaw = ""): number {
  const query = queryRaw.trim().toLowerCase();
  if (query.length === 0) return 1;
  const primary = primaryRaw.toLowerCase();
  const secondary = secondaryRaw.toLowerCase();

  if (primary === query) return 1000;
  if (primary.startsWith(query)) return 800 - (primary.length - query.length) * 0.1;
  const primaryIdx = primary.indexOf(query);
  if (primaryIdx >= 0) {
    const atBoundary = primaryIdx === 0 || /[/\\._\-\s:]/.test(primary[primaryIdx - 1] ?? "");
    return (atBoundary ? 650 : 500) - primaryIdx;
  }
  if (secondary.length > 0) {
    if (secondary === query) return 450;
    if (secondary.startsWith(query)) return 400;
    const secondaryIdx = secondary.indexOf(query);
    if (secondaryIdx >= 0) return 300 - secondaryIdx * 0.5;
  }

  // Fuzzy subsequence fallback across primary + secondary
  const haystack = secondary.length > 0 ? `${primary} ${secondary}` : primary;
  let qi = 0;
  let consecutive = 0;
  let maxConsecutive = 0;
  for (let hi = 0; hi < haystack.length && qi < query.length; hi += 1) {
    if (haystack[hi] === query[qi]) {
      qi += 1;
      consecutive += 1;
      if (consecutive > maxConsecutive) maxConsecutive = consecutive;
    } else {
      consecutive = 0;
    }
  }
  if (qi === query.length) {
    return 100 + maxConsecutive * 10 - haystack.length * 0.05;
  }
  return -1;
}

export function rankWorkspaceEntries(
  entries: ReadonlyArray<WorkspacePathEntry>,
  query: string,
  limit = MAX_FILE_RESULTS,
): ReadonlyArray<WorkspacePathEntry> {
  const q = query.trim();
  if (q.length === 0) {
    return [...entries]
      .sort((a, b) => {
        const depthA = a.path.split("/").length;
        const depthB = b.path.split("/").length;
        if (depthA !== depthB) return depthA - depthB;
        return a.path.localeCompare(b.path);
      })
      .slice(0, limit);
  }
  const scored: Array<{ entry: WorkspacePathEntry; score: number }> = [];
  for (const entry of entries) {
    const base = basenameForChipPath(entry.path);
    const score = scoreTriggerMatch(q, base, entry.path);
    if (score >= 0) {
      scored.push({ entry, score });
    }
  }
  scored.sort((a, b) => b.score - a.score || a.entry.path.localeCompare(b.entry.path));
  return scored.slice(0, limit).map((s) => s.entry);
}

/**
 * Bounded per-cwd cached BFS over `client.workspaceListEntries(cwd, dir)`.
 * Walks at most `maxDepth` (default 3) levels and `maxDirs` (default 40) directories,
 * skipping heavy/ignored folders (`node_modules`, `.git`, `target`, `dist`, etc.).
 */
export function createBfsWorkspacePathSearchPort(
  listDir: WorkspaceListDirFn,
  options?: {
    readonly maxDepth?: number;
    readonly maxDirs?: number;
    readonly maxEntries?: number;
    readonly cacheTtlMs?: number;
    readonly now?: () => number;
  },
): WorkspacePathSearchPort {
  const maxDepth = options?.maxDepth ?? BFS_MAX_DEPTH;
  const maxDirs = options?.maxDirs ?? BFS_MAX_DIRS;
  const maxEntries = options?.maxEntries ?? BFS_MAX_ENTRIES;
  const cacheTtlMs = options?.cacheTtlMs ?? WORKSPACE_CACHE_TTL_MS;
  const now = options?.now ?? (() => Date.now());

  return {
    async search({ cwd, query, signal }): Promise<WorkspacePathSearchResult> {
      if (!cwd) return { entries: [], truncated: false };
      if (signal?.aborted) {
        throw new DOMException("Aborted", "AbortError");
      }

      const cached = workspaceIndexCache.get(cwd);
      if (cached && now() - cached.fetchedAt < cacheTtlMs) {
        return {
          entries: rankWorkspaceEntries(cached.entries, query),
          truncated: cached.truncated,
        };
      }

      const collected: WorkspacePathEntry[] = [];
      const seenPaths = new Set<string>();
      const queue: Array<{ dir: string; depth: number }> = [{ dir: "", depth: 0 }];
      let dirsVisited = 0;
      let truncated = false;
      let rootSucceeded = false;

      while (queue.length > 0 && dirsVisited < maxDirs && collected.length < maxEntries) {
        if (signal?.aborted) {
          throw new DOMException("Aborted", "AbortError");
        }
        const current = queue.shift()!;
        dirsVisited += 1;
        let res: Awaited<ReturnType<WorkspaceListDirFn>>;
        try {
          res = await listDir(cwd, current.dir);
        } catch {
          if (current.dir === "") {
            // Never poison workspaceIndexCache when root listing throws (e.g. disconnected host).
            return { entries: [], truncated: false };
          }
          continue;
        }
        if (signal?.aborted) {
          throw new DOMException("Aborted", "AbortError");
        }
        if (!res.ok) {
          if (current.dir === "") {
            // Never poison workspaceIndexCache when root listing fails (e.g. disconnected/refused).
            return { entries: [], truncated: false };
          }
          continue;
        }
        if (current.dir === "") {
          rootSucceeded = true;
        }
        if (!res.entries) continue;
        if (res.truncated) truncated = true;

        for (const entry of res.entries) {
          if (entry.ignored) continue;
          const cleanPath = entry.path.replace(/^\/+/, "").replace(/\/+$/, "");
          if (!cleanPath || seenPaths.has(cleanPath)) continue;
          if (entry.kind === "directory" && isSkippedDirName(cleanPath)) continue;

          seenPaths.add(cleanPath);
          collected.push({ path: cleanPath, kind: entry.kind });
          if (collected.length >= maxEntries) {
            truncated = true;
            break;
          }
          if (entry.kind === "directory" && current.depth + 1 < maxDepth) {
            queue.push({ dir: cleanPath, depth: current.depth + 1 });
          }
        }
      }

      if (queue.length > 0) {
        truncated = true;
      }

      if (rootSucceeded) {
        workspaceIndexCache.set(cwd, {
          entries: collected,
          truncated,
          fetchedAt: now(),
        });
      }

      return {
        entries: rankWorkspaceEntries(collected, query),
        truncated,
      };
    },
  };
}

/** Filters and formats `@` model mention suggestions (enabled, non-disabled probe, non-legacy, >= 2 chars). */
export function buildModelMentionItems(
  providers: ReadonlyArray<ServerProviderEntry> | null | undefined,
  query: string,
): ReadonlyArray<Extract<ComposerTriggerItem, { kind: "model" }>> {
  const q = query.trim();
  if (!providers || q.length < MIN_MODEL_MENTION_QUERY_LENGTH) return [];

  const matches: Array<{
    item: Extract<ComposerTriggerItem, { kind: "model" }>;
    score: number;
  }> = [];

  for (const entry of providers) {
    if (!entry.enabled || entry.probe.status === "disabled") continue;
    const providerLabel = entry.displayName?.trim() || entry.instanceId;
    for (const model of entry.probe.models as ReadonlyArray<ServerProviderModel>) {
      if (model.isLegacy) continue;
      const shortName = resolveModelShortName(model, entry.driver) ?? model.name;
      const haystack = `${model.name} ${model.slug} ${providerLabel} ${model.subProvider ?? ""}`;
      const score = scoreTriggerMatch(q, shortName, haystack);
      if (score < 0) continue;
      matches.push({
        score,
        item: {
          id: `model:${entry.instanceId}/${model.slug}`,
          kind: "model",
          category: "Models",
          instanceId: entry.instanceId,
          model: model.slug,
          driver: entry.driver,
          label: shortName,
          description: `${providerLabel} · ${model.slug}`,
        },
      });
    }
  }

  matches.sort((a, b) => b.score - a.score || a.item.label.localeCompare(b.item.label));
  return matches.slice(0, MAX_MODEL_RESULTS).map((m) => m.item);
}

/** Filters and formats `@` thread mention suggestions from client-local cards. */
export function buildThreadMentionItems(
  cards: Readonly<Record<string, ThreadCard>> | null | undefined,
  activeThreadId: string | null,
  query: string,
): ReadonlyArray<Extract<ComposerTriggerItem, { kind: "thread" }>> {
  if (!cards) return [];
  const q = query.trim();
  const candidates: Array<{
    item: Extract<ComposerTriggerItem, { kind: "thread" }>;
    score: number;
    updatedAt: string;
  }> = [];

  for (const card of Object.values(cards)) {
    if (card.id === activeThreadId) continue;
    if (card.kind === "bot") continue;
    if (card.archivedAt) continue;
    if (card.sideChatOf) continue;

    const title = card.title?.trim() || card.id;
    const cwdBase = card.engine?.cwd ? basenameForChipPath(card.engine.cwd) : "";
    const score = scoreTriggerMatch(q, title, `${cwdBase} ${card.id}`);
    if (score < 0) continue;

    candidates.push({
      score,
      updatedAt: card.updatedAt ?? "",
      item: {
        id: `thread:${card.id}`,
        kind: "thread",
        category: "Threads",
        threadId: card.id,
        title,
        label: title,
        description: cwdBase || "Thread",
      },
    });
  }

  candidates.sort((a, b) => {
    if (q.length > 0 && b.score !== a.score) return b.score - a.score;
    return b.updatedAt.localeCompare(a.updatedAt);
  });
  return candidates.slice(0, MAX_THREAD_RESULTS).map((c) => c.item);
}

/** Filters and formats `@` open browser tab suggestions from `useGoat2BrowserTabsStore`. */
export function buildBrowserTabMentionItems(
  tabs: Readonly<Record<string, Goat2BrowserTab>> | null | undefined,
  query: string,
): ReadonlyArray<Extract<ComposerTriggerItem, { kind: "tab" }>> {
  if (!tabs) return [];
  const q = query.trim();
  const matches: Array<{
    item: Extract<ComposerTriggerItem, { kind: "tab" }>;
    score: number;
  }> = [];

  for (const tab of Object.values(tabs)) {
    const url = tab.url?.trim();
    if (!url) continue;
    const title = tab.title?.trim() || url;
    const score = scoreTriggerMatch(q, title, url);
    if (score < 0) continue;
    matches.push({
      score,
      item: {
        id: `tab:${tab.tabId}`,
        kind: "tab",
        category: "Open tabs",
        tabId: tab.tabId,
        title,
        url,
        label: title,
        description: url,
      },
    });
  }

  matches.sort((a, b) => b.score - a.score || a.item.label.localeCompare(b.item.label));
  return matches.slice(0, MAX_TAB_RESULTS).map((m) => m.item);
}

/** Filters and formats `$` skill suggestions (live GlobalSkills + message-invocable BUILTIN_SKILL_ITEMS). */
export function buildSkillTriggerItems(input: {
  readonly globalSkills: ReadonlyArray<GlobalSkillEntry>;
  readonly disabledGlobalSkills: ReadonlyArray<string>;
  readonly disabledBuiltInSkills: ReadonlyArray<string>;
  readonly query: string;
}): ReadonlyArray<Extract<ComposerTriggerItem, { kind: "skill" }>> {
  const { globalSkills, disabledGlobalSkills, disabledBuiltInSkills, query } = input;
  const q = query.trim();
  const disabledGlobal = new Set(disabledGlobalSkills);
  const disabledBuiltIn = new Set(disabledBuiltInSkills);

  const seenNames = new Set<string>();
  const globalMatches: Array<{
    item: Extract<ComposerTriggerItem, { kind: "skill" }>;
    score: number;
  }> = [];
  for (const skill of globalSkills) {
    if (!skill.enabled) continue;
    if (disabledGlobal.has(skill.name)) continue;
    if (skill.userInvocable === false) continue;
    const normalizedName = skill.name.trim().toLowerCase();
    if (seenNames.has(normalizedName)) continue;
    seenNames.add(normalizedName);
    const label = skill.displayName?.trim() || skill.name;
    const desc = skill.description?.trim() || skill.name;
    const score = scoreTriggerMatch(q, skill.name, `${label} ${desc}`);
    if (score < 0) continue;
    globalMatches.push({
      score,
      item: {
        id: `skill:global:${skill.name}`,
        kind: "skill",
        category: "Global skills",
        name: skill.name,
        sourceKind: "global",
        label,
        description: desc,
      },
    });
  }
  globalMatches.sort((a, b) => b.score - a.score || a.item.name.localeCompare(b.item.name));

  const builtInMatches: Array<{
    item: Extract<ComposerTriggerItem, { kind: "skill" }>;
    score: number;
  }> = [];
  for (const skill of BUILTIN_SKILL_ITEMS) {
    if (!MESSAGE_INVOCABLE_BUILTIN_SKILLS.has(skill.name)) continue;
    if (disabledBuiltIn.has(skill.name)) continue;
    const normalizedName = skill.name.trim().toLowerCase();
    if (seenNames.has(normalizedName)) continue;
    seenNames.add(normalizedName);
    const score = scoreTriggerMatch(q, skill.name, `${skill.label} ${skill.description}`);
    if (score < 0) continue;
    builtInMatches.push({
      score,
      item: {
        id: `skill:builtin:${skill.name}`,
        kind: "skill",
        category: "Built-in skills",
        name: skill.name,
        sourceKind: "builtin",
        label: skill.label,
        description: `$${skill.name} · ${skill.description}`,
      },
    });
  }
  builtInMatches.sort((a, b) => b.score - a.score || a.item.name.localeCompare(b.item.name));

  return [...globalMatches.map((m) => m.item), ...builtInMatches.map((m) => m.item)];
}

/**
 * Builds `/` slash menu items: built-in slash commands (`/side`, `/model`, `/fork`), plus
 * deduplicated user-invocable skills when `showSkillsInSlashMenu` is enabled (matching GOAT v1
 * `useComposerMenuItems.ts` + `composerSlashCommandSearch.ts` @916b5ccc1b2).
 */
export function buildSlashMenuItems(input: {
  readonly query: string;
  readonly sideChatAvailable: boolean;
  readonly canFork: boolean;
  readonly showSkillsInSlashMenu: boolean;
  readonly globalSkills: ReadonlyArray<GlobalSkillEntry>;
  readonly disabledGlobalSkills: ReadonlyArray<string>;
  readonly disabledBuiltInSkills: ReadonlyArray<string>;
}): ReadonlyArray<Extract<ComposerTriggerItem, { kind: "slash-command" | "skill" }>> {
  const commandItems = buildSlashCommandItems({
    query: input.query,
    sideChatAvailable: input.sideChatAvailable,
    canFork: input.canFork,
  });
  if (!input.showSkillsInSlashMenu) {
    return commandItems;
  }

  const normalizedQuery = input.query.trim().toLowerCase();
  const skillQuery =
    normalizedQuery === "skill"
      ? ""
      : normalizedQuery.startsWith("skill:")
        ? normalizedQuery.slice("skill:".length)
        : normalizedQuery;

  const matchedSkills = buildSkillTriggerItems({
    globalSkills: input.globalSkills,
    disabledGlobalSkills: input.disabledGlobalSkills,
    disabledBuiltInSkills: input.disabledBuiltInSkills,
    query: skillQuery,
  });

  // Match GOAT v1 composerSlashCommandSearch.ts: typing a prefix of "skill" (e.g. `/sk`) also surfaces skills.
  if (
    normalizedQuery.length > 0 &&
    normalizedQuery !== "skill" &&
    !normalizedQuery.startsWith("skill:") &&
    "skill".startsWith(normalizedQuery)
  ) {
    const allSkills = buildSkillTriggerItems({
      globalSkills: input.globalSkills,
      disabledGlobalSkills: input.disabledGlobalSkills,
      disabledBuiltInSkills: input.disabledBuiltInSkills,
      query: "",
    });
    const matchedIds = new Set(matchedSkills.map((item) => item.id));
    const fallbackSkills = allSkills.filter((item) => !matchedIds.has(item.id));
    // Keep "Global skills" contiguous before "Built-in skills" so ComposerTriggerMenu never splits
    // a category into two groups with duplicate React keys.
    const matchedGlobal = matchedSkills.filter((item) => item.sourceKind === "global");
    const fallbackGlobal = fallbackSkills.filter((item) => item.sourceKind === "global");
    const matchedBuiltIn = matchedSkills.filter((item) => item.sourceKind === "builtin");
    const fallbackBuiltIn = fallbackSkills.filter((item) => item.sourceKind === "builtin");
    return [
      ...commandItems,
      ...matchedGlobal,
      ...fallbackGlobal,
      ...matchedBuiltIn,
      ...fallbackBuiltIn,
    ];
  }

  return [...commandItems, ...matchedSkills];
}

/** Builds `/` slash command suggestions (`/side`, `/model`, `/fork`). */
export function buildSlashCommandItems(input: {
  readonly query: string;
  readonly sideChatAvailable: boolean;
  readonly canFork: boolean;
}): ReadonlyArray<Extract<ComposerTriggerItem, { kind: "slash-command" }>> {
  const all: Array<Extract<ComposerTriggerItem, { kind: "slash-command" }>> = [];
  if (input.sideChatAvailable) {
    all.push({
      id: "slash:side",
      kind: "slash-command",
      category: "Commands",
      command: "side",
      label: "/side",
      description: "Ask a quick question in a side chat",
    });
  }
  all.push({
    id: "slash:model",
    kind: "slash-command",
    category: "Commands",
    command: "model",
    label: "/model",
    description: "Switch model, effort, or speed",
  });
  if (input.canFork) {
    all.push({
      id: "slash:fork",
      kind: "slash-command",
      category: "Commands",
      command: "fork",
      label: "/fork",
      description: "Fork this thread into a new conversation",
    });
  }

  const q = input.query.trim();
  if (q.length === 0) return all;
  const scored = all
    .map((item) => ({ item, score: scoreTriggerMatch(q, item.command) }))
    .filter((entry) => entry.score >= 0);
  scored.sort((a, b) => b.score - a.score);
  return scored.map((entry) => entry.item);
}

/** Builds `#` pull request suggestions when a pluggable source is supplied. */
export function buildPullRequestItems(
  pullRequests: ReadonlyArray<ComposerPullRequestSuggestion> | null | undefined,
  query: string,
): ReadonlyArray<Extract<ComposerTriggerItem, { kind: "pull-request" }>> {
  if (!pullRequests || pullRequests.length === 0) return [];
  const q = query.trim();
  const scored: Array<{
    item: Extract<ComposerTriggerItem, { kind: "pull-request" }>;
    score: number;
  }> = [];
  for (const pr of pullRequests) {
    const score = scoreTriggerMatch(q, String(pr.number), pr.title);
    if (score < 0) continue;
    scored.push({
      score,
      item: {
        id: `pr:${pr.number}`,
        kind: "pull-request",
        category: "Pull requests",
        number: pr.number,
        title: pr.title,
        url: pr.url,
        ...(pr.state ? { state: pr.state } : {}),
        label: `#${pr.number} ${pr.title}`,
        description: pr.url,
      },
    });
  }
  scored.sort((a, b) => b.score - a.score || b.item.number - a.item.number);
  return scored.map((entry) => entry.item);
}

const EMPTY_CARDS: Readonly<Record<string, ThreadCard>> = {};
const NOOP_SUBSCRIBE = () => () => {};

function useOptionalHostCards(
  override?: Readonly<Record<string, ThreadCard>> | null,
): Readonly<Record<string, ThreadCard>> {
  const client = useOptionalHostClient();
  const subscribe = useMemo(
    () => (client && !override ? client.subscribe : NOOP_SUBSCRIBE),
    [client, override],
  );
  const getSnapshot = useMemo(
    () => (client && !override ? () => client.getSnapshot().state.cards : () => EMPTY_CARDS),
    [client, override],
  );
  const live = useSyncExternalStore(subscribe, getSnapshot, () => EMPTY_CARDS);
  return override ?? live;
}

export interface UseComposerTriggerSourcesInput {
  readonly trigger: ComposerTrigger | null;
  readonly cwd: string | null;
  readonly threadId: string | null;
  readonly providers?: ReadonlyArray<ServerProviderEntry> | null | undefined;
  readonly sideChatAvailable: boolean;
  readonly canFork: boolean;
  /** Optional pluggable workspace path search port (defaults to bounded BFS over client.workspaceListEntries). */
  readonly pathSearchPort?: WorkspacePathSearchPort | undefined;
  /** Optional pluggable pull request suggestions slot (ready for P3-G WS frames). */
  readonly pullRequests?: ReadonlyArray<ComposerPullRequestSuggestion> | null | undefined;
  /** Optional overrides for deterministic unit/component tests. */
  readonly cardsOverride?: Readonly<Record<string, ThreadCard>> | null | undefined;
  readonly globalSkillsOverride?: ReadonlyArray<GlobalSkillEntry> | null | undefined;
  readonly disabledGlobalSkillsOverride?: ReadonlyArray<string> | undefined;
  readonly disabledBuiltInSkillsOverride?: ReadonlyArray<string> | undefined;
  readonly showSkillsInSlashMenuOverride?: boolean | undefined;
}

export interface ComposerTriggerSourcesResult {
  readonly items: ReadonlyArray<ComposerTriggerItem>;
  readonly isLoading: boolean;
  readonly emptyMessage: string;
}

function defaultEmptyMessage(
  kind: ComposerTriggerKind | null,
  query: string,
  hasPullRequestSource: boolean,
  showSkillsInSlashMenu: boolean,
): string {
  switch (kind) {
    case "pull-request":
      return hasPullRequestSource
        ? query.trim()
          ? `No pull requests matching "#${query.trim()}"`
          : "No open pull requests"
        : PULL_REQUESTS_UNCONNECTED_MESSAGE;
    case "slash-command":
      return query.trim()
        ? showSkillsInSlashMenu
          ? `No command or skill matching "/${query.trim()}"`
          : `No command matching "/${query.trim()}"`
        : showSkillsInSlashMenu
          ? "No commands or skills available"
          : "No commands available";
    case "skill":
      return query.trim() ? `No skills matching "$${query.trim()}"` : "No skills available";
    case "path":
      return query.trim() ? `No files, tabs, threads, or models matching "@${query.trim()}"` : "Type to search files, tabs, threads, or models";
    default:
      return "No suggestions";
  }
}

export function useComposerTriggerSources(
  input: UseComposerTriggerSourcesInput,
): ComposerTriggerSourcesResult {
  const {
    trigger,
    cwd,
    threadId,
    providers,
    sideChatAvailable,
    canFork,
    pathSearchPort,
    pullRequests,
    cardsOverride,
    globalSkillsOverride,
    disabledGlobalSkillsOverride,
    disabledBuiltInSkillsOverride,
    showSkillsInSlashMenuOverride,
  } = input;

  const client = useOptionalHostClient();
  const cards = useOptionalHostCards(cardsOverride);
  const { liveSettings } = useHostSettingsFeed();
  const storedShowSkillsInSlashMenu = useClientSettings((s) => s.showSkillsInSlashMenu);
  const showSkillsInSlashMenu = showSkillsInSlashMenuOverride ?? storedShowSkillsInSlashMenu;

  // Client-local open browser tabs for the active thread (or new-thread page).
  const threadBrowserKey = useMemo(
    () => scopedThreadKey(rightPanelThreadRef(threadId)),
    [threadId],
  );
  const browserTabs = useGoat2BrowserTabsStore(
    (state) => state.byThreadKey[threadBrowserKey]?.tabs,
  );

  // Default bounded BFS port wired to client.workspaceListEntries.
  const defaultPort = useMemo<WorkspacePathSearchPort | null>(() => {
    if (!client) return null;
    return createBfsWorkspacePathSearchPort(async (dirCwd, directoryPath) => {
      const result = await client.workspaceListEntries(dirCwd, directoryPath);
      if (!result.ok) return { ok: false };
      return {
        ok: true,
        entries: result.value?.workspaceListing?.entries ?? [],
        truncated: result.value?.workspaceListing?.truncated ?? false,
      };
    });
  }, [client]);

  const activePort = pathSearchPort ?? defaultPort;

  // `@` workspace files/folders async search state (debounced + cancellable).
  const [pathEntries, setPathEntries] = useState<ReadonlyArray<WorkspacePathEntry>>([]);
  const [pathLoading, setPathLoading] = useState(false);

  const isPathTrigger = trigger?.kind === "path";
  const pathQuery = isPathTrigger ? trigger.query : "";

  useEffect(() => {
    if (!isPathTrigger || !cwd || !activePort) {
      setPathEntries([]);
      setPathLoading(false);
      return;
    }

    const controller = new AbortController();
    const hasWarmCache = workspaceIndexCache.has(cwd);
    const delayMs = hasWarmCache ? 0 : 80;
    setPathLoading(true);

    const timer = setTimeout(() => {
      void activePort
        .search({ cwd, query: pathQuery, signal: controller.signal })
        .then((res) => {
          if (controller.signal.aborted) return;
          setPathEntries(res.entries);
          setPathLoading(false);
        })
        .catch(() => {
          if (controller.signal.aborted) return;
          setPathEntries([]);
          setPathLoading(false);
        });
    }, delayMs);

    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [isPathTrigger, cwd, pathQuery, activePort]);

  // `$` live GlobalSkills inventory fetched from client.rescanGlobalSkills() with per-client cache.
  const [globalSkills, setGlobalSkills] = useState<ReadonlyArray<GlobalSkillEntry>>(
    () => globalSkillsOverride ?? (client ? globalSkillsCache.get(client)?.skills ?? [] : []),
  );
  const [skillsLoading, setSkillsLoading] = useState(false);
  const skillsReqRef = useRef(0);

  const needsSkills =
    trigger?.kind === "skill" || (trigger?.kind === "slash-command" && showSkillsInSlashMenu);

  useEffect(() => {
    if (globalSkillsOverride !== undefined && globalSkillsOverride !== null) {
      setGlobalSkills(globalSkillsOverride);
      setSkillsLoading(false);
      return;
    }
    if (!needsSkills || !client) {
      setSkillsLoading(false);
      return;
    }
    const cached = globalSkillsCache.get(client);
    if (cached && Date.now() - cached.fetchedAt < WORKSPACE_CACHE_TTL_MS) {
      setGlobalSkills(cached.skills);
      setSkillsLoading(false);
      return;
    }

    const reqId = ++skillsReqRef.current;
    setSkillsLoading(true);
    void client
      .rescanGlobalSkills()
      .then((res) => {
        if (reqId !== skillsReqRef.current) return;
        // Only cache and publish global skills on a successful rescan; never poison cache on failure/disconnect.
        if (res.ok) {
          const list = res.value?.globalSkills?.skills ?? [];
          globalSkillsCache.set(client, { skills: list, fetchedAt: Date.now() });
          setGlobalSkills(list);
        }
        setSkillsLoading(false);
      })
      .catch(() => {
        if (reqId !== skillsReqRef.current) return;
        setSkillsLoading(false);
      });
  }, [needsSkills, client, globalSkillsOverride]);

  const disabledGlobalSkills =
    disabledGlobalSkillsOverride ?? liveSettings?.disabledGlobalSkills ?? [];
  const disabledBuiltInSkills =
    disabledBuiltInSkillsOverride ?? liveSettings?.disabledBuiltInSkills ?? [];

  const items = useMemo<ReadonlyArray<ComposerTriggerItem>>(() => {
    if (!trigger) return [];
    switch (trigger.kind) {
      case "path": {
        const fileItems: Array<Extract<ComposerTriggerItem, { kind: "path" }>> = pathEntries.map(
          (entry) => ({
            id: `path:${entry.path}`,
            kind: "path",
            category: "Files & folders",
            path: entry.path,
            pathKind: entry.kind,
            label: basenameForChipPath(entry.path),
            description: entry.path,
          }),
        );
        const tabItems = buildBrowserTabMentionItems(browserTabs, trigger.query);
        const threadItems = buildThreadMentionItems(cards, threadId, trigger.query);
        const modelItems = buildModelMentionItems(providers, trigger.query);
        return [...fileItems, ...tabItems, ...threadItems, ...modelItems];
      }
      case "skill":
        return buildSkillTriggerItems({
          globalSkills: globalSkillsOverride ?? globalSkills,
          disabledGlobalSkills,
          disabledBuiltInSkills,
          query: trigger.query,
        });
      case "slash-command":
        return buildSlashMenuItems({
          query: trigger.query,
          sideChatAvailable,
          canFork,
          showSkillsInSlashMenu,
          globalSkills: globalSkillsOverride ?? globalSkills,
          disabledGlobalSkills,
          disabledBuiltInSkills,
        });
      case "pull-request":
        return buildPullRequestItems(pullRequests, trigger.query);
    }
  }, [
    trigger,
    pathEntries,
    browserTabs,
    cards,
    threadId,
    providers,
    globalSkillsOverride,
    globalSkills,
    disabledGlobalSkills,
    disabledBuiltInSkills,
    sideChatAvailable,
    canFork,
    showSkillsInSlashMenu,
    pullRequests,
  ]);

  const isLoading =
    (trigger?.kind === "path" && pathLoading) ||
    (needsSkills && skillsLoading);

  const emptyMessage = defaultEmptyMessage(
    trigger?.kind ?? null,
    trigger?.query ?? "",
    pullRequests !== undefined && pullRequests !== null,
    showSkillsInSlashMenu,
  );

  return { items, isLoading, emptyMessage };
}

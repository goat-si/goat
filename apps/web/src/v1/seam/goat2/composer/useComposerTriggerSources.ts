// Live & client-local data sources for GOAT 2 composer triggers (@ / # / $ / /, W5-S2 + Web-S1/S2/S3).
// - @ Files & folders: pluggable WorkspacePathSearchPort with bounded per-cwd cached BFS + multi-token NFKD ranking
// - @ Open browser tabs: client-local useGoat2BrowserTabsStore for the active thread key
// - @ Threads: client-local HostClient cards (excluding active thread, bots, archived, side chats)
// - @ Models: live provider entries (enabled && probe.status !== "disabled" && !m.isLegacy, >= 2 query chars)
// - $ Skills & / Slash commands: shared reactive globalSkillsFeed + composerSkillSlashSources.ts
// - # Pull requests: pluggable source slot with honest empty state until P3-G WS frames land
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type {
  GlobalSkillEntry,
  ServerProviderEntry,
  ServerProviderModel,
  ThreadCard,
  WorkspaceEntry,
} from "@goat2/contracts-rs";
import { scopedThreadKey } from "@goat/client-runtime/environment";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { resolveModelShortName } from "../../../packages/client-runtime/src/modelShortName.ts";
import type { ProviderSkillSourceKind } from "../../../packages/client-runtime/src/providerSkills.ts";
import type {
  ServerProviderSkill,
  ServerProviderSlashCommand,
} from "../../../packages/contracts/src/server.ts";
import { useGoat2BrowserTabsStore, type Goat2BrowserTab } from "../../previewStateStore.ts";
import { useClientSettings } from "../../hooks/useSettings.ts";
import {
  __resetGlobalSkillsFeedForTests,
  ensureGlobalSkillsLoaded,
  syncGlobalSkillsSettingsFromHost,
  useGlobalSkillsFeed,
} from "../globalSkillsFeed.ts";
import {
  __resetComposerSkillCatalogFeedForTests,
  COMPOSER_SKILL_CATALOG_TTL_MS,
  ensureComposerSkillCatalogLoaded,
  useComposerSkillCatalogFeed,
} from "../composerSkillCatalogFeed.ts";
import {
  __resetComputerUseTargetsFeedForTests,
  COMPUTER_USE_TARGETS_TTL_MS,
  ensureComputerUseTargetsLoaded,
  useComputerUseTargetsFeed,
} from "../computerUseTargetsFeed.ts";
import type {
  ComposerSkillEntry,
  ComputerUseTargets,
} from "../../../../composer/composerCatalogTypes.ts";
import {
  parseMentionQuery,
  shouldFetchComputerUseTargets,
} from "../../../../composer/mentionSections.ts";
import {
  __resetMentionUsageStoreForTests,
  getAllMentionUsage,
  getMentionUsage,
  subscribeMentionUsageStore,
} from "../../../../composer/mentionUsageStore.ts";
import { useHostSettingsFeed } from "../hostSettingsFeed.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import { basenameForChipPath } from "./composerChipNodes.tsx";
import {
  buildUnifiedAtMentionItems,
  type UnifiedMentionItem,
} from "./composerUnifiedMentions.ts";
import {
  buildProviderSlashCommandItems,
  buildSkillTriggerItems,
  buildSlashCommandItems,
  buildSlashMenuItems,
  isTriggerAtPromptStart,
  MESSAGE_INVOCABLE_BUILTIN_SKILLS,
  type BuildSkillTriggerItemsInput,
  type ComposerProviderSlashCommandTriggerItem,
  type ComposerSkillCategory,
  type ComposerSkillTriggerItem,
  type ComposerSlashCommandName,
  type ComposerSlashCommandTriggerItem,
} from "./composerSkillSlashSources.ts";
import type { ComposerTrigger, ComposerTriggerKind } from "./composerTriggerEngine.ts";
import {
  normalizeTriggerQuery,
  scoreTriggerMatch,
  scoreWeightedFields,
  slashCommandItemsForPromptPosition,
} from "./composerTriggerSearch.ts";

export {
  buildProviderSlashCommandItems,
  buildSkillTriggerItems,
  buildSlashCommandItems,
  buildSlashMenuItems,
  MESSAGE_INVOCABLE_BUILTIN_SKILLS,
  scoreTriggerMatch,
  slashCommandItemsForPromptPosition,
};
export type {
  BuildSkillTriggerItemsInput,
  ComposerSkillCategory,
  ComposerSlashCommandName,
  ProviderSkillSourceKind,
};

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

export type ComposerTriggerItem =
  | UnifiedMentionItem
  | ComposerSlashCommandTriggerItem
  | ComposerProviderSlashCommandTriggerItem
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

export function __resetComposerTriggerCachesForTests(): void {
  workspaceIndexCache.clear();
  __resetGlobalSkillsFeedForTests();
  __resetComposerSkillCatalogFeedForTests();
  __resetComputerUseTargetsFeedForTests();
  __resetMentionUsageStoreForTests();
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

export function rankWorkspaceEntries(
  entries: ReadonlyArray<WorkspacePathEntry>,
  query: string,
  limit = MAX_FILE_RESULTS,
): ReadonlyArray<WorkspacePathEntry> {
  const q = normalizeTriggerQuery(query);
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
    const score = scoreWeightedFields(q, [
      {
        value: base,
        exactBase: 0,
        prefixBase: 2,
        boundaryBase: 4,
        includesBase: 6,
        fuzzyBase: 100,
        boundaryMarkers: ["-", "_", ".", "/"],
      },
      {
        value: entry.path,
        exactBase: 1,
        prefixBase: 3,
        boundaryBase: 5,
        includesBase: 7,
        fuzzyBase: 110,
        boundaryMarkers: ["/", "\\", "-", "_", "."],
      },
    ]);
    if (score !== null) {
      scored.push({ entry, score });
    }
  }
  scored.sort((a, b) => a.score - b.score || a.entry.path.localeCompare(b.entry.path));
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
        const current = queue.shift();
        if (!current) break;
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
  const q = normalizeTriggerQuery(query);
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
      const score = scoreWeightedFields(q, [
        {
          value: shortName,
          exactBase: 0,
          prefixBase: 2,
          boundaryBase: 4,
          includesBase: 6,
          fuzzyBase: 100,
          boundaryMarkers: [" ", "-", "_", ".", "/"],
        },
        {
          value: model.name,
          exactBase: 1,
          prefixBase: 3,
          boundaryBase: 5,
          includesBase: 7,
          fuzzyBase: 105,
          boundaryMarkers: [" ", "-", "_", ".", "/"],
        },
        {
          value: model.slug,
          exactBase: 2,
          prefixBase: 4,
          boundaryBase: 6,
          includesBase: 8,
          fuzzyBase: 110,
          boundaryMarkers: ["-", "_", ".", "/"],
        },
        {
          value: providerLabel,
          exactBase: 20,
          prefixBase: 22,
          boundaryBase: 24,
          includesBase: 26,
        },
        ...(model.subProvider
          ? [
              {
                value: model.subProvider,
                exactBase: 24,
                prefixBase: 26,
                boundaryBase: 28,
                includesBase: 30,
              },
            ]
          : []),
      ]);
      if (score === null) continue;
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

  matches.sort((a, b) => a.score - b.score || a.item.label.localeCompare(b.item.label));
  return matches.slice(0, MAX_MODEL_RESULTS).map((m) => m.item);
}

/** Filters and formats `@` thread mention suggestions from client-local cards. */
export function buildThreadMentionItems(
  cards: Readonly<Record<string, ThreadCard>> | null | undefined,
  activeThreadId: string | null,
  query: string,
): ReadonlyArray<Extract<ComposerTriggerItem, { kind: "thread" }>> {
  if (!cards) return [];
  const q = normalizeTriggerQuery(query);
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
    const score = scoreWeightedFields(q, [
      {
        value: title,
        exactBase: 0,
        prefixBase: 2,
        boundaryBase: 4,
        includesBase: 6,
        fuzzyBase: 100,
        boundaryMarkers: [" ", "-", "_", "/", ":"],
      },
      ...(cwdBase
        ? [
            {
              value: cwdBase,
              exactBase: 20,
              prefixBase: 22,
              boundaryBase: 24,
              includesBase: 26,
              boundaryMarkers: ["-", "_", ".", "/"],
            },
          ]
        : []),
      {
        value: card.id,
        exactBase: 30,
        prefixBase: 32,
        includesBase: 36,
      },
    ]);
    if (score === null) continue;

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
    if (q.length > 0 && a.score !== b.score) return a.score - b.score;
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
  const q = normalizeTriggerQuery(query);
  const matches: Array<{
    item: Extract<ComposerTriggerItem, { kind: "tab" }>;
    score: number;
  }> = [];

  for (const tab of Object.values(tabs)) {
    const url = tab.url?.trim();
    if (!url) continue;
    const title = tab.title?.trim() || url;
    const score = scoreWeightedFields(q, [
      {
        value: title,
        exactBase: 0,
        prefixBase: 2,
        boundaryBase: 4,
        includesBase: 6,
        fuzzyBase: 100,
        boundaryMarkers: [" ", "-", "_", "/", ":"],
      },
      {
        value: url,
        exactBase: 20,
        prefixBase: 22,
        boundaryBase: 24,
        includesBase: 26,
        fuzzyBase: 110,
        boundaryMarkers: ["/", ".", "-", "_", "?", "&", "="],
      },
    ]);
    if (score === null) continue;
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

  matches.sort((a, b) => a.score - b.score || a.item.label.localeCompare(b.item.label));
  return matches.slice(0, MAX_TAB_RESULTS).map((m) => m.item);
}

/** Builds `#` pull request suggestions when a pluggable source is supplied. */
export function buildPullRequestItems(
  pullRequests: ReadonlyArray<ComposerPullRequestSuggestion> | null | undefined,
  query: string,
): ReadonlyArray<Extract<ComposerTriggerItem, { kind: "pull-request" }>> {
  if (!pullRequests || pullRequests.length === 0) return [];
  const q = normalizeTriggerQuery(query);
  const scored: Array<{
    item: Extract<ComposerTriggerItem, { kind: "pull-request" }>;
    score: number;
  }> = [];
  for (const pr of pullRequests) {
    const score = scoreWeightedFields(q, [
      {
        value: String(pr.number),
        exactBase: 0,
        prefixBase: 2,
        includesBase: 6,
      },
      {
        value: pr.title,
        exactBase: 10,
        prefixBase: 12,
        boundaryBase: 14,
        includesBase: 16,
        fuzzyBase: 100,
        boundaryMarkers: [" ", "-", "_", "/", ":"],
      },
    ]);
    if (score === null) continue;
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
  scored.sort((a, b) => a.score - b.score || b.item.number - a.item.number);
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
  /** Optional interaction-mode toggle flag; enables `/plan` & `/default` only when wired by the caller. */
  readonly planModeUiEnabled?: boolean | undefined;
  /** Optional active provider driver for `BUILTIN_SKILL_PROVIDER_DRIVERS` gating (Web-S2). */
  readonly providerDriver?: string | null | undefined;
  /** Optional provider-discovered skills (Web-S2, forward-compatible before Lane C/E wires `ProviderProbeResult.skills`). */
  readonly providerSkills?: ReadonlyArray<ServerProviderSkill> | null | undefined;
  /** Optional provider-discovered slash commands (Web-S2, deduplicated against visible skills & gated to rangeStart === 0). */
  readonly providerSlashCommands?: ReadonlyArray<ServerProviderSlashCommand> | null | undefined;
  /** Optional host-advertised delivered built-in skills (Web-S2). */
  readonly deliveredBuiltInSkills?: ReadonlyArray<string> | null | undefined;
  /** Optional pluggable workspace path search port (defaults to bounded BFS over client.workspaceListEntries). */
  readonly pathSearchPort?: WorkspacePathSearchPort | undefined;
  /** Optional pluggable pull request suggestions slot (ready for P3-G WS frames). */
  readonly pullRequests?: ReadonlyArray<ComposerPullRequestSuggestion> | null | undefined;
  /** Optional overrides for deterministic unit/component tests. */
  readonly cardsOverride?: Readonly<Record<string, ThreadCard>> | null | undefined;
  readonly globalSkillsOverride?: ReadonlyArray<GlobalSkillEntry> | null | undefined;
  readonly composerSkillsOverride?: ReadonlyArray<ComposerSkillEntry> | null | undefined;
  readonly computerUseTargetsOverride?: ComputerUseTargets | null | undefined;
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
      return query.trim()
        ? `No files, tabs, threads, or models matching "@${query.trim()}"`
        : "Type to search files, tabs, threads, or models";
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
    planModeUiEnabled = false,
    providerDriver,
    providerSkills,
    providerSlashCommands,
    deliveredBuiltInSkills,
    pathSearchPort,
    pullRequests,
    cardsOverride,
    globalSkillsOverride,
    composerSkillsOverride,
    computerUseTargetsOverride,
    disabledGlobalSkillsOverride,
    disabledBuiltInSkillsOverride,
    showSkillsInSlashMenuOverride,
  } = input;

  const client = useOptionalHostClient();
  const cards = useOptionalHostCards(cardsOverride);
  const { liveSettings } = useHostSettingsFeed({
    onLiveFrame: (next, activeClient) => {
      syncGlobalSkillsSettingsFromHost(activeClient, next);
    },
  });
  const globalSkillsFeed = useGlobalSkillsFeed(client);
  const composerSkillsFeed = useComposerSkillCatalogFeed(client, cwd);
  const computerUseFeed = useComputerUseTargetsFeed(client, threadId);
  const mentionUsageSnapshot = useSyncExternalStore(
    subscribeMentionUsageStore,
    getAllMentionUsage,
    getAllMentionUsage,
  );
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
  const parsedAtQuery = isPathTrigger ? parseMentionQuery(trigger.query) : null;
  const shouldSearchFiles =
    isPathTrigger &&
    (parsedAtQuery?.prefix === null || parsedAtQuery?.prefix === "file");
  const pathQuery = shouldSearchFiles ? (parsedAtQuery?.query ?? "") : "";

  useEffect(() => {
    if (!shouldSearchFiles || !cwd || !activePort) {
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
  }, [shouldSearchFiles, cwd, pathQuery, activePort]);

  const needsSkills =
    trigger?.kind === "skill" ||
    trigger?.kind === "path" ||
    (trigger?.kind === "slash-command" && showSkillsInSlashMenu);
  const needsComputerUseTargets =
    isPathTrigger && shouldFetchComputerUseTargets(trigger.query);

  // Lazy-refresh skill catalogs (30s TTL) and CUA targets (5s TTL, NEVER on bare `@`).
  useEffect(() => {
    if (!client) return;
    if (needsSkills && globalSkillsOverride === undefined && composerSkillsOverride === undefined) {
      void ensureComposerSkillCatalogLoaded(client, cwd, {
        threadId,
        maxAgeMs: COMPOSER_SKILL_CATALOG_TTL_MS,
      });
      void ensureGlobalSkillsLoaded(client, { maxAgeMs: WORKSPACE_CACHE_TTL_MS });
    }
    if (needsComputerUseTargets && computerUseTargetsOverride === undefined) {
      void ensureComputerUseTargetsLoaded(client, threadId, {
        maxAgeMs: COMPUTER_USE_TARGETS_TTL_MS,
      });
    }
  }, [
    needsSkills,
    needsComputerUseTargets,
    client,
    cwd,
    threadId,
    globalSkillsOverride,
    composerSkillsOverride,
    computerUseTargetsOverride,
  ]);

  const effectiveCatalogSkills =
    composerSkillsOverride !== undefined
      ? composerSkillsOverride
      : globalSkillsOverride !== undefined
        ? null
        : composerSkillsFeed.supported && composerSkillsFeed.skills.length > 0
          ? composerSkillsFeed.skills
          : null;

  const effectiveComputerUseTargets =
    computerUseTargetsOverride !== undefined
      ? computerUseTargetsOverride
      : needsComputerUseTargets
        ? computerUseFeed.targets
        : null;

  const effectiveGlobalSkills = globalSkillsOverride ?? globalSkillsFeed.skills;
  const disabledGlobalSkills =
    disabledGlobalSkillsOverride ??
    globalSkillsFeed.disabledGlobalSkillsPatch ??
    liveSettings?.disabledGlobalSkills ??
    [];
  const disabledBuiltInSkills =
    disabledBuiltInSkillsOverride ??
    globalSkillsFeed.disabledBuiltInSkillsPatch ??
    liveSettings?.disabledBuiltInSkills ??
    [];

  const items = useMemo<ReadonlyArray<ComposerTriggerItem>>(() => {
    if (!trigger) return [];
    const usageLookup = (id: string) => mentionUsageSnapshot[id] ?? getMentionUsage(id);
    switch (trigger.kind) {
      case "path":
        return buildUnifiedAtMentionItems({
          rawQuery: trigger.query,
          cwd,
          threadId,
          pathEntries,
          browserTabs,
          cards,
          providers,
          catalogSkills: effectiveCatalogSkills,
          globalSkills: effectiveGlobalSkills,
          disabledGlobalSkills,
          disabledBuiltInSkills,
          providerDriver,
          providerSkills,
          deliveredBuiltInSkills,
          computerUseTargets: effectiveComputerUseTargets,
          getUsage: usageLookup,
        });
      case "skill":
        return buildSkillTriggerItems({
          catalogSkills: effectiveCatalogSkills,
          getUsage: usageLookup,
          globalSkills: effectiveGlobalSkills,
          disabledGlobalSkills,
          disabledBuiltInSkills,
          providerDriver,
          providerSkills,
          deliveredBuiltInSkills,
          query: trigger.query,
        });
      case "slash-command":
        return buildSlashMenuItems({
          query: trigger.query,
          rangeStart: trigger.rangeStart,
          isAtPromptStart: isTriggerAtPromptStart(trigger),
          sideChatAvailable,
          canFork,
          planModeUiEnabled,
          showSkillsInSlashMenu,
          catalogSkills: effectiveCatalogSkills,
          getUsage: usageLookup,
          globalSkills: effectiveGlobalSkills,
          disabledGlobalSkills,
          disabledBuiltInSkills,
          providerDriver,
          providerSkills,
          providerSlashCommands,
          deliveredBuiltInSkills,
        });
      case "pull-request":
        return buildPullRequestItems(pullRequests, trigger.query);
    }
  }, [
    trigger,
    cwd,
    pathEntries,
    browserTabs,
    cards,
    threadId,
    providers,
    effectiveCatalogSkills,
    effectiveComputerUseTargets,
    effectiveGlobalSkills,
    disabledGlobalSkills,
    disabledBuiltInSkills,
    providerDriver,
    providerSkills,
    providerSlashCommands,
    deliveredBuiltInSkills,
    sideChatAvailable,
    canFork,
    planModeUiEnabled,
    showSkillsInSlashMenu,
    pullRequests,
    mentionUsageSnapshot,
  ]);

  const skillsLoading =
    composerSkillsOverride !== undefined || globalSkillsOverride !== undefined
      ? false
      : composerSkillsFeed.loading || globalSkillsFeed.loading;
  const cuaLoading =
    computerUseTargetsOverride !== undefined
      ? false
      : needsComputerUseTargets && computerUseFeed.loading;

  const isLoading =
    (shouldSearchFiles && pathLoading) || (needsSkills && skillsLoading) || cuaLoading;

  const emptyMessage = defaultEmptyMessage(
    trigger?.kind ?? null,
    trigger?.query ?? "",
    pullRequests !== undefined && pullRequests !== null,
    showSkillsInSlashMenu,
  );

  return { items, isLoading, emptyMessage };
}

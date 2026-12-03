import { findThreadCard } from "../../../../host/threadIdentity";
import { remoteSurfaceMessage, useRemoteThreadMachine } from "../remote/RemoteSurfaceNotice";
import { useNewThreadDraft } from "../newThreadDraft";
// Live & client-local data sources for GOAT 2 composer triggers (@ / # / $ / /, W5-S2 + Web-S1/S2/S3 + U-23a).
// - @ Files & folders: pluggable WorkspacePathSearchPort backed by host `workspace_search_entries` RPC
// - @ Open browser tabs: client-local useGoat2BrowserTabsStore for the active thread key
// - @ Threads: loaded cards plus host title search for older threads
// - @ Models: live provider entries (enabled && probe.status !== "disabled" && !m.isLegacy, >= 2 query chars)
// - $ Skills & / Slash commands: shared reactive globalSkillsFeed + composerSkillSlashSources.ts
// - # Pull requests: pluggable source slot with honest empty state until P3-G WS frames land
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { effectiveThreadCwd } from "../../../../host/threadCwd.ts";
import type {
  GlobalSkillEntry,
  ProjectSearchEntriesInput,
  ServerProviderEntry,
  ServerProviderModel,
  ThreadCard,
} from "@goat2/contracts-rs";
import { scopedThreadKey } from "@goat/client-runtime/environment";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { threadKeyParts } from "../../../../host/threadIdentity.ts";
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
  SkillSourceKind,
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
import { resolveHostThreadSearcher, usePaletteRemoteThreadSearch } from "../palette/search.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import { useComposerPullRequestSource, type ComposerPullRequestPort, type ComposerPullRequestSuggestion } from "./useComposerPullRequestSource.ts";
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
  type ComposerSkillHarnessGroupItem,
  type ComposerSkillTriggerItem,
  type ComposerSlashCommandName,
  type ComposerSlashCommandTriggerItem,
} from "./composerSkillSlashSources.ts";
import type { ComposerTrigger, ComposerTriggerKind } from "./composerTriggerEngine.ts";
import { normalizeTriggerQuery, scoreTriggerMatch, scoreWeightedFields, slashCommandItemsForPromptPosition } from "./composerTriggerSearch.ts";

export { buildProviderSlashCommandItems, buildSkillTriggerItems, buildSlashCommandItems, buildSlashMenuItems, MESSAGE_INVOCABLE_BUILTIN_SKILLS, scoreTriggerMatch, slashCommandItemsForPromptPosition };
export type { BuildSkillTriggerItemsInput, ComposerSkillCategory, ComposerSkillHarnessGroupItem, ComposerSlashCommandName, ProviderSkillSourceKind };

export interface WorkspacePathEntry {
  readonly path: string;
  readonly kind: "file" | "directory";
}

export interface WorkspacePathSearchResult {
  readonly entries: ReadonlyArray<WorkspacePathEntry>;
  readonly truncated: boolean;
}

/** Pluggable workspace path search port (defaults to host `workspace_search_entries` RPC). */
export interface WorkspacePathSearchPort {
  search(input: {
    readonly cwd: string;
    readonly query: string;
    readonly signal?: AbortSignal;
  }): Promise<WorkspacePathSearchResult>;
}

export type { ComposerPullRequestPort, ComposerPullRequestSuggestion } from "./useComposerPullRequestSource.ts";

export type ComposerTriggerItem =
  | UnifiedMentionItem
  | ComposerSkillHarnessGroupItem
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

export const HOST_WORKSPACE_SEARCH_LIMIT = 50;
export const HOST_WORKSPACE_SEARCH_CACHE_TTL_MS = 2_000;
export const HOST_WORKSPACE_SEARCH_MAX_QUERY_CHARS = 256;
export function normalizePathSearchQuery(query: string): string {
  return query.trim().slice(0, HOST_WORKSPACE_SEARCH_MAX_QUERY_CHARS);
}
export const WORKSPACE_CACHE_TTL_MS = 30_000;
export const MIN_MODEL_MENTION_QUERY_LENGTH = 2;

const HOST_WORKSPACE_SEARCH_DEFAULT_MAX_CACHE_ENTRIES = 64;
const MAX_FILE_RESULTS = 20;
const MAX_TAB_RESULTS = 6;
const MAX_THREAD_RESULTS = 6;
const MAX_MODEL_RESULTS = 8;

export const PULL_REQUESTS_UNCONNECTED_MESSAGE =
  "Pull request search is unavailable.";

interface CachedHostWorkspaceSearch {
  readonly entries: ReadonlyArray<WorkspacePathEntry>;
  readonly truncated: boolean;
  readonly fetchedAt: number;
}

const hostWorkspaceSearchCache = new Map<string, CachedHostWorkspaceSearch>();

function hostSearchCacheKey(cwd: string, trimmedQuery: string): string {
  return `${cwd}\0${trimmedQuery}`;
}

export function __resetComposerTriggerCachesForTests(): void {
  hostWorkspaceSearchCache.clear();
  __resetGlobalSkillsFeedForTests();
  __resetComposerSkillCatalogFeedForTests();
  __resetComputerUseTargetsFeedForTests();
  __resetMentionUsageStoreForTests();
}

export type WorkspaceSearchEntriesFn = (
  input: ProjectSearchEntriesInput,
) => Promise<{
  readonly ok: boolean;
  readonly value?: {
    readonly workspaceSearchEntries?: {
      readonly entries: ReadonlyArray<{
        readonly path: string;
        readonly kind: string;
        readonly ignored?: boolean;
      }>;
      readonly truncated?: boolean;
    };
  };
}>;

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
 * Host-backed workspace path search port over `client.workspaceSearchEntries(input)`.
 * Normalizes and clamps queries to 256 chars, caches successful `(cwd, query)` results in a
 * bounded short-TTL LRU map, and never caches failed, missing-payload, thrown, or aborted calls.
 */
export function createHostWorkspacePathSearchPort(
  searchEntries: WorkspaceSearchEntriesFn,
  options?: {
    readonly limit?: number;
    readonly cacheTtlMs?: number;
    readonly maxCacheEntries?: number;
    readonly now?: () => number;
  },
): WorkspacePathSearchPort {
  const limit = Math.max(1, options?.limit ?? HOST_WORKSPACE_SEARCH_LIMIT);
  const cacheTtlMs = Math.max(0, options?.cacheTtlMs ?? HOST_WORKSPACE_SEARCH_CACHE_TTL_MS);
  const maxCacheEntries = Math.max(
    1,
    options?.maxCacheEntries ?? HOST_WORKSPACE_SEARCH_DEFAULT_MAX_CACHE_ENTRIES,
  );
  const now = options?.now ?? (() => Date.now());

  return {
    async search({ cwd, query, signal }): Promise<WorkspacePathSearchResult> {
      if (!cwd) return { entries: [], truncated: false };
      if (signal?.aborted) {
        throw new DOMException("Aborted", "AbortError");
      }

      const trimmedQuery = query.trim().slice(0, HOST_WORKSPACE_SEARCH_MAX_QUERY_CHARS);
      const cacheKey = hostSearchCacheKey(cwd, trimmedQuery);
      const cached = hostWorkspaceSearchCache.get(cacheKey);
      if (cached && now() - cached.fetchedAt < cacheTtlMs) {
        return {
          entries: cached.entries,
          truncated: cached.truncated,
        };
      }

      let res: Awaited<ReturnType<WorkspaceSearchEntriesFn>>;
      try {
        res = await searchEntries({ cwd, query: trimmedQuery, limit });
      } catch {
        if (signal?.aborted) {
          throw new DOMException("Aborted", "AbortError");
        }
        return { entries: [], truncated: false };
      }

      if (signal?.aborted) {
        throw new DOMException("Aborted", "AbortError");
      }

      const payload = res.ok ? res.value?.workspaceSearchEntries : undefined;
      if (!payload || !Array.isArray(payload.entries)) {
        return { entries: [], truncated: false };
      }

      const entries: WorkspacePathEntry[] = [];
      const seenPaths = new Set<string>();
      for (const entry of payload.entries) {
        if (entry.ignored) continue;
        const cleanPath = entry.path.replace(/^\/+/, "").replace(/\/+$/, "");
        if (!cleanPath || seenPaths.has(cleanPath)) continue;
        seenPaths.add(cleanPath);
        entries.push({
          path: cleanPath,
          kind: entry.kind === "directory" ? "directory" : "file",
        });
      }

      const truncated = Boolean(payload.truncated);
      if (cacheTtlMs > 0) {
        if (hostWorkspaceSearchCache.has(cacheKey)) {
          hostWorkspaceSearchCache.delete(cacheKey);
        }
        hostWorkspaceSearchCache.set(cacheKey, {
          entries,
          truncated,
          fetchedAt: now(),
        });
        while (hostWorkspaceSearchCache.size > maxCacheEntries) {
          const oldestKey = hostWorkspaceSearchCache.keys().next().value;
          if (oldestKey === undefined) break;
          hostWorkspaceSearchCache.delete(oldestKey);
        }
      }

      return { entries, truncated };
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

  const activeParts = activeThreadId ? threadKeyParts(activeThreadId) : null;
  const activeRawId = activeParts?.threadId ?? activeThreadId;
  const activeHost =
    activeParts?.nodeId ?? (activeThreadId ? cards[activeThreadId]?.machine?.nodeId : undefined);
  for (const card of Object.values(cards)) {
    if (card.id === activeRawId && card.machine?.nodeId === activeHost) continue;
    if (card.kind === "bot" || card.kind === "worker" || card.parent != null) continue;
    if (card.archivedAt) continue;
    if (card.sideChatOf) continue;

    const title = card.title?.trim() || card.id;
    const cardCwd = effectiveThreadCwd(card);
    const cwdBase = cardCwd ? basenameForChipPath(cardCwd) : "";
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
        id: card.machine ? `thread:${card.machine.nodeId}:${card.id}` : `thread:${card.id}`,
        kind: "thread",
        category: "Threads",
        threadId: card.id,
        ...(card.machine ? { host: card.machine.nodeId, machine: card.machine } : {}),
        title,
        label: title,
        description: card.machine ? `Thread · ${card.machine.name.trim() || card.machine.nodeId}` : cwdBase || "Thread",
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
const GET_EMPTY_CARDS = () => EMPTY_CARDS;

/** Subscribes to HostClient cards ONLY while an `@` mention trigger is open and no override is supplied.
 * When idle (trigger closed), stays unsubscribed so 60fps streaming deltas and card updates never wake the composer. */
function useOptionalHostCards(
  override: Readonly<Record<string, ThreadCard>> | null | undefined,
  enabled: boolean,
): Readonly<Record<string, ThreadCard>> {
  const client = useOptionalHostClient();
  const shouldSubscribe =
    enabled &&
    !override &&
    client !== null &&
    typeof client.subscribe === "function" &&
    typeof client.getSnapshot === "function";
  const subscribe = shouldSubscribe ? client.subscribe : NOOP_SUBSCRIBE;
  const getSnapshot = () =>
    shouldSubscribe ? (client.getSnapshot()?.state?.cards ?? EMPTY_CARDS) : EMPTY_CARDS;
  const live = useSyncExternalStore(subscribe, getSnapshot, GET_EMPTY_CARDS);
  return override ?? live;
}

export interface UseComposerTriggerSourcesInput {
  readonly trigger: ComposerTrigger | null;
  readonly cwd: string | null;
  readonly pullRequestCwd?: string | null | undefined;
  readonly threadId: string | null;
  readonly providers?: ReadonlyArray<ServerProviderEntry> | null | undefined;
  readonly sideChatAvailable: boolean;
  readonly canFork: boolean;
  readonly interactionModeEnabled?: boolean | undefined;
  /** Optional active provider driver for `BUILTIN_SKILL_PROVIDER_DRIVERS` gating (Web-S2). */
  readonly providerDriver?: string | null | undefined;
  /** Optional provider-discovered skills (Web-S2, forward-compatible before Lane C/E wires `ProviderProbeResult.skills`). */
  readonly providerSkills?: ReadonlyArray<ServerProviderSkill> | null | undefined;
  /** Optional provider-discovered slash commands (Web-S2, deduplicated against visible skills & gated to rangeStart === 0). */
  readonly providerSlashCommands?: ReadonlyArray<ServerProviderSlashCommand> | null | undefined;
  readonly compactSlashCommandAvailable?: boolean | undefined;
  /** Optional host-advertised delivered built-in skills (Web-S2). */
  readonly deliveredBuiltInSkills?: ReadonlyArray<string> | null | undefined;
  /** Optional pluggable workspace path search port (defaults to host `workspace_search_entries` RPC). */
  readonly pathSearchPort?: WorkspacePathSearchPort | undefined;
  /** Optional pluggable pull request suggestions slot (ready for P3-G WS frames). */
  readonly pullRequests?: ReadonlyArray<ComposerPullRequestSuggestion> | null | undefined;
  readonly pullRequestPort?: ComposerPullRequestPort | undefined;
  /** Optional overrides for deterministic unit/component tests. */
  readonly cardsOverride?: Readonly<Record<string, ThreadCard>> | null | undefined;
  readonly globalSkillsOverride?: ReadonlyArray<GlobalSkillEntry> | null | undefined;
  readonly composerSkillsOverride?: ReadonlyArray<ComposerSkillEntry> | null | undefined;
  readonly computerUseTargetsOverride?: ComputerUseTargets | null | undefined;
  readonly disabledGlobalSkillsOverride?: ReadonlyArray<string> | undefined;
  readonly disabledBuiltInSkillsOverride?: ReadonlyArray<string> | undefined;
  readonly showSkillsInSlashMenuOverride?: boolean | undefined;
  readonly expandedOtherHarnesses?: ReadonlySet<SkillSourceKind> | undefined;
}

export interface ComposerTriggerSourcesResult {
  readonly items: ReadonlyArray<ComposerTriggerItem>;
  readonly isLoading: boolean;
  readonly emptyMessage: string;
  readonly errorText?: string | undefined;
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
          : "No pull requests found"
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
    pullRequestCwd = cwd,
    threadId,
    providers,
    sideChatAvailable,
    canFork,
    interactionModeEnabled,
    providerDriver,
    providerSkills,
    providerSlashCommands,
    compactSlashCommandAvailable,
    deliveredBuiltInSkills,
    pathSearchPort,
    pullRequests,
    pullRequestPort,
    cardsOverride,
    globalSkillsOverride,
    composerSkillsOverride,
    computerUseTargetsOverride,
    disabledGlobalSkillsOverride,
    disabledBuiltInSkillsOverride,
    showSkillsInSlashMenuOverride,
    expandedOtherHarnesses,
  } = input;

  const client = useOptionalHostClient();
  const { activePrPort, prQuery, currentPr, effectivePullRequests } = useComposerPullRequestSource({ trigger, pullRequestCwd, pullRequests, pullRequestPort });
  const cards = useOptionalHostCards(cardsOverride, trigger?.kind === "path");
  const threadMachine = useRemoteThreadMachine(threadId);
  const draft = useNewThreadDraft();
  const machine = threadMachine ?? (threadId ? findThreadCard(cards, threadId)?.machine : draft.machine) ?? null;
  const localCwd = machine ? null : cwd;
  const { liveSettings } = useHostSettingsFeed({
    onLiveFrame: (next, activeClient) => {
      syncGlobalSkillsSettingsFromHost(activeClient, next);
    },
  });
  const globalSkillsFeed = useGlobalSkillsFeed(client);
  const composerSkillsFeed = useComposerSkillCatalogFeed(client, localCwd);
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

  // Default host-backed search port wired to client.workspaceSearchEntries.
  const defaultPort = useMemo<WorkspacePathSearchPort | null>(() => {
    if (!client || typeof client.workspaceSearchEntries !== "function") return null;
    return createHostWorkspacePathSearchPort((searchInput) =>
      client.workspaceSearchEntries(searchInput, threadId ? { threadId } : undefined),
    );
  }, [client, threadId]);

  const activePort = pathSearchPort ?? defaultPort;

  // `@` workspace files/folders async search state (debounced + cancellable).
  const [pathResult, setPathResult] = useState<{ entries: ReadonlyArray<WorkspacePathEntry>; target: { cwd: string; query: string } | null }>({ entries: [], target: null });
  const [pathLoading, setPathLoading] = useState(false);

  const isPathTrigger = trigger?.kind === "path";
  const parsedAtQuery = isPathTrigger ? parseMentionQuery(trigger.query) : null;
  const threadQuery = parsedAtQuery?.query.trim() ?? "";
  const searcher = useMemo(() => resolveHostThreadSearcher(client), [client]);
  const threadSearch = usePaletteRemoteThreadSearch({
    query: threadQuery,
    // The host title index requires at least two Unicode characters.
    active: isPathTrigger && Array.from(threadQuery).length >= 2 && (parsedAtQuery?.prefix === null || parsedAtQuery?.prefix === "thread"),
    connected: client !== null,
    searcher,
    titlesOnly: true,
    kinds: ["user"],
    excludeSideChats: true,
  });
  const shouldSearchFiles =
    !machine && isPathTrigger &&
    (parsedAtQuery?.prefix === null || parsedAtQuery?.prefix === "file");
  const pathQuery = shouldSearchFiles ? (parsedAtQuery?.query ?? "") : "";

  useEffect(() => {
    if (!shouldSearchFiles || !cwd || !activePort) {
      setPathResult({ entries: [], target: null });
      setPathLoading(false);
      return;
    }

    const controller = new AbortController();
    const normalizedPathQuery = normalizePathSearchQuery(pathQuery);
    const cachedEntry = hostWorkspaceSearchCache.get(hostSearchCacheKey(cwd, normalizedPathQuery));
    const hasWarmCache =
      cachedEntry !== undefined &&
      Date.now() - cachedEntry.fetchedAt < HOST_WORKSPACE_SEARCH_CACHE_TTL_MS;
    const delayMs = hasWarmCache ? 0 : 80;
    setPathLoading(true);

    const timer = setTimeout(() => {
      void activePort
        .search({ cwd, query: pathQuery, signal: controller.signal })
        .then((res) => {
          if (controller.signal.aborted) return;
          setPathResult({ entries: res.entries, target: { cwd, query: normalizedPathQuery } });
          setPathLoading(false);
        })
        .catch(() => {
          if (controller.signal.aborted) return;
          setPathResult({ entries: [], target: null });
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
      // A remote thread's id is not on this host (it refuses it): ask for this machine's catalog without the thread.
      void ensureComposerSkillCatalogLoaded(client, localCwd, {
        threadId: machine ? null : threadId,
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
    localCwd,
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
    if (!trigger || (trigger.kind === "path" && machine)) return [];
    const usageLookup = (id: string) => mentionUsageSnapshot[id] ?? getMentionUsage(id);
    switch (trigger.kind) {
      case "path":
        return buildUnifiedAtMentionItems({
          rawQuery: trigger.query,
          cwd,
          threadId,
          pathEntries: pathResult.entries,
          pathSearchTarget: pathResult.target,
          browserTabs,
          cards,
          searchedThreads: threadSearch.matches,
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
          expandedOtherHarnesses,
          query: trigger.query,
        });
      case "slash-command":
        return buildSlashMenuItems({
          query: trigger.query,
          rangeStart: trigger.rangeStart,
          isAtPromptStart: isTriggerAtPromptStart(trigger),
          sideChatAvailable,
          canFork,
          interactionModeEnabled,
          showSkillsInSlashMenu,
          catalogSkills: effectiveCatalogSkills,
          getUsage: usageLookup,
          globalSkills: effectiveGlobalSkills,
          disabledGlobalSkills,
          disabledBuiltInSkills,
          providerDriver,
          providerSkills,
          providerSlashCommands,
          compactSlashCommandAvailable,
          deliveredBuiltInSkills,
        });
      case "pull-request":
        return buildPullRequestItems(effectivePullRequests, trigger.query);
    }
  }, [
    trigger,
    machine,
    cwd,
    pathResult,
    browserTabs,
    cards,
    threadSearch,
    threadQuery,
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
    compactSlashCommandAvailable,
    deliveredBuiltInSkills,
    sideChatAvailable,
    canFork,
    interactionModeEnabled,
    showSkillsInSlashMenu,
    expandedOtherHarnesses,
    pullRequests,
    effectivePullRequests,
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
    !(machine && isPathTrigger) && ((shouldSearchFiles && pathLoading) || (needsSkills && skillsLoading) || cuaLoading || threadSearch.loading || (prQuery !== null && pullRequests === undefined && currentPr.loading));
  const emptyMessage = machine && isPathTrigger ? remoteSurfaceMessage("File search", machine) : defaultEmptyMessage(
    trigger?.kind ?? null,
    trigger?.query ?? "",
    effectivePullRequests !== null && (pullRequests !== undefined || activePrPort !== null),
    showSkillsInSlashMenu,
  );
  return { items, isLoading, emptyMessage: prQuery !== null && !pullRequestCwd ? "Open a repository to search pull requests." : emptyMessage, errorText: prQuery !== null ? (pullRequests === undefined ? currentPr.error : undefined) : !machine && threadSearch.failed ? "Couldn't search threads." : undefined };
}

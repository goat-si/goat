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
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { effectiveThreadCwd } from "../../../../host/threadCwd.ts";
import { useWebLocale, webT } from "../../../../i18n/index.ts";
import { formatUnavailableSummary } from "../palette/SearchStatusFooter.tsx";
import type {
  GlobalSkillEntry,
  ServerProviderEntry,
  ServerProviderModel,
  ThreadCard,
} from "@goat2/contracts-rs";
import {
  createHostWorkspacePathSearchPort,
  HOST_WORKSPACE_SEARCH_CACHE_TTL_MS,
  HOST_WORKSPACE_SEARCH_LIMIT,
  HOST_WORKSPACE_SEARCH_MAX_QUERY_CHARS,
  hostSearchCacheKey,
  hostWorkspaceSearchCache,
  normalizePathSearchQuery,
  type WorkspacePathEntry,
  type WorkspacePathSearchPort,
  type WorkspacePathSearchResult,
  type WorkspaceSearchEntriesFn,
} from "./composerPathSearchPort.ts";
export {
  createHostWorkspacePathSearchPort,
  HOST_WORKSPACE_SEARCH_CACHE_TTL_MS,
  HOST_WORKSPACE_SEARCH_LIMIT,
  HOST_WORKSPACE_SEARCH_MAX_QUERY_CHARS,
  normalizePathSearchQuery,
  type WorkspacePathEntry,
  type WorkspacePathSearchPort,
  type WorkspacePathSearchResult,
  type WorkspaceSearchEntriesFn,
};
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
  useOwnerSkillsScope,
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
import {
  buildPullRequestItems,
  formatPullRequestEmptyMessage,
  resolvePullRequestSearchScope,
  useComposerPullRequestSource,
  type ComposerPullRequestPort,
  type ComposerPullRequestSuggestion,
  type ComposerPullRequestTriggerItem,
  type PullRequestSearchScope,
} from "./useComposerPullRequestSource.ts";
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
  type ComposerSlashCommandName,
  type ComposerSlashCommandTriggerItem,
} from "./composerSkillSlashSources.ts";
import type { ComposerTrigger, ComposerTriggerKind } from "./composerTriggerEngine.ts";
import { normalizeTriggerQuery, scoreTriggerMatch, scoreWeightedFields, slashCommandItemsForPromptPosition } from "./composerTriggerSearch.ts";

export { buildProviderSlashCommandItems, buildSkillTriggerItems, buildSlashCommandItems, buildSlashMenuItems, MESSAGE_INVOCABLE_BUILTIN_SKILLS, scoreTriggerMatch, slashCommandItemsForPromptPosition };
export type { BuildSkillTriggerItemsInput, ComposerSkillCategory, ComposerSkillHarnessGroupItem, ComposerSlashCommandName, ProviderSkillSourceKind };

export { buildPullRequestItems } from "./useComposerPullRequestSource.ts";
export type {
  ComposerPullRequestPort,
  ComposerPullRequestSuggestion,
  PullRequestSearchScope,
} from "./useComposerPullRequestSource.ts";

export type ComposerTriggerItem =
  | UnifiedMentionItem
  | ComposerSkillHarnessGroupItem
  | ComposerSlashCommandTriggerItem
  | ComposerProviderSlashCommandTriggerItem
  | ComposerPullRequestTriggerItem;

export const WORKSPACE_CACHE_TTL_MS = 30_000;
export const MIN_MODEL_MENTION_QUERY_LENGTH = 2;

const MAX_FILE_RESULTS = 20;
const MAX_TAB_RESULTS = 6;
const MAX_THREAD_RESULTS = 6;
const MAX_MODEL_RESULTS = 8;

export const PULL_REQUESTS_UNCONNECTED_MESSAGE =
  "Pull request search isn't available for this repository.";

export function __resetComposerTriggerCachesForTests(): void {
  hostWorkspaceSearchCache.clear();
  __resetGlobalSkillsFeedForTests();
  __resetComposerSkillCatalogFeedForTests();
  __resetComputerUseTargetsFeedForTests();
  __resetMentionUsageStoreForTests();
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

const EMPTY_CARDS: Readonly<Record<string, ThreadCard>> = {};
const NO_GLOBAL_SKILLS: ReadonlyArray<GlobalSkillEntry> = [];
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
  readonly remoteThread?: boolean | undefined;
  readonly pullRequestScope?: PullRequestSearchScope | undefined;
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
  readonly itemsStaleForQuery: boolean;
  readonly isLoading: boolean;
  readonly emptyMessage: string;
  readonly errorText?: string | undefined;
  readonly onRetrySearch?: (() => void) | undefined;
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
    remoteThread = false,
    pullRequestScope,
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
  const locale = useWebLocale();
  const cards = useOptionalHostCards(cardsOverride, trigger?.kind === "path");
  const threadMachine = useRemoteThreadMachine(threadId);
  const draft = useNewThreadDraft();
  const resolvedThreadMachine = threadMachine ?? (threadId ? findThreadCard(cards, threadId)?.machine : null) ?? null;
  const draftMachine = threadId ? null : draft.machine;
  const machine = resolvedThreadMachine ?? draftMachine;
  const resolvedPullRequestScope = resolvePullRequestSearchScope({
    pullRequestScope,
    pullRequestCwd,
    cwd,
    remoteThread,
    machine,
    locale,
  });
  const { activePrPort, prQuery, currentPr, effectivePullRequests } = useComposerPullRequestSource({
    trigger,
    pullRequestScope: resolvedPullRequestScope,
    pullRequests,
    pullRequestPort,
    locale,
  });
  const localCwd = machine ? null : cwd;
  const fileSearchScopeKey = resolvedThreadMachine?.nodeId;
  const { liveSettings } = useHostSettingsFeed({
    onLiveFrame: (next, activeClient) => {
      syncGlobalSkillsSettingsFromHost(activeClient, next);
    },
  });
  const globalSkillsFeed = useGlobalSkillsFeed(client);
  const ownerSkillsScope = useOwnerSkillsScope(client, resolvedThreadMachine, threadId);
  const composerSkillsFeed = useComposerSkillCatalogFeed(client, localCwd, ownerSkillsScope);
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
    const scope = threadId
      ? { threadId, ...(resolvedThreadMachine ? { machine: resolvedThreadMachine } : {}) }
      : undefined;
    return createHostWorkspacePathSearchPort(
      (searchInput) => client.workspaceSearchEntries(searchInput, scope),
      { throwOnError: true, ...(fileSearchScopeKey ? { scopeKey: fileSearchScopeKey } : {}) },
    );
  }, [client, threadId, resolvedThreadMachine, fileSearchScopeKey]);

  const activePort = pathSearchPort ?? defaultPort;

  // `@` workspace files/folders async search state (debounced + cancellable).
  const [pathResult, setPathResult] = useState<{ entries: ReadonlyArray<WorkspacePathEntry>; target: { cwd: string; query: string } | null }>({ entries: [], target: null });
  const [pathLoading, setPathLoading] = useState(false);
  const [pathError, setPathError] = useState<string | null>(null);
  const [pathRetryNonce, setPathRetryNonce] = useState(0);
  const pathRetryActiveRef = useRef(false);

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
    !draftMachine && isPathTrigger &&
    (parsedAtQuery?.prefix === null || parsedAtQuery?.prefix === "file");
  const pathQuery = shouldSearchFiles ? (parsedAtQuery?.query ?? "") : "";

  useEffect(() => {
    if (!shouldSearchFiles || !cwd || !activePort) {
      setPathResult({ entries: [], target: null });
      setPathLoading(false);
      setPathError(null);
      return;
    }

    const controller = new AbortController();
    const normalizedPathQuery = normalizePathSearchQuery(pathQuery);
    const isRetry = pathRetryActiveRef.current;
    pathRetryActiveRef.current = false;
    const cachedEntry = hostWorkspaceSearchCache.get(hostSearchCacheKey(cwd, normalizedPathQuery, fileSearchScopeKey));
    const hasWarmCache =
      !isRetry &&
      cachedEntry !== undefined &&
      Date.now() - cachedEntry.fetchedAt < HOST_WORKSPACE_SEARCH_CACHE_TTL_MS;
    const delayMs = isRetry || hasWarmCache ? 0 : 80;
    setPathLoading(true);
    if (!isRetry) {
      setPathError(null);
    }

    const timer = setTimeout(() => {
      void activePort
        .search({ cwd, query: pathQuery, signal: controller.signal })
        .then((res) => {
          if (controller.signal.aborted) return;
          setPathResult({ entries: res.entries, target: { cwd, query: normalizedPathQuery } });
          setPathError(null);
          setPathLoading(false);
        })
        .catch((err: unknown) => {
          if (controller.signal.aborted) return;
          setPathResult({ entries: [], target: null });
          const message = err instanceof Error && err.message.trim().length > 0 ? err.message.trim() : "";
          setPathError(message && message !== "Workspace search failed." ? message : "__generic__");
          setPathLoading(false);
        });
    }, delayMs);

    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [shouldSearchFiles, cwd, pathQuery, activePort, pathRetryNonce, fileSearchScopeKey]);

  const needsSkills =
    trigger?.kind === "skill" ||
    trigger?.kind === "path" ||
    (trigger?.kind === "slash-command" && showSkillsInSlashMenu);
  const needsComputerUseTargets =
    !machine && isPathTrigger && shouldFetchComputerUseTargets(trigger.query);

  // Lazy-refresh skill catalogs (30s TTL) and CUA targets (5s TTL, NEVER on bare `@`).
  useEffect(() => {
    if (!client) return;
    if (needsSkills && globalSkillsOverride === undefined && composerSkillsOverride === undefined) {
      // A remote thread: its machine's catalog (remoteSkills), else this one's without the thread (refused here).
      void ensureComposerSkillCatalogLoaded(client, localCwd, {
        threadId: machine && ownerSkillsScope === undefined ? null : threadId,
        maxAgeMs: COMPOSER_SKILL_CATALOG_TTL_MS,
        ...(ownerSkillsScope !== undefined ? { scope: ownerSkillsScope, machine: resolvedThreadMachine } : {}),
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
    ownerSkillsScope,
    globalSkillsOverride,
    composerSkillsOverride,
    computerUseTargetsOverride,
  ]);

  // A thread on another machine (or a new thread aimed at one) runs that machine's skills, never this host's skill files.
  // With remoteSkills its own catalog replaces this one; otherwise only provider skills (the thread machine's catalog)
  // and GOAT's built-ins (on every host) stay, and with nothing left the skill trigger says why.
  const remoteSkillsMachine = ownerSkillsScope !== undefined ? null : machine;
  // Overrides are the caller's catalog for this thread (tests, a future owner-catalog route): taken as given.
  const effectiveCatalogSkills =
    composerSkillsOverride !== undefined
      ? composerSkillsOverride
      : globalSkillsOverride !== undefined || remoteSkillsMachine !== null
        ? null
        : composerSkillsFeed.supported && composerSkillsFeed.skills.length > 0
          ? composerSkillsFeed.skills
          : null;

  const effectiveComputerUseTargets =
    computerUseTargetsOverride !== undefined ? computerUseTargetsOverride : needsComputerUseTargets ? computerUseFeed.targets : null;

  // This machine's own skill files are never a remote thread's (the owner's catalog above lists its own).
  const effectiveGlobalSkills = globalSkillsOverride ?? (machine !== null ? NO_GLOBAL_SKILLS : globalSkillsFeed.skills);
  // These are this host's settings; an owner's catalog is already filtered by the owner's own (GOAT 1 ChatView.tsx:546).
  const ownerFiltered = ownerSkillsScope !== undefined;
  const disabledGlobalSkills = ownerFiltered
    ? []
    : (disabledGlobalSkillsOverride ?? globalSkillsFeed.disabledGlobalSkillsPatch ?? liveSettings?.disabledGlobalSkills ?? []);
  const disabledBuiltInSkills = ownerFiltered
    ? []
    : (disabledBuiltInSkillsOverride ?? globalSkillsFeed.disabledBuiltInSkillsPatch ?? liveSettings?.disabledBuiltInSkills ?? []);

  const items = useMemo<ReadonlyArray<ComposerTriggerItem>>(() => {
    if (!trigger || (trigger.kind === "path" && draftMachine)) return [];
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
        return buildPullRequestItems(
          effectivePullRequests,
          pullRequests === undefined && currentPr.inFlight ? currentPr.itemsQuery : trigger.query,
        );
    }
  }, [
    trigger,
    draftMachine,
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
    currentPr.inFlight,
    currentPr.itemsQuery,
    mentionUsageSnapshot,
    remoteSkillsMachine,
  ]);

  const skillsLoading =
    composerSkillsOverride !== undefined || globalSkillsOverride !== undefined
      ? false
      : composerSkillsFeed.loading || globalSkillsFeed.loading;
  const cuaLoading =
    computerUseTargetsOverride !== undefined
      ? false
      : needsComputerUseTargets && computerUseFeed.loading;
  const prLoading =
    prQuery !== null &&
    pullRequests === undefined &&
    currentPr.searchable &&
    (currentPr.showSearching || currentPr.retrying);
  const isLoading =
    !(draftMachine && isPathTrigger) &&
    ((shouldSearchFiles && pathLoading) ||
      (needsSkills && skillsLoading) ||
      cuaLoading ||
      threadSearch.loading ||
      prLoading);
  const emptyMessage =
    trigger?.kind === "pull-request"
      ? formatPullRequestEmptyMessage({
          scope: resolvedPullRequestScope,
          query: trigger.query,
          hasSource: effectivePullRequests !== null && (pullRequests !== undefined || activePrPort !== null),
          quietPending: pullRequests === undefined && currentPr.quietPending,
          remoteUnavailable: pullRequests === undefined && currentPr.remoteUnavailable,
          locale,
        })
      : draftMachine && isPathTrigger
        ? remoteSurfaceMessage("File search", draftMachine)
        : remoteSkillsMachine !== null && trigger?.kind === "skill" && items.length === 0
          ? remoteSurfaceMessage("Skills", remoteSkillsMachine)
        : defaultEmptyMessage(
            trigger?.kind ?? null,
            trigger?.query ?? "",
            effectivePullRequests !== null && (pullRequests !== undefined || activePrPort !== null),
            showSkillsInSlashMenu,
          );
  const prSearchFailed =
    prQuery !== null &&
    currentPr.searchable &&
    pullRequests === undefined &&
    currentPr.error !== undefined;
  const fileSearchFailed = prQuery === null && !draftMachine && shouldSearchFiles && pathError !== null;
  const threadSearchFailed = prQuery === null && !draftMachine && threadSearch.failed;
  const threadSearchPartial =
    prQuery === null &&
    !draftMachine &&
    !threadSearchFailed &&
    !threadSearch.loading &&
    threadSearch.unavailableHosts.length > 0;
  const errorText =
    prQuery !== null
      ? prSearchFailed
        ? currentPr.error
        : undefined
      : fileSearchFailed
        ? resolvedThreadMachine && pathError && pathError !== "__generic__"
          ? pathError
          : webT("composer.search.filesFailed", undefined, locale)
        : threadSearchFailed
          ? webT("composer.search.threadsFailed", undefined, locale)
          : threadSearchPartial
            ? formatUnavailableSummary((key, params) => webT(key, params, locale), threadSearch.unavailableHosts)
            : undefined;

  const retryContextRef = useRef({
    prSearchFailed,
    fileSearchFailed,
    threadSearchFailed,
    threadSearchPartial,
    cwd,
    pathQuery,
    fileSearchScopeKey,
    retryPullRequests: currentPr.retry,
    retryThreadSearch: threadSearch.retrySearch,
    retryFailedThreadPeers: threadSearch.retryFailedPeers,
  });
  retryContextRef.current = {
    prSearchFailed,
    fileSearchFailed,
    threadSearchFailed,
    threadSearchPartial,
    cwd,
    pathQuery,
    fileSearchScopeKey,
    retryPullRequests: currentPr.retry,
    retryThreadSearch: threadSearch.retrySearch,
    retryFailedThreadPeers: threadSearch.retryFailedPeers,
  };
  const retrySearchRef = useRef<() => void>(() => {
    const ctx = retryContextRef.current;
    if (ctx.prSearchFailed) {
      ctx.retryPullRequests();
    }
    if (ctx.fileSearchFailed) {
      if (ctx.cwd) {
        hostWorkspaceSearchCache.delete(
          hostSearchCacheKey(ctx.cwd, normalizePathSearchQuery(ctx.pathQuery), ctx.fileSearchScopeKey),
        );
      }
      pathRetryActiveRef.current = true;
      setPathRetryNonce((n) => n + 1);
    }
    if (ctx.threadSearchFailed) {
      ctx.retryThreadSearch();
    } else if (ctx.threadSearchPartial) {
      ctx.retryFailedThreadPeers();
    }
  });

  const itemsStaleForQuery =
    trigger?.kind === "pull-request" &&
    pullRequests === undefined &&
    currentPr.inFlight &&
    currentPr.itemsQuery !== trigger.query.trim();

  return {
    items,
    itemsStaleForQuery,
    isLoading: isLoading || threadSearch.retryingHosts,
    emptyMessage,
    errorText,
    onRetrySearch:
      prSearchFailed || fileSearchFailed || threadSearchFailed || threadSearchPartial
        ? retrySearchRef.current
        : undefined,
  };
}

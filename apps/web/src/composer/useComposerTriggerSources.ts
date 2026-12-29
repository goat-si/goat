import { useLatestRef, useStableCallback } from "../lib/useLatest";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { cacheLast } from "../lib/cacheLast.ts";
import { useComposerIssueSource } from "./useComposerIssueSource.ts";
import type { buildIssueItems } from "./composerIssueItems.ts";
import { findThreadCard } from "../host/threadIdentity";
import { remoteSurfaceMessage, useRemoteThreadMachine } from "../remote/RemoteSurfaceNotice";
import { useNewThreadDraft } from "../newThreadDraft";
// Live & client-local data sources for GOAT 2 composer triggers (@ / # / $ / /, W5-S2 + Web-S1/S2/S3 + U-23a).
// - @ Files & folders: pluggable WorkspacePathSearchPort backed by host `workspace_search_entries` RPC
// - @ Open browser tabs: client-local useGoat2BrowserTabsStore for the active thread key
// - @ Threads: loaded cards plus host title search for older threads
// - @ Models: live provider entries (enabled && probe.status !== "disabled" && !m.isLegacy, >= 2 query chars)
// - $ Skills & / Slash commands: shared reactive globalSkillsFeed + composerSkillSlashSources.ts
// - # Pull requests: pluggable source slot with honest empty state until P3-G WS frames land
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { useWebLocale, webT, type WebLocale } from "../i18n/index.ts";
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
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import { reachableBots } from "../host/botIdentity.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { HostState } from "../host/store.ts";
import { threadKeyParts } from "../host/threadIdentity.ts";
import { resolveModelShortName } from "@goat2/client/model-short-name";
import type { ProviderSkillSourceKind } from "../lib/providerSkills.ts";
import type {
  ServerProviderSkill,
  ServerProviderSlashCommand,
} from "@goat2/contracts";
import { useGoat2BrowserTabsStore, type Goat2BrowserTab } from "../previewStateStore.ts";
import { useClientSettings } from "../hooks/useSettings.ts";
import { __resetGlobalSkillsFeedForTests } from "../globalSkillsFeed.ts";
import { __resetComposerSkillCatalogFeedForTests } from "../composerSkillCatalogFeed.ts";
import { useComposerSkillSources, WORKSPACE_CACHE_TTL_MS } from "./useComposerSkillSources.ts";
import {
  __resetComputerUseTargetsFeedForTests,
  COMPUTER_USE_TARGETS_TTL_MS,
  ensureComputerUseTargetsLoaded,
  useComputerUseTargetsFeed,
} from "../computerUseTargetsFeed.ts";
import type { ComposerSkillEntry, ComputerUseTargets } from "@goat2/client";
import { useActiveSkillHarness } from "./useActiveSkillHarness.ts";
import {
  parseMentionQuery,
  shouldFetchComputerUseTargets,
} from "./mentionSections.ts";
import {
  __resetMentionUsageStoreForTests,
  getAllMentionUsage,
  getMentionUsage,
  subscribeMentionUsageStore,
} from "./mentionUsageStore.ts";
import { resolveHostThreadSearcher, usePaletteRemoteThreadSearch } from "../palette/search.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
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
import { pinnedSkillsFor, promotePinnedSkills, usePinnedSkills, type PinnedSkill } from "./pinnedSkills.ts";
import { createRowKeeper } from "./keepEqualRows.ts";
import { createMenuCardsSource, type MenuCardsSource } from "./menuCards.ts";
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
  type ExpandedHarnesses,
  type ComposerProviderSlashCommandTriggerItem,
  type ComposerSkillCategory,
  type ComposerSkillHarnessGroupItem,
  type ComposerSlashCommandName,
  type ComposerSlashCommandTriggerItem,
} from "./composerSkillSlashSources.ts";
import type { ComposerTrigger, ComposerTriggerKind } from "./composerTriggerEngine.ts";
import { normalizeTriggerQuery, scoreWeightedFields, slashCommandItemsForPromptPosition } from "./composerTriggerSearch.ts";

export {
  buildProviderSlashCommandItems,
  buildSkillTriggerItems,
  buildSlashCommandItems,
  buildSlashMenuItems,
  MESSAGE_INVOCABLE_BUILTIN_SKILLS,
  slashCommandItemsForPromptPosition,
};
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
  | ComposerPullRequestTriggerItem
  | ReturnType<typeof buildIssueItems>[number];

export { WORKSPACE_CACHE_TTL_MS };


export const PULL_REQUESTS_UNCONNECTED_MESSAGE =
  "Pull request search isn't available for this repository.";

export function __resetComposerTriggerCachesForTests(): void {
  hostWorkspaceSearchCache.clear();
  __resetGlobalSkillsFeedForTests();
  __resetComposerSkillCatalogFeedForTests();
  __resetComputerUseTargetsFeedForTests();
  __resetMentionUsageStoreForTests();
}

const EMPTY_CARDS: Readonly<Record<string, ThreadCard>> = {};
const NOOP_SUBSCRIBE = () => () => {};
const GET_EMPTY_CARDS = () => EMPTY_CARDS;

function hostCardsSource(client: NonNullable<ReturnType<typeof useOptionalHostClient>>): MenuCardsSource {
  return createMenuCardsSource(cardsSubscribeOf(client), () => client.getSnapshot()?.state?.cards ?? EMPTY_CARDS);
}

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
  const [sourceFor] = useState(() => cacheLast(hostCardsSource));
  const source = shouldSubscribe ? sourceFor(client) : null;
  const live = useSyncExternalStore(source?.subscribe ?? NOOP_SUBSCRIBE, source?.getSnapshot ?? GET_EMPTY_CARDS, GET_EMPTY_CARDS);
  return override ?? live;
}

const EMPTY_BOTS: HostState["bots"] = {};
const GET_EMPTY_BOTS = () => EMPTY_BOTS;

/** This machine's bots, read (like the cards above) only while an `@` menu is open. */
function useOptionalHostBots(enabled: boolean): HostState["bots"] {
  const client = useOptionalHostClient();
  const live = enabled && client !== null && typeof client.subscribe === "function" && typeof client.getSnapshot === "function" ? client : null;
  return useSyncExternalStore(
    live ? cardsSubscribeOf(live) : NOOP_SUBSCRIBE,
    live ? () => live.getSnapshot()?.state?.bots ?? EMPTY_BOTS : GET_EMPTY_BOTS,
    GET_EMPTY_BOTS,
  );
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
  readonly canClear?: boolean | undefined;
  readonly boardAvailable?: boolean | undefined;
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
  readonly expandedOtherHarnesses?: ExpandedHarnesses | undefined;
}

export interface ComposerTriggerSourcesResult {
  readonly issueSearchAvailable: boolean;
  readonly items: ReadonlyArray<ComposerTriggerItem>;
  readonly itemsStaleForQuery: boolean;
  readonly isLoading: boolean;
  readonly emptyMessage: string;
  readonly errorText?: string | undefined;
  readonly onRetrySearch?: (() => void) | undefined;
  /** The pinned skills this thread offers, for the composer footer. */
  readonly pinnedSkills: ReadonlyArray<PinnedSkill>;
}

function defaultEmptyMessage(
  kind: ComposerTriggerKind | null,
  query: string,
  hasPullRequestSource: boolean,
  showSkillsInSlashMenu: boolean,
  locale: WebLocale,
): string {
  switch (kind) {
    case "pull-request":
      return hasPullRequestSource
        ? query.trim()
          ? webT("composer.pr.noMatches", { query: query.trim() }, locale)
          : webT("composer.pr.noneFound", undefined, locale)
        : webT("composer.pr.unconnected", undefined, locale);
    case "slash-command":
      return query.trim()
        ? showSkillsInSlashMenu
          ? webT("composer.noCommandSkillMatch", { query: query.trim() }, locale)
          : webT("composer.noCommandMatch", { query: query.trim() }, locale)
        : showSkillsInSlashMenu
          ? webT("composer.noCommandsSkills", undefined, locale)
          : webT("composer.noCommands", undefined, locale);
    case "skill":
      return query.trim() ? webT("composer.noSkillsMatch", { query: query.trim() }, locale) : webT("composer.noSkills", undefined, locale);
    case "path":
      return query.trim()
        ? webT("composer.noMentionsMatch", { query: query.trim() }, locale)
        : webT("composer.searchMentions", undefined, locale);
    default:
      return webT("composer.noSuggestions", undefined, locale);
  }
}

/** The default host-backed search port wired to client.workspaceSearchEntries. */
function hostPathSearchPort(
  client: ReturnType<typeof useOptionalHostClient>,
  threadId: string | null | undefined,
  machine: ThreadCard["machine"] | null,
  fileSearchScopeKey: string,
): WorkspacePathSearchPort | null {
  if (!client || typeof client.workspaceSearchEntries !== "function") return null;
  const scope = threadId ? { threadId, ...(machine ? { machine } : {}) } : undefined;
  return createHostWorkspacePathSearchPort(
    (searchInput) => client.workspaceSearchEntries(searchInput, scope),
    { throwOnError: true, ...(fileSearchScopeKey ? { scopeKey: fileSearchScopeKey } : {}) },
  );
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
    canClear,
    boardAvailable,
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
  const bots = useOptionalHostBots(trigger?.kind === "path");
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
  const issues = useComposerIssueSource(activePrPort, resolvedPullRequestScope, prQuery, threadId);
  const localCwd = machine ? null : cwd;
  const fileSearchScopeKey = JSON.stringify([client?.rendererSession, resolvedThreadMachine?.nodeId, threadId]);
  const computerUseFeed = useComputerUseTargetsFeed(client, threadId);
  const mentionUsageSnapshot = useSyncExternalStore(
    subscribeMentionUsageStore,
    getAllMentionUsage,
    getAllMentionUsage,
  );
  const storedShowSkillsInSlashMenu = useClientSettings((s) => s.showSkillsInSlashMenu);
  const showSkillsInSlashMenu = showSkillsInSlashMenuOverride ?? storedShowSkillsInSlashMenu;

  // Client-local open browser tabs for the active thread (or new-thread page).
  const threadBrowserKey = scopedThreadKey(rightPanelThreadRef(threadId));
  const browserTabs = useGoat2BrowserTabsStore(
    (state) => state.byThreadKey[threadBrowserKey]?.tabs,
  );

  // The file search effect below re-runs on the port, so one port is held per client, thread, machine and scope key.
  const [hostPortFor] = useState(() => cacheLast(hostPathSearchPort));
  const defaultPort = hostPortFor(client, threadId, resolvedThreadMachine, fileSearchScopeKey);

  const activePort = pathSearchPort ?? defaultPort;

  // `@` workspace files/folders async search state (debounced + cancellable).
  const [pathResult, setPathResult] = useState<{ entries: ReadonlyArray<WorkspacePathEntry>; target: { cwd: string; query: string; scope: string } | null }>({ entries: [], target: null });
  const [pathLoading, setPathLoading] = useState(false);
  const [pathError, setPathError] = useState<string | null>(null);
  const [pathRetryNonce, setPathRetryNonce] = useState(0);
  const pathRetryActiveRef = useRef(false);

  const isPathTrigger = trigger?.kind === "path";
  const parsedAtQuery = isPathTrigger ? parseMentionQuery(trigger.query) : null;
  const threadQuery = parsedAtQuery?.query.trim() ?? "";
  const searcher = resolveHostThreadSearcher(client);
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
          setPathResult({ entries: res.entries, target: { cwd, query: normalizedPathQuery, scope: fileSearchScopeKey } });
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
  const pins = usePinnedSkills();
  const activeHarness = useActiveSkillHarness({ threadId, providerDriver, providers, providerSkills, cardsOverride });
  const needsComputerUseTargets =
    !machine && isPathTrigger && shouldFetchComputerUseTargets(trigger.query);

  const {
    catalogSkills: effectiveCatalogSkills,
    globalSkills: effectiveGlobalSkills,
    disabledGlobalSkills,
    disabledBuiltInSkills,
    remoteSkillsMachine,
    loading: skillsLoading,
  } = useComposerSkillSources({
    client,
    threadId,
    cwd,
    threadMachine: resolvedThreadMachine,
    machine,
    load: needsSkills || pins.length > 0,
    globalSkillsOverride,
    composerSkillsOverride,
    disabledGlobalSkillsOverride,
    disabledBuiltInSkillsOverride,
  });

  // Lazy-refresh CUA targets (5s TTL, NEVER on bare `@`); skill catalogs refresh in useComposerSkillSources.
  useEffect(() => {
    if (!client) return;
    if (needsComputerUseTargets && computerUseTargetsOverride === undefined) {
      void ensureComputerUseTargetsLoaded(client, threadId, {
        maxAgeMs: COMPUTER_USE_TARGETS_TTL_MS,
      });
    }
  }, [needsComputerUseTargets, client, threadId, computerUseTargetsOverride]);

  const effectiveComputerUseTargets =
    computerUseTargetsOverride !== undefined ? computerUseTargetsOverride : needsComputerUseTargets ? computerUseFeed.targets : null;

  // Outside the builder below, so it stays the same function until a pick is recorded.
  const usageLookup = (id: string) => mentionUsageSnapshot[id] ?? getMentionUsage(id);

  // React Compiler caches the items on every value read below; the builders take the locale, so a language switch
  // rebuilds them.
  const builtItems: ReadonlyArray<ComposerTriggerItem> = (() => {
    if (!trigger || (trigger.kind === "path" && draftMachine)) return [];
    switch (trigger.kind) {
      case "path":
        return buildUnifiedAtMentionItems({
          locale,
          rawQuery: trigger.query,
          cwd,
          threadId,
          pathEntries: pathResult.target?.scope === fileSearchScopeKey && pathResult.target.cwd === cwd ? pathResult.entries : [],
          pathSearchTarget: pathResult.target,
          browserTabs,
          cards,
          // The roster is this machine's: a message on another machine could not reach these bots.
          bots: machine ? [] : reachableBots(bots, threadId),
          searchedThreads: threadSearch.matches,
          providers,
          catalogSkills: effectiveCatalogSkills,
          globalSkills: effectiveGlobalSkills,
          disabledGlobalSkills,
          disabledBuiltInSkills,
          providerDriver,
          activeHarness,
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
          activeHarness,
          providerSkills,
          deliveredBuiltInSkills,
          expandedOtherHarnesses,
          query: trigger.query,
        });
      case "slash-command":
        return buildSlashMenuItems({
          locale,
          query: trigger.query,
          rangeStart: trigger.rangeStart,
          isAtPromptStart: isTriggerAtPromptStart(trigger),
          sideChatAvailable,
          canFork,
          canClear,
          boardAvailable,
          secretAvailable: true,
          interactionModeEnabled,
          showSkillsInSlashMenu,
          catalogSkills: effectiveCatalogSkills,
          getUsage: usageLookup,
          globalSkills: effectiveGlobalSkills,
          disabledGlobalSkills,
          disabledBuiltInSkills,
          providerDriver,
          activeHarness,
          providerSkills,
          providerSlashCommands,
          compactSlashCommandAvailable,
          deliveredBuiltInSkills,
        });
      case "pull-request":
        return [...buildPullRequestItems(
          effectivePullRequests,
          pullRequests === undefined && currentPr.inFlight ? currentPr.itemsQuery : trigger.query,
        ), ...issues.items];
    }
  })();
  const [keepRows] = useState(() => createRowKeeper<ComposerTriggerItem>());
  // Every harness open: a pin from a closed group counts too. Before the first read, every pin shows.
  const skillsUnread = remoteSkillsMachine === null && effectiveCatalogSkills === null && effectiveGlobalSkills.length === 0;
  const pinnedSkills = pins.length === 0 ? pins : pinnedSkillsFor(pins, skillsUnread ? null : buildSkillTriggerItems({
    catalogSkills: effectiveCatalogSkills, globalSkills: effectiveGlobalSkills, disabledGlobalSkills, disabledBuiltInSkills,
    providerDriver, activeHarness, providerSkills, deliveredBuiltInSkills, query: "", expandedOtherHarnesses: "all",
  }));
  const items = keepRows(trigger?.kind === "slash-command" || trigger?.kind === "skill" ? promotePinnedSkills(builtItems, pins, trigger.query) : builtItems);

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
          hasIssues: Boolean(activePrPort?.searchIssues) && !issues.unsupported,
          quietPending: (pullRequests === undefined && currentPr.quietPending) || issues.loading,
          remoteUnavailable: pullRequests === undefined && currentPr.remoteUnavailable,
          locale,
        })
      : draftMachine && isPathTrigger
        ? remoteSurfaceMessage(webT("composer.fileSearch", undefined, locale), draftMachine)
        : remoteSkillsMachine !== null && trigger?.kind === "skill" && items.length === 0
          ? remoteSurfaceMessage(webT("composer.groupSkills", undefined, locale), remoteSkillsMachine)
        : defaultEmptyMessage(
            trigger?.kind ?? null,
            trigger?.query ?? "",
            effectivePullRequests !== null && (pullRequests !== undefined || activePrPort !== null),
            showSkillsInSlashMenu,
            locale,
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
        : issues.error ? webT("pullRequestPanel.issuesUnavailable", undefined, locale) : undefined
      : fileSearchFailed
        ? resolvedThreadMachine && pathError && pathError !== "__generic__"
          ? pathError
          : webT("composer.search.filesFailed", undefined, locale)
        : threadSearchFailed
          ? webT("composer.search.threadsFailed", undefined, locale)
          : threadSearchPartial
            ? formatUnavailableSummary((key, params) => webT(key, params, locale), threadSearch.unavailableHosts)
            : undefined;

  const retryContextRef = useLatestRef({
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
  const retrySearch = useStableCallback(() => {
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
    issueSearchAvailable: Boolean(activePrPort?.searchIssues) && !issues.unsupported,
    items,
    itemsStaleForQuery,
    isLoading: isLoading || threadSearch.retryingHosts,
    emptyMessage,
    errorText,
    pinnedSkills,
    onRetrySearch:
      prSearchFailed || fileSearchFailed || threadSearchFailed || threadSearchPartial
        ? retrySearch
        : undefined,
  };
}

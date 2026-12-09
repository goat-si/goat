// PR search is separate from the other composer mention sources so it can use the thread's own directory.
// Adapted from GOAT v1 apps/web/src/components/chat/useComposerMenuItems.ts:136-244 (@916b5ccc1b2, docs/PROVENANCE.md).
import { useEffect, useRef, useState } from "react";
import type { IssueDetail, IssueListItem, IssueSearchInput, MachineRef, PullRequestListResult, PullRequestSummary } from "@goat2/contracts-rs";
import type { PullRequestSearchScope } from "../../../../composer/pullRequestSearchContext.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { webT, type WebLocale } from "../../../../i18n/index.ts";
import { useForgePort } from "../forge/forgePort.ts";
import { raise } from "../../../../lib/raise.ts";
import { useRenderPhase } from "../../../../lib/renderPhase.ts";
import type { ComposerTrigger } from "./composerTriggerEngine.ts";
import { normalizeTriggerQuery, scoreWeightedFields } from "./composerTriggerSearch.ts";

export interface ComposerPullRequestTriggerItem {
  readonly id: string;
  readonly kind: "pull-request";
  readonly category: "Pull requests";
  readonly number: number;
  readonly title: string;
  readonly url: string;
  readonly state?: "open" | "draft" | "merged" | "closed";
  readonly label: string;
  readonly description: string;
}

export type { PullRequestSearchScope };

export const PR_SEARCH_DEBOUNCE_MS = 180;
export const PR_SEARCH_LOADING_DELAY_MS = 300;
export const PR_SILENT_RETRY_DELAY_MS = 250;

export interface ComposerPullRequestSuggestion {
  readonly number: number;
  readonly title: string;
  readonly url: string;
  readonly state?: "open" | "draft" | "merged" | "closed";
}

export interface ComposerPullRequestPort {
  readonly abortableIssueSearch?: boolean;
  /** `machine` routes the read to another machine's host (client.ts REMOTE_PANEL_COMMAND_TYPES); absent = this host. */
  listPullRequests(input: { cwd: string; query?: string; state: "all"; involvement: "all"; limit: number; machine?: MachineRef }): Promise<PullRequestListResult>;
  searchIssues?(input: { cwd: string; input: IssueSearchInput; machine?: MachineRef; threadId?: string; signal?: AbortSignal }): Promise<{ items: ReadonlyArray<Pick<IssueListItem, "number" | "title" | "url" | "state">>; hasMore: boolean; incomplete: boolean }>;
  getIssue?(input: { cwd: string; issue: { host: string; repository: string; number: number }; machine?: MachineRef; threadId?: string; signal?: AbortSignal }): Promise<IssueDetail>;
  getPullRequest(input: { cwd: string; pullRequest: { host: string; repository: string; number: number }; machine?: MachineRef }): Promise<{ summary: PullRequestSummary }>;
}

export type PullRequestSearchErrorCategory =
  | "network"
  | "authRequired"
  | "forbidden"
  | "rateLimited"
  | "noRepository"
  | "tooLarge"
  | "unavailable"
  | "remoteOutdated"
  | "generic";

const PR_ERROR_TRANSLATION_KEY: Record<
  PullRequestSearchErrorCategory,
  | "composer.pr.error.network"
  | "composer.pr.error.authRequired"
  | "composer.pr.error.forbidden"
  | "composer.pr.error.rateLimited"
  | "composer.pr.error.noRepository"
  | "composer.pr.error.tooLarge"
  | "composer.pr.error.unavailable"
  | "composer.pr.error.generic"
> = {
  network: "composer.pr.error.network",
  authRequired: "composer.pr.error.authRequired",
  forbidden: "composer.pr.error.forbidden",
  rateLimited: "composer.pr.error.rateLimited",
  noRepository: "composer.pr.error.noRepository",
  tooLarge: "composer.pr.error.tooLarge",
  unavailable: "composer.pr.error.unavailable",
  // Shown as the remote notice instead (formatPullRequestEmptyMessage), never as error text.
  remoteOutdated: "composer.pr.error.unavailable",
  generic: "composer.pr.error.generic",
};

const NETWORK_OR_TIMEOUT_REASONS = new Set([
  "timeout",
  "timed_out",
  "network",
  "transport",
  "connection_closed",
  "disconnected",
  "offline",
  "not_connected",
  "no_answer",
]);

const NETWORK_OR_TIMEOUT_CODES = new Set([
  "timeout",
  "etimedout",
  "econnreset",
  "econnrefused",
  "enotfound",
  "eai_again",
]);

const NETWORK_OR_TIMEOUT_PATTERN =
  /\b(timeout|timed out|network|transport|not connected|no answer|econnreset|econnrefused|enotfound|fetch failed|disconnected|socket|offline)\b/i;

const PR_NOT_FOUND_PATTERN =
  /\b(could not resolve to a pull request|pull request\s+#?\d*\s*not found|no pull request|merge request\s+!?\d*\s*not found)\b/i;

// `pull_request_get` failures go through the host's map_forge_error (crates/goat2-host/src/forge/ws.rs:40), which folds
// forge auth, forbidden and no-repository errors into `not_available` (crates/goat2-host-forge/src/forge/host.rs:268-271)
// and keeps only the ForgeError text (crates/goat2-host-forge/src/forge/mod.rs:214-221). Recover the real cause from it.
const HOST_NOT_AVAILABLE_CAUSES: ReadonlyArray<readonly [RegExp, PullRequestSearchErrorCategory]> = [
  [/^forge authentication required$/i, "authRequired"],
  [/^forge access forbidden$/i, "forbidden"],
  [/^no repository origin found$/i, "noRepository"],
];

function hostNotAvailableCause(message: string): PullRequestSearchErrorCategory | null {
  const text = message.trim();
  for (const [pattern, category] of HOST_NOT_AVAILABLE_CAUSES) {
    if (pattern.test(text)) return category;
  }
  return null;
}

export function isPullRequestNotFoundError(error: unknown): boolean {
  const errObj = error && typeof error === "object" ? (error as { reason?: unknown; code?: unknown }) : null;
  const reason = typeof errObj?.reason === "string" ? errObj.reason.trim().toLowerCase() : "";
  const code = typeof errObj?.code === "string" ? errObj.code.trim().toLowerCase() : "";
  const message =
    error instanceof Error ? error.message : typeof error === "string" ? error : "";
  return (
    reason === "not_found" ||
    reason === "pull_request_not_found" ||
    code === "not_found" ||
    PR_NOT_FOUND_PATTERN.test(message)
  );
}

export function classifyPullRequestSearchError(error: unknown): {
  readonly category: PullRequestSearchErrorCategory;
  readonly retryableSilently: boolean;
} {
  const errObj = error && typeof error === "object" ? (error as { reason?: unknown; code?: unknown }) : null;
  const reason = typeof errObj?.reason === "string" ? errObj.reason.trim().toLowerCase() : "";
  const code = typeof errObj?.code === "string" ? errObj.code.trim().toLowerCase() : "";
  const message =
    error instanceof Error ? error.message : typeof error === "string" ? error : "";

  // The host client refuses a remote read when this host predates remote panels (client.ts remotePanelsOutdatedError).
  if (reason === "remote_outdated") {
    return { category: "remoteOutdated", retryableSilently: false };
  }
  if (reason === "no_repository") {
    return { category: "noRepository", retryableSilently: false };
  }
  if (
    reason === "authentication_required" ||
    reason === "unauthenticated" ||
    reason === "unauthorized" ||
    code === "unauthenticated" ||
    code === "unauthorized"
  ) {
    return { category: "authRequired", retryableSilently: false };
  }
  if (reason === "forbidden" || code === "forbidden" || code === "permission_denied") {
    return { category: "forbidden", retryableSilently: false };
  }
  if (reason === "rate_limited" || code === "rate_limited") {
    return { category: "rateLimited", retryableSilently: false };
  }
  if (reason === "payload_too_large" || code === "payload_too_large") {
    return { category: "tooLarge", retryableSilently: false };
  }
  if (reason === "not_available" || code === "not_available" || code === "unavailable") {
    const cause = hostNotAvailableCause(message);
    if (cause !== null) return { category: cause, retryableSilently: false };
  }
  if (reason === "not_available") {
    return { category: "unavailable", retryableSilently: false };
  }
  if (
    NETWORK_OR_TIMEOUT_REASONS.has(reason) ||
    NETWORK_OR_TIMEOUT_CODES.has(code) ||
    NETWORK_OR_TIMEOUT_PATTERN.test(message)
  ) {
    return { category: "network", retryableSilently: true };
  }
  if (code === "not_available" || code === "unavailable") {
    return { category: "unavailable", retryableSilently: false };
  }
  return { category: "generic", retryableSilently: false };
}

export function resolvePullRequestSearchScope(input: {
  readonly pullRequestScope?: PullRequestSearchScope | undefined;
  readonly pullRequestCwd?: string | null | undefined;
  readonly cwd?: string | null | undefined;
  readonly remoteThread?: boolean | undefined;
  readonly machine?: MachineRef | null | undefined;
  readonly locale: WebLocale;
}): PullRequestSearchScope {
  const effectiveCwd =
    input.pullRequestScope?.kind === "local"
      ? input.pullRequestScope.cwd
      : input.pullRequestScope?.kind === "remote"
        ? input.pullRequestScope.cwd
        : input.pullRequestCwd !== undefined
          ? input.pullRequestCwd
          : (input.cwd ?? null);
  if (input.pullRequestScope?.kind === "remote") {
    return input.pullRequestScope.machineRef || !input.machine
      ? input.pullRequestScope
      : { ...input.pullRequestScope, machineRef: input.machine };
  }
  if (input.remoteThread || input.machine) {
    const machineLabel =
      input.machine?.name.trim() ||
      input.machine?.nodeId ||
      webT("composer.pr.remoteMachineFallback", undefined, input.locale);
    return {
      kind: "remote",
      machine: machineLabel,
      cwd: effectiveCwd,
      ...(input.machine ? { machineRef: input.machine } : {}),
    };
  }
  if (input.pullRequestScope) return input.pullRequestScope;
  if (effectiveCwd) {
    return { kind: "local", cwd: effectiveCwd };
  }
  return { kind: "none" };
}

/**
 * Where a `#` search runs: this host for a local repository, or another machine's host for a remote
 * thread or draft whose machine is known (v1 asked each environment directly, useComposerMenuItems.ts:183-199).
 */
export function pullRequestSearchTarget(
  scope: PullRequestSearchScope,
): { readonly cwd: string; readonly machine: MachineRef | null } | null {
  if (scope.kind === "local") return { cwd: scope.cwd, machine: null };
  if (scope.kind === "remote" && scope.machineRef && scope.cwd) return { cwd: scope.cwd, machine: scope.machineRef };
  return null;
}

/** Builds `#` pull request suggestions when a pluggable source is supplied. */
export function buildPullRequestItems(
  pullRequests: ReadonlyArray<ComposerPullRequestSuggestion> | null | undefined,
  query: string,
): ReadonlyArray<ComposerPullRequestTriggerItem> {
  if (!pullRequests || pullRequests.length === 0) return [];
  const q = normalizeTriggerQuery(query);
  const scored: Array<{
    item: ComposerPullRequestTriggerItem;
    score: number;
  }> = [];
  for (const pr of pullRequests) {
    const score = scoreWeightedFields(q, [
      { value: String(pr.number), exactBase: 0, prefixBase: 2, includesBase: 6 },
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

export function formatPullRequestEmptyMessage(input: {
  readonly scope: PullRequestSearchScope;
  readonly query: string;
  readonly hasSource: boolean;
  readonly hasIssues?: boolean;
  readonly quietPending: boolean;
  /** The remote machine's host cannot serve the search (an older GOAT 2 there). */
  readonly remoteUnavailable?: boolean;
  readonly locale: WebLocale;
}): string {
  if (input.scope.kind === "remote" && (!input.scope.machineRef || input.remoteUnavailable)) {
    return webT("composer.pr.remoteUnavailable", { machine: input.scope.machine }, input.locale);
  }
  if (input.scope.kind === "none" || (input.scope.kind === "remote" && !input.scope.cwd)) {
    return webT("composer.pr.openRepository", undefined, input.locale);
  }
  if (input.quietPending) return "";
  if (!input.hasSource) {
    return webT("composer.pr.error.unavailable", undefined, input.locale);
  }
  const q = input.query.trim();
  return q
    ? webT(input.hasIssues ? "composer.pr.issuesEmptyQuery" : "composer.pr.emptyQuery", { query: q }, input.locale)
    : webT(input.hasIssues ? "composer.pr.issuesEmpty" : "composer.pr.empty", undefined, input.locale);
}

interface PrSearchState {
  readonly key: string;
  readonly cwd: string | null;
  readonly items: ReadonlyArray<ComposerPullRequestSuggestion>;
  /** Query string that produced `items`, kept while a newer query is in flight so prior results stay visible. */
  readonly itemsQuery: string;
  readonly inFlight: boolean;
  readonly showSearching: boolean;
  readonly retrying: boolean;
  readonly errorCategory?: PullRequestSearchErrorCategory;
}

const INITIAL_PR_STATE: PrSearchState = {
  key: "",
  cwd: null,
  items: [],
  itemsQuery: "",
  inFlight: false,
  showSearching: false,
  retrying: false,
};

/** The composer's pull request port over the forge port. The forge port keeps one identity while its issue
 * capabilities change and useForgePort's version moves with them, so callers pass the version as a cache key. */
function composerPrPortOf(forgePort: ReturnType<typeof useForgePort>["port"], _version: number): ComposerPullRequestPort | null {
  const { listPullRequests, searchIssues, getIssue } = forgePort;
  if (!listPullRequests) return null;
  return {
    listPullRequests: (input) => listPullRequests(input),
    getPullRequest: (input) => forgePort.getPullRequest({ ...input, refresh: true }),
    ...(forgePort.supportsIssueSearch?.() && searchIssues ? { searchIssues: ({ signal: _signal, ...input }) => searchIssues(input) } : {}),
    ...(forgePort.supportsIssueGet?.() && getIssue ? { getIssue: ({ signal: _signal, ...input }) => getIssue(input) } : {}),
  };
}

export function useComposerPullRequestSource({
  trigger,
  pullRequestScope,
  pullRequests,
  pullRequestPort,
  locale,
}: {
  readonly trigger: ComposerTrigger | null;
  readonly pullRequestScope: PullRequestSearchScope;
  readonly pullRequests: ReadonlyArray<ComposerPullRequestSuggestion> | null | undefined;
  readonly pullRequestPort: ComposerPullRequestPort | undefined;
  readonly locale: WebLocale;
}) {
  const client = useOptionalHostClient();
  const searchTarget = pullRequestSearchTarget(pullRequestScope);
  const searchCwd = searchTarget?.cwd ?? null;
  const machineNodeId = searchTarget?.machine?.nodeId ?? null;
  const machineName = searchTarget?.machine?.name ?? null;
  // Identical paths on two machines are different repositories: results never carry across machines.
  const scopeKey = searchCwd === null ? null : JSON.stringify([machineNodeId, searchCwd]);
  const prClient =
    trigger?.kind === "pull-request" &&
    searchCwd !== null &&
    pullRequests === undefined &&
    !pullRequestPort &&
    typeof client?.watchForgeCapability === "function"
      ? client
      : null;
  const { port: forgePort, enabled: forgeEnabled, version: forgeVersion } = useForgePort(prClient);
  const listPullRequests = forgePort.listPullRequests;
  // Keyed on (port, version) like the ref cache it replaces: React Compiler caches this call on its arguments.
  const cachedPrPort = composerPrPortOf(forgePort, forgeVersion);
  const defaultPrPort = prClient && forgeEnabled && listPullRequests ? cachedPrPort : null;
  // The query epoch and the reopen flag below are read and written during render on purpose.
  const activePrPort = pullRequestPort ?? defaultPrPort;
  const prQuery = trigger?.kind === "pull-request" ? trigger.query.trim() : null;
  const [prResult, setPrResult] = useState<PrSearchState>(INITIAL_PR_STATE);
  const prKey = JSON.stringify([scopeKey, prQuery]);
  const queryEpochRef = useRef<{ key: string; epoch: number }>({ key: prKey, epoch: 0 });
  const queryEpoch = useRenderPhase(() => {
    if (queryEpochRef.current.key !== prKey) {
      queryEpochRef.current = { key: prKey, epoch: queryEpochRef.current.epoch + 1 };
    }
    return queryEpochRef.current.epoch;
  });
  const [retryRequest, setRetryRequest] = useState<{ readonly nonce: number; readonly epoch: number }>({
    nonce: 0,
    epoch: -1,
  });
  // One retry function for the hook's lifetime; it reads the query epoch when called.
  const [retry] = useState(() => () => {
    setRetryRequest((prev) => ({ nonce: prev.nonce + 1, epoch: queryEpochRef.current.epoch }));
  });

  // Track whether the previous render had an active PR session so reopening `#` with the
  // exact same query never flashes stale error/empty/searching state for 1 frame before useEffect runs.
  const activeLocal = prQuery !== null && scopeKey !== null && activePrPort !== null;
  const wasActiveLocalRef = useRef(false);
  const justReopened = useRenderPhase(() => {
    const reopened = activeLocal && !wasActiveLocalRef.current;
    wasActiveLocalRef.current = activeLocal;
    return reopened;
  });


  // ratchet-allow react-effect-hooks -- debounces host PR searches, runs 1 silent network retry, delays loading indicator past 300ms, and cancels stale responses
  useEffect(() => {
    if (pullRequests !== undefined || prQuery === null || !searchCwd || !scopeKey || !activePrPort) {
      setPrResult((prev) => (prev === INITIAL_PR_STATE ? prev : INITIAL_PR_STATE));
      setRetryRequest((prev) => (prev.nonce === 0 ? prev : { nonce: 0, epoch: -1 }));
      return;
    }
    let cancelled = false;
    const isManualRetry = retryRequest.nonce > 0 && retryRequest.epoch === queryEpoch;
    const machineArg = machineNodeId !== null ? { machine: { nodeId: machineNodeId, name: machineName ?? "" } } : {};

    setPrResult((prev) => ({
      key: prKey,
      cwd: scopeKey,
      items: prev.cwd === scopeKey ? prev.items : [],
      itemsQuery: prev.cwd === scopeKey ? prev.itemsQuery : prQuery,
      inFlight: true,
      showSearching: false,
      retrying: isManualRetry,
      ...(isManualRetry && prev.errorCategory ? { errorCategory: prev.errorCategory } : {}),
    }));

    const loadingTimer = setTimeout(() => {
      if (cancelled) return;
      setPrResult((prev) =>
        prev.key === prKey && prev.inFlight && !prev.retrying
          ? { ...prev, showSearching: true }
          : prev,
      );
    }, PR_SEARCH_LOADING_DELAY_MS);

    let silentRetryTimer: ReturnType<typeof setTimeout> | undefined;

    const runFetch = async (attempt: number): Promise<void> => {
      try {
        const numeric = /^[1-9]\d*$/.test(prQuery);
        const page = await activePrPort.listPullRequests({
          cwd: searchCwd,
          ...(prQuery && !numeric ? { query: prQuery } : {}),
          state: "all",
          involvement: "all",
          limit: 20,
          ...machineArg,
        });
        if (cancelled) return;
        let items = page.items;
        // v1 runs the exact-number lookup as its own query and never lets its failure hide the listed
        // pull requests (apps/web/src/components/chat/useComposerMenuItems.ts:227-243,466-471 @origin/dev).
        // Its error only surfaces when nothing listed matches the typed number.
        let exactLookupError: { readonly error: unknown } | null = null;
        if (
          numeric &&
          Number.isSafeInteger(Number(prQuery)) &&
          page.host.trim().length > 0 &&
          page.repository.trim().length > 0 &&
          !items.some((item) => item.number === Number(prQuery))
        ) {
          try {
            const exact = await activePrPort.getPullRequest({
              cwd: searchCwd,
              pullRequest: { host: page.host, repository: page.repository, number: Number(prQuery) },
              ...machineArg,
            });
            items = [exact.summary, ...items];
          } catch (error) {
            if (!isPullRequestNotFoundError(error)) exactLookupError = { error };
          }
        }
        if (cancelled) return;
        const suggestions: ComposerPullRequestSuggestion[] = items.map((item) => ({
          number: item.number,
          title: item.title,
          url: item.url,
          state:
            item.isDraft && item.state === "open"
              ? "draft"
              : (item.state as "open" | "merged" | "closed"),
        }));
        if (exactLookupError !== null && buildPullRequestItems(suggestions, prQuery).length === 0) {
          raise(exactLookupError.error);
        }
        clearTimeout(loadingTimer);
        setPrResult({
          key: prKey,
          cwd: scopeKey,
          itemsQuery: prQuery,
          inFlight: false,
          showSearching: false,
          retrying: false,
          items: suggestions,
        });
      } catch (error) {
        if (cancelled) return;
        const classified = classifyPullRequestSearchError(error);
        if (!isManualRetry && attempt === 0 && classified.retryableSilently) {
          silentRetryTimer = setTimeout(() => {
            if (!cancelled) void runFetch(1);
          }, PR_SILENT_RETRY_DELAY_MS);
          return;
        }
        clearTimeout(loadingTimer);
        setPrResult({
          key: prKey,
          cwd: scopeKey,
          items: [],
          itemsQuery: prQuery,
          inFlight: false,
          showSearching: false,
          retrying: false,
          errorCategory: classified.category,
        });
      }
    };

    let debounceTimer: ReturnType<typeof setTimeout> | undefined;
    if (isManualRetry) {
      void runFetch(0);
    } else {
      debounceTimer = setTimeout(
        () => {
          if (!cancelled) void runFetch(0);
        },
        prQuery ? PR_SEARCH_DEBOUNCE_MS : 0,
      );
    }

    return () => {
      cancelled = true;
      if (debounceTimer !== undefined) clearTimeout(debounceTimer);
      clearTimeout(loadingTimer);
      if (silentRetryTimer !== undefined) clearTimeout(silentRetryTimer);
    };
  }, [activePrPort, machineName, machineNodeId, prKey, scopeKey, searchCwd, prQuery, pullRequests, queryEpoch, retryRequest]);

  const matchedState: PrSearchState = !activeLocal
    ? INITIAL_PR_STATE
    : !justReopened && prResult.key === prKey
      ? prResult
      : {
          key: prKey,
          cwd: scopeKey,
          items: !justReopened && prResult.cwd === scopeKey ? prResult.items : [],
          itemsQuery: !justReopened && prResult.cwd === scopeKey ? prResult.itemsQuery : (prQuery ?? ""),
          inFlight: true,
          showSearching: false,
          retrying: false,
        };

  const remoteUnavailable = matchedState.errorCategory === "remoteOutdated";
  const error =
    matchedState.errorCategory !== undefined && !remoteUnavailable
      ? webT(PR_ERROR_TRANSLATION_KEY[matchedState.errorCategory], undefined, locale)
      : undefined;

  const effectivePullRequests =
    pullRequests !== undefined
      ? pullRequests
      : searchTarget !== null
        ? matchedState.items
        : [];

  return {
    activePrPort,
    prQuery,
    currentPr: {
      /** A host search runs for this scope (local repository, or a remote one whose machine is known). */
      searchable: searchTarget !== null,
      remoteUnavailable,
      items: matchedState.items,
      itemsQuery: pullRequests !== undefined ? (prQuery ?? "") : matchedState.itemsQuery,
      inFlight: matchedState.inFlight,
      showSearching: matchedState.showSearching,
      retrying: matchedState.retrying,
      quietPending:
        matchedState.inFlight && !matchedState.showSearching && !matchedState.retrying && error === undefined && !remoteUnavailable,
      error,
      retry,
    },
    effectivePullRequests,
  };
}

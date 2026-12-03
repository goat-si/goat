// PR search is separate from the other composer mention sources so it can use the thread's own directory.
// Adapted from GOAT v1 apps/web/src/components/chat/useComposerMenuItems.ts:136-244 (@916b5ccc1b2, docs/PROVENANCE.md).
import { useEffect, useRef, useState } from "react";
import type { MachineRef, PullRequestListResult, PullRequestSummary } from "@goat2/contracts-rs";
import type { PullRequestSearchScope } from "../../../../composer/pullRequestSearchContext.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { webT, type WebLocale } from "../../../../i18n/index.ts";
import { useForgePort } from "../forge/forgePort.ts";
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
  listPullRequests(input: { cwd: string; query?: string; state: "all"; involvement: "all"; limit: number }): Promise<PullRequestListResult>;
  getPullRequest(input: { cwd: string; pullRequest: { host: string; repository: string; number: number } }): Promise<{ summary: PullRequestSummary }>;
}

export type PullRequestSearchErrorCategory =
  | "network"
  | "authRequired"
  | "forbidden"
  | "rateLimited"
  | "noRepository"
  | "tooLarge"
  | "unavailable"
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
  if (input.pullRequestScope?.kind === "remote") return input.pullRequestScope;
  if (input.remoteThread || input.machine) {
    const machineLabel =
      input.machine?.name.trim() ||
      input.machine?.nodeId ||
      webT("composer.pr.remoteMachineFallback", undefined, input.locale);
    return { kind: "remote", machine: machineLabel, cwd: effectiveCwd };
  }
  if (input.pullRequestScope) return input.pullRequestScope;
  if (effectiveCwd) {
    return { kind: "local", cwd: effectiveCwd };
  }
  return { kind: "none" };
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
  readonly quietPending: boolean;
  readonly locale: WebLocale;
}): string {
  if (input.scope.kind === "remote") {
    return webT("composer.pr.remoteUnavailable", { machine: input.scope.machine }, input.locale);
  }
  if (input.scope.kind === "none") {
    return webT("composer.pr.openRepository", undefined, input.locale);
  }
  if (input.quietPending) return "";
  if (!input.hasSource) {
    return webT("composer.pr.error.unavailable", undefined, input.locale);
  }
  const q = input.query.trim();
  return q
    ? webT("composer.pr.emptyQuery", { query: q }, input.locale)
    : webT("composer.pr.empty", undefined, input.locale);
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
  const localCwd = pullRequestScope.kind === "local" ? pullRequestScope.cwd : null;
  const prClient =
    trigger?.kind === "pull-request" &&
    localCwd !== null &&
    pullRequests === undefined &&
    !pullRequestPort &&
    typeof client?.watchForgeCapability === "function"
      ? client
      : null;
  const { port: forgePort, enabled: forgeEnabled } = useForgePort(prClient);
  const portCache = useRef<{ source: typeof forgePort; value: ComposerPullRequestPort } | null>(null);
  const listPullRequests = forgePort.listPullRequests;
  if (listPullRequests && portCache.current?.source !== forgePort) {
    portCache.current = {
      source: forgePort,
      value: {
        listPullRequests: (input) => listPullRequests(input),
        getPullRequest: (input) => forgePort.getPullRequest({ ...input, refresh: true }),
      },
    };
  }
  const defaultPrPort = prClient && forgeEnabled && listPullRequests ? portCache.current?.value ?? null : null;
  const activePrPort = pullRequestPort ?? defaultPrPort;
  const prQuery = trigger?.kind === "pull-request" ? trigger.query.trim() : null;
  const [prResult, setPrResult] = useState<PrSearchState>(INITIAL_PR_STATE);
  const prKey = JSON.stringify([localCwd, prQuery]);
  const queryEpochRef = useRef<{ key: string; epoch: number }>({ key: prKey, epoch: 0 });
  if (queryEpochRef.current.key !== prKey) {
    queryEpochRef.current = { key: prKey, epoch: queryEpochRef.current.epoch + 1 };
  }
  const queryEpoch = queryEpochRef.current.epoch;
  const [retryRequest, setRetryRequest] = useState<{ readonly nonce: number; readonly epoch: number }>({
    nonce: 0,
    epoch: -1,
  });
  const retryRef = useRef<() => void>(() => {
    setRetryRequest((prev) => ({ nonce: prev.nonce + 1, epoch: queryEpochRef.current.epoch }));
  });

  // Track whether the previous render had an active local PR session so reopening `#` with the
  // exact same query never flashes stale error/empty/searching state for 1 frame before useEffect runs.
  const activeLocal = prQuery !== null && localCwd !== null && activePrPort !== null;
  const wasActiveLocalRef = useRef(false);
  const justReopened = activeLocal && !wasActiveLocalRef.current;
  wasActiveLocalRef.current = activeLocal;

  // ratchet-allow react-effect-hooks -- debounces host PR searches, runs 1 silent network retry, delays loading indicator past 300ms, and cancels stale responses
  useEffect(() => {
    if (pullRequests !== undefined || prQuery === null || !localCwd || !activePrPort) {
      setPrResult((prev) => (prev === INITIAL_PR_STATE ? prev : INITIAL_PR_STATE));
      setRetryRequest((prev) => (prev.nonce === 0 ? prev : { nonce: 0, epoch: -1 }));
      return;
    }
    let cancelled = false;
    const isManualRetry = retryRequest.nonce > 0 && retryRequest.epoch === queryEpoch;

    setPrResult((prev) => ({
      key: prKey,
      cwd: localCwd,
      items: prev.cwd === localCwd ? prev.items : [],
      itemsQuery: prev.cwd === localCwd ? prev.itemsQuery : prQuery,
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
          cwd: localCwd,
          ...(prQuery && !numeric ? { query: prQuery } : {}),
          state: "all",
          involvement: "all",
          limit: 20,
        });
        if (cancelled) return;
        let items = page.items;
        if (
          numeric &&
          Number.isSafeInteger(Number(prQuery)) &&
          page.host.trim().length > 0 &&
          page.repository.trim().length > 0 &&
          !items.some((item) => item.number === Number(prQuery))
        ) {
          try {
            const exact = await activePrPort.getPullRequest({
              cwd: localCwd,
              pullRequest: { host: page.host, repository: page.repository, number: Number(prQuery) },
            });
            items = [exact.summary, ...items];
          } catch (error) {
            if (!isPullRequestNotFoundError(error)) throw error;
          }
        }
        if (cancelled) return;
        clearTimeout(loadingTimer);
        setPrResult({
          key: prKey,
          cwd: localCwd,
          itemsQuery: prQuery,
          inFlight: false,
          showSearching: false,
          retrying: false,
          items: items.map((item) => ({
            number: item.number,
            title: item.title,
            url: item.url,
            state:
              item.isDraft && item.state === "open"
                ? "draft"
                : (item.state as "open" | "merged" | "closed"),
          })),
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
          cwd: localCwd,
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
  }, [activePrPort, localCwd, prKey, prQuery, pullRequests, queryEpoch, retryRequest]);

  const matchedState: PrSearchState = !activeLocal
    ? INITIAL_PR_STATE
    : !justReopened && prResult.key === prKey
      ? prResult
      : {
          key: prKey,
          cwd: localCwd,
          items: !justReopened && prResult.cwd === localCwd ? prResult.items : [],
          itemsQuery: !justReopened && prResult.cwd === localCwd ? prResult.itemsQuery : (prQuery ?? ""),
          inFlight: true,
          showSearching: false,
          retrying: false,
        };

  const error =
    matchedState.errorCategory !== undefined
      ? webT(PR_ERROR_TRANSLATION_KEY[matchedState.errorCategory], undefined, locale)
      : undefined;

  const effectivePullRequests =
    pullRequests !== undefined
      ? pullRequests
      : pullRequestScope.kind === "local"
        ? matchedState.items
        : [];

  return {
    activePrPort,
    prQuery,
    currentPr: {
      items: matchedState.items,
      itemsQuery: pullRequests !== undefined ? (prQuery ?? "") : matchedState.itemsQuery,
      inFlight: matchedState.inFlight,
      showSearching: matchedState.showSearching,
      retrying: matchedState.retrying,
      quietPending: matchedState.inFlight && !matchedState.showSearching && !matchedState.retrying && error === undefined,
      error,
      retry: retryRef.current,
    },
    effectivePullRequests,
  };
}

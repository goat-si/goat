import {
  editHeldPullRequestListEntries,
  pullRequestHostAnswer,
  pullRequestPendingEditsFor,
} from "@goat2/client-runtime/state/pull-requests";
import { useQueryGenerations } from "../../persistence/pairedDisplayCache";
import { queryDenied } from "../../persistence/queryDenied";
import { RegistryContext, useAtomMount, useAtomSubscribe, useAtomValue } from "@effect/atom-react";
import { executeAtomQuery, squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId, PullRequestListInput } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";
import { use, useCallback, useMemo, useRef, useState, useLayoutEffect } from "react";
import { environmentCatalog } from "../../connection/catalog";
import {
  composerPullRequests,
  cachedPullRequestList,
  pullRequestListPagesFamily as pagesFamily,
  pullRequestListStatsFamily as statsFamily,
} from "../../state/pull-requests";
import {
  appendPullRequestListPage,
  mergeEnvironmentPullRequestPages,
  nextPullRequestListInput,
  pullRequestListHead,
  patchPullRequestListEntry,
  pullRequestStatOf,
  withShownPullRequestStats,
  retainPullRequestStatsAnswers,
  scopedPullRequestListKey,
  pullRequestListErrorMessages,
  type EnvironmentPullRequestListEntry,
} from "./pullRequestList";

type ListTarget = { readonly cacheOnly?: boolean; readonly environmentId: EnvironmentId; readonly input: PullRequestListInput };
const sourcesFamily = Atom.family((key: string) => {
  const [targets, owners]: [ListTarget[], string] = JSON.parse(key);
  return Atom.make((get) =>
    targets.map(({ cacheOnly, ...target }) => {
      const result = cacheOnly ? get(cachedPullRequestList(JSON.stringify({ ...target, owners }))) : get(composerPullRequests.list(target));
      const denied = result._tag === "Failure" && queryDenied(Cause.squash(result.cause));
      const head = denied ? null : Option.getOrNull(AsyncResult.value(
        cacheOnly ? result : get(pullRequestHostAnswer(composerPullRequests.list(target))),
      ));
      const cached = denied || cacheOnly ? null : get(pagesFamily(JSON.stringify(target)));
      return {
        target,
        cacheOnly,
        result,
        pages: (() => {
          const pages = head ? pullRequestListHead(cached, head) : cached;
          return pages === null
            ? null
            : {
                ...pages,
                entries: editHeldPullRequestListEntries(target.input, pages.entries, (entry) =>
                  get(pullRequestPendingEditsFor(target.environmentId, entry)),
                ),
              };
        })(),
        stats: get(statsFamily(target.environmentId)),
      };
    }),
  );
});

const sessionsFamily = Atom.family((scopeKey: string) =>
  Atom.make((get) =>
    (JSON.parse(scopeKey) as readonly ListTarget[])
      .map(({ environmentId }) => get(environmentCatalog.sessionGenerationAtom(environmentId)))
      .join(),
  ),
);

export function usePullRequestList(
  targets: readonly ListTarget[],
  environmentLabels: ReadonlyMap<EnvironmentId, string>,
) {
  const registry = use(RegistryContext);
  const scopeKey = JSON.stringify(targets);
  const activeScope = useRef(scopeKey);
  const owners = useQueryGenerations(targets.map((target) => target.environmentId));
  const sources = useAtomValue(sourcesFamily(JSON.stringify([targets, owners])));
  const requests = useRef<{
    page?: AbortController;
    refresh?: AbortController;
    error?: string | null;
    failedKind?: "page" | "refresh" | null;
  }>({});
  const [loading, setLoading] = useState({
    key: scopeKey,
    page: false,
    refresh: false,
    error: null as string | null,
  });
  const state = loading.key === scopeKey ? loading : { page: false, refresh: false, error: null };
  useLayoutEffect(() => {
    activeScope.current = scopeKey;
    return () => {
      requests.current.page?.abort();
      requests.current.refresh?.abort();
      requests.current = {};
    };
  }, [scopeKey, activeScope, owners]);

  const loadMore = useCallback(
    async (retry = false) => {
      if (
        activeScope.current !== scopeKey ||
        requests.current.page ||
        requests.current.refresh ||
        (!retry && requests.current.failedKind === "page")
      )
        return;
      const continuations = targets.filter((target) => !target.cacheOnly).flatMap((target) => {
        const pagesAtom = pagesFamily(JSON.stringify(target));
        const head = Option.getOrNull(
          AsyncResult.value(registry.get(pullRequestHostAnswer(composerPullRequests.list(target)))),
        );
        const recorded = registry.get(pagesAtom);
        const pages = head ? pullRequestListHead(recorded, head) : recorded;
        const input = pages && nextPullRequestListInput(pages, target.input);
        return pages && input ? [{ target, pagesAtom, pages, input }] : [];
      });
      if (!continuations.length) return;
      const controller = new AbortController();
      requests.current.page = controller;
      requests.current.error = null;
      requests.current.failedKind = null;
      setLoading({ key: scopeKey, page: true, refresh: false, error: null });
      const responses = await Promise.allSettled(
        continuations.map(async ({ target, pagesAtom, pages, input }) => {
          const response = await executeAtomQuery(
            registry,
            pullRequestHostAnswer(composerPullRequests.list({ ...target, input })),
            {
              signal: controller.signal,
              refresh: retry,
              reportFailure: false,
            },
          );
          if (controller.signal.aborted || activeScope.current !== scopeKey) return;
          if (response._tag === "Failure") throw squashAtomCommandFailure(response);
          if (response.value.errors.length)
            throw new Error(response.value.errors.map((error) => error.message).join("\n"));
          const next = appendPullRequestListPage(
            registry.get(pagesAtom) ?? pages,
            response.value,
            input,
          );
          registry.set(pagesAtom, next);
          if (
            input.cursors &&
            Object.keys(next.nextCursors).length &&
            JSON.stringify(Object.entries(input.cursors).sort()) ===
              JSON.stringify(Object.entries(next.nextCursors).sort())
          )
            throw new Error("Couldn't advance the list. Try again.");
        }),
      );
      if (requests.current.page === controller) delete requests.current.page;
      if (!controller.signal.aborted && activeScope.current === scopeKey) {
        const error = requestErrors(responses);
        requests.current.error = error;
        requests.current.failedKind = error === null ? null : "page";
        setLoading({ key: scopeKey, page: false, refresh: false, error });
      }
    },
    [targets, registry, scopeKey, activeScope],
  );

  const onRefresh = async () => {
    if (activeScope.current !== scopeKey || !targets.length || requests.current.refresh) return;
    requests.current.page?.abort();
    delete requests.current.page;
    const controller = new AbortController();
    requests.current.refresh = controller;
    requests.current.error = null;
    requests.current.failedKind = null;
    setLoading({ key: scopeKey, page: false, refresh: true, error: null });
    const responses = await Promise.allSettled(
      targets.filter((target) => !target.cacheOnly).map(async (target) => {
        await composerPullRequests.invalidate.run(registry, {
          environmentId: target.environmentId,
          input: {},
        });
        if (controller.signal.aborted) return;
        const response = await executeAtomQuery(
          registry,
          pullRequestHostAnswer(composerPullRequests.list(target)),
          {
            refresh: true,
            signal: controller.signal,
            reportFailure: false,
          },
        );
        if (controller.signal.aborted || activeScope.current !== scopeKey) return;
        if (response._tag === "Failure") throw squashAtomCommandFailure(response);
        registry.set(
          pagesFamily(JSON.stringify(target)),
          pullRequestListHead(null, response.value),
        );
      }),
    );
    if (requests.current.refresh === controller) delete requests.current.refresh;
    if (!controller.signal.aborted && activeScope.current === scopeKey) {
      const error = requestErrors(responses);
      requests.current.error = error;
      requests.current.failedKind = error === null ? null : "refresh";
      setLoading({ key: scopeKey, page: false, refresh: false, error: null });
    }
  };

  // A listener needs a mounted atom to follow newly established sessions.
  useAtomMount(sessionsFamily(scopeKey));
  useAtomSubscribe(sessionsFamily(scopeKey), () => {
    if (activeScope.current !== scopeKey || requests.current.refresh || requests.current.page)
      return;
    if (requests.current.failedKind === "page") void loadMore(true);
    else if (requests.current.failedKind === "refresh") void onRefresh();
  });

  const data = useMemo(
    () =>
      mergeEnvironmentPullRequestPages(
        sources.flatMap(({ target, pages, stats }) =>
          pages
            ? [
                {
                  environmentId: target.environmentId,
                  pages: {
                    ...pages,
                    entries: pages.entries.map((entry) => {
                      const stat = pullRequestStatOf(stats.stats, entry);
                      return stat
                        ? { ...entry, additions: stat.additions, deletions: stat.deletions }
                        : entry;
                    }),
                  },
                },
              ]
            : [],
        ),
      ),
    [sources],
  );
  const [visible, setVisible] = useState<{
    key: string;
    rows: readonly EnvironmentPullRequestListEntry[];
  }>({ key: scopeKey, rows: [] });
  const onViewableItemsChanged = useCallback(
    ({
      viewableItems,
    }: {
      viewableItems: readonly { item: EnvironmentPullRequestListEntry; isViewable: boolean }[];
    }) => {
      const rows = viewableItems.filter((token) => token.isViewable).map((token) => token.item);
      setVisible((previous) =>
        previous.key === scopeKey &&
        previous.rows.map(scopedPullRequestListKey).join() ===
          rows.map(scopedPullRequestListKey).join()
          ? previous
          : { key: scopeKey, rows },
      );
    },
    [scopeKey],
  );
  const visibleRows =
    visible.key === scopeKey && visible.rows.length ? visible.rows : data.entries.slice(0, 8);
  const baseRows = new Map(data.entries.map((entry) => [scopedPullRequestListKey(entry), entry]));
  const statsKey = JSON.stringify(
    targets.filter((target) => !target.cacheOnly).flatMap(({ environmentId }) => {
      const refs = visibleRows
        .filter((row) => {
          const base = baseRows.get(scopedPullRequestListKey(row));
          return base?.environmentId === environmentId && base.additions + base.deletions === 0;
        })
        .map(({ projectId, host, repository, number }) => ({
          projectId,
          host,
          repository,
          number,
        }));
      return refs.length ? [{ environmentId, input: { refs } }] : [];
    }),
  );
  const statsAtom = useMemo(() => {
    const queries: readonly Parameters<typeof composerPullRequests.listStats>[0][] =
      JSON.parse(statsKey);
    return Atom.make((get) =>
      queries.map((target) => ({
        environmentId: target.environmentId,
        result: get(composerPullRequests.listStats(target)),
      })),
    );
  }, [statsKey]);
  const counts = useAtomValue(statsAtom);
  const answered = () =>
    counts.map(({ environmentId, result }) => ({
      environmentId,
      stats: Option.getOrNull(AsyncResult.value(result))?.stats ?? null,
    }));
  const [shown, setShown] = useState(() => ({
    counts,
    answers: retainPullRequestStatsAnswers(answered(), []),
  }));
  if (shown.counts !== counts)
    setShown({ counts, answers: retainPullRequestStatsAnswers(answered(), shown.answers) });
  const entries = useMemo(
    () =>
      withShownPullRequestStats(
        data.entries,
        shown.answers,
        new Map(sources.map(({ target, stats }) => [target.environmentId, stats])),
      ),
    [data.entries, shown.answers, sources],
  );

  const updateEntry = useCallback(
    (entry: EnvironmentPullRequestListEntry, patch: Partial<EnvironmentPullRequestListEntry>) => {
      const target = targets.find((target) => target.environmentId === entry.environmentId);
      if (!target || target.cacheOnly) return;
      const pagesAtom = pagesFamily(JSON.stringify(target));
      const head = Option.getOrNull(
        AsyncResult.value(registry.get(pullRequestHostAnswer(composerPullRequests.list(target)))),
      );
      const patched = patchPullRequestListEntry(
        registry.get(pagesAtom),
        head,
        entry,
        patch,
        Date.now(),
      );
      if (patched) registry.set(pagesAtom, patched);
      registry.refresh(pullRequestHostAnswer(composerPullRequests.list(target)));
    },
    [registry, targets],
  );
  const errors = useMemo(
    () =>
      sources.flatMap(({ target, result }) => {
        if (result._tag !== "Failure") return [];
        const cause = Cause.squash(result.cause);
        const unreachable =
          typeof cause === "object" &&
          cause !== null &&
          "_tag" in cause &&
          (cause._tag === "EnvironmentRpcUnavailableError" ||
            (cause._tag === "ConnectionTransientError" &&
              "reason" in cause &&
              (cause.reason === "network" ||
                cause.reason === "timeout" ||
                cause.reason === "transport" ||
                cause.reason === "endpoint-unavailable" ||
                cause.reason === "relay-unavailable" ||
                cause.reason === "host-unreachable")));
        return [
          {
            environmentId: target.environmentId,
            projectTitle: "",
            message: cause instanceof Error ? cause.message : "Couldn't load pull requests.",
            ...(unreachable ? { unreachable: true as const } : {}),
          },
        ];
      }),
    [sources],
  );
  const listing = useMemo(
    () => ({ ...data, entries, errors: [...data.errors, ...errors] }),
    [data, entries, errors],
  );
  return {
    data: listing,
    entries,
    error: pullRequestListErrorMessages(errors, environmentLabels, false).join("\n") || null,
    isPending: sources.some(({ result }) => result.waiting) && !data.entries.length,
    continued: data.continued,
    loadMore,
    onRefresh,
    onViewableItemsChanged,
    updateEntry,
    refreshing: state.refresh,
    loadingMore: state.page,
    loadMoreError: state.error,
    hasMore: sources.some(
      ({ pages, target, cacheOnly }) => !cacheOnly && pages && nextPullRequestListInput(pages, target.input),
    ),
  };
}

function requestErrors(results: readonly PromiseSettledResult<unknown>[]) {
  return (
    results
      .flatMap((result) =>
        result.status === "rejected"
          ? [
              result.reason instanceof Error
                ? result.reason.message
                : "Couldn't load pull requests.",
            ]
          : [],
      )
      .join("\n") || null
  );
}

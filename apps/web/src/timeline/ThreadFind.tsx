// P5-U: v1's find UI over GOAT 2's paged projection + host-side single-thread find.
// Text extraction follows apps/server/src/orchestration-v2/ThreadFind.ts:80-147 @ 916b5ccc1b2.
import { useEffect, useEffectEvent, useRef, useState, type ReactNode } from "react";
import type { OrchestrationV2ProjectedTurnItem, RunId } from "@goat2/contracts";
import type { ThreadFindMatchCoord } from "@goat2/contracts-rs";
import type { InlineSkill } from "../composer/inlineSkills.ts";
import { searchableMessageSegments, searchablePlanSegments } from "@goat2/shared/threadFindText";
import { countThreadSearchOccurrences } from "./threadSearchOccurrences";
import { ThreadFindBar } from "../components/chat/ThreadFindBar.tsx";
import { Button } from "../components/ui/button";
import { TextSearchIcon } from "../components/solar";
import { useWebT } from "../i18n/index.ts";
import { openHistorySearch } from "../historySearch/historySearch.ts";
import { ThreadFindTimelineContext } from "../components/chat/ThreadFindProvider.tsx";
import { closeThreadFind, setThreadFindQuery, useThreadFindStore } from "../components/chat/threadFindStore.ts";
import { stepThreadFindIndex } from "../components/chat/threadFind.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { qualifyHistoryId, qualifyHistoryItemId, qualifyHistoryMessageId } from "./projectThread.ts";

const HOST_FIND_DEBOUNCE_MS = 120;

export interface HostThreadFindResult {
  readonly matches: ReadonlyArray<ThreadFindMatchCoord>;
  readonly total: number;
  readonly truncated?: boolean | undefined;
  readonly incomplete?: boolean | undefined;
  readonly scannedThroughSeq: number;
}

export interface MergedThreadFindMatch {
  readonly entryId: string;
  /** Alternative qualified item id (for unloaded proposed_plan rows in composed fork timelines). */
  readonly altEntryId?: string | undefined;
  readonly runId: RunId | null;
  readonly occurrence: number;
  readonly seq?: number | undefined;
  readonly sourceThreadId?: string | undefined;
  readonly loaded: boolean;
}

function projectedEntryId(entry: OrchestrationV2ProjectedTurnItem): string {
  const { item } = entry;
  return item.type === "user_message" || item.type === "assistant_message" ? item.messageId : item.id;
}

export function findProjectedMatches(
  items: readonly OrchestrationV2ProjectedTurnItem[],
  query: string,
  cwd?: string,
  skills?: readonly InlineSkill[],
) {
  if (!query.trim()) return [];
  const foldedAnswers = new Set(items.flatMap(({ item }) => item.type === "user_input_request" && item.questionAnswer ? [`async-answer:${item.questionAnswer.requestId}`] : []));
  return items.flatMap(({ item }) => {
    if (item.type === "user_message" && foldedAnswers.has(item.messageId)) return [];
    const segments = item.type === "proposed_plan" ? searchablePlanSegments(item.markdown, cwd)
      : item.type === "user_message" || item.type === "assistant_message" ? searchableMessageSegments({ role: item.type === "user_message" ? "user" : "assistant", text: item.text, streaming: item.type === "assistant_message" && item.streaming, context: item.type === "user_message" ? item.context : undefined }, cwd, skills) ?? [] : [];
    const count = segments.reduce((n, text) => n + countThreadSearchOccurrences(text, query), 0);
    const entryId = item.type === "user_message" || item.type === "assistant_message" ? item.messageId : item.id;
    return Array.from({ length: count }, (_, occurrence) => ({ entryId, runId: item.runId, occurrence }));
  });
}

/**
 * Merges host-scanned unloaded match coordinates (older pages, inherited fork ancestry, folded turns)
 * with DOM-exact matches from currently loaded timeline items. Loaded items always win for their own
 * `entryId` so highlights and occurrence ordinals match rendered markdown, inline skills, and live streaming.
 */
export function mergeThreadFindMatches(input: {
  readonly items: readonly OrchestrationV2ProjectedTurnItem[];
  readonly loadedMatches: ReturnType<typeof findProjectedMatches>;
  readonly hostResult: HostThreadFindResult | null;
  readonly oldestLoadedSeq?: number | undefined;
  readonly foldedTurns?: ReadonlyArray<{ readonly runId: string }> | undefined;
  /** When the timeline is composed with inherited fork history, own/ancestor coords are qualified identically to `composeGoat2History`. */
  readonly composedThreadId?: string | undefined;
}): { readonly matches: readonly MergedThreadFindMatch[]; readonly total: number } {
  const loaded: MergedThreadFindMatch[] = input.loadedMatches.map((m) => ({
    entryId: m.entryId,
    runId: m.runId,
    occurrence: m.occurrence,
    loaded: true,
  }));
  const host = input.hostResult;
  if (!host) return { matches: loaded, total: loaded.length };

  const loadedEntryIds = new Set(input.items.map(projectedEntryId));
  const foldedRunIds = new Set((input.foldedTurns ?? []).map((t) => t.runId));
  const beforeLoaded: MergedThreadFindMatch[] = [];
  const foldedByRun = new Map<string, MergedThreadFindMatch[]>();

  for (const coord of host.matches) {
    const rawRunId = coord.runId ?? null;
    const ownerThreadId = coord.sourceThreadId ?? input.composedThreadId;
    const qualifiedMsgId = ownerThreadId !== undefined ? qualifyHistoryMessageId(ownerThreadId, coord.entryId, rawRunId) : coord.entryId;
    const qualifiedItemId = ownerThreadId !== undefined ? qualifyHistoryItemId(ownerThreadId, coord.entryId, rawRunId) : coord.entryId;
    if (loadedEntryIds.has(coord.entryId) || loadedEntryIds.has(qualifiedMsgId) || loadedEntryIds.has(qualifiedItemId)) {
      continue;
    }
    const isInherited = coord.sourceThreadId !== undefined;
    const isOlder = input.oldestLoadedSeq === undefined || coord.seq < input.oldestLoadedSeq;
    const qualifiedRunId = ownerThreadId !== undefined && rawRunId !== null ? qualifyHistoryId(ownerThreadId, rawRunId) : rawRunId;
    const isFolded = !isInherited && !isOlder && rawRunId !== null && (foldedRunIds.has(rawRunId) || (qualifiedRunId !== null && foldedRunIds.has(qualifiedRunId)));
    if (!isInherited && !isOlder && !isFolded) continue;
    const mapped: MergedThreadFindMatch = {
      entryId: qualifiedMsgId,
      ...(qualifiedItemId !== qualifiedMsgId ? { altEntryId: qualifiedItemId } : {}),
      runId: qualifiedRunId as RunId | null,
      occurrence: coord.occurrence,
      seq: coord.seq,
      sourceThreadId: coord.sourceThreadId,
      loaded: false,
    };
    if (isInherited || isOlder) {
      beforeLoaded.push(mapped);
    } else if (rawRunId !== null) {
      const key = foldedRunIds.has(rawRunId) ? rawRunId : (qualifiedRunId ?? rawRunId);
      const bucket = foldedByRun.get(key);
      if (bucket) bucket.push(mapped);
      else foldedByRun.set(key, [mapped]);
    }
  }

  // Interleave unloaded folded-turn matches in chronological order before the first loaded match
  // belonging to a later turn, or directly after `beforeLoaded` when no loaded run precedes them.
  const combined: MergedThreadFindMatch[] = [...beforeLoaded];
  if (foldedByRun.size > 0) {
    const orderedFolded = (input.foldedTurns ?? []).filter((t) => foldedByRun.has(t.runId));
    const insertedRuns = new Set<string>();
    for (const match of loaded) {
      if (match.runId !== null) {
        const idx = orderedFolded.findIndex((t) => t.runId === match.runId);
        if (idx >= 0) {
          for (let i = 0; i <= idx; i += 1) {
            const turn = orderedFolded[i];
            if (turn && !insertedRuns.has(turn.runId)) {
              insertedRuns.add(turn.runId);
              combined.push(...(foldedByRun.get(turn.runId) ?? []));
            }
          }
        }
      }
      combined.push(match);
    }
    for (const turn of orderedFolded) {
      if (!insertedRuns.has(turn.runId)) {
        combined.push(...(foldedByRun.get(turn.runId) ?? []));
      }
    }
  } else {
    combined.push(...loaded);
  }

  return { matches: combined, total: combined.length };
}

function isHostFindUnsupportedError(err: unknown): boolean {
  const code = typeof err === "object" && err !== null && "code" in err ? (err as { code?: unknown }).code : undefined;
  return code === "unsupported" || code === "remote_outdated" || code === "bad_frame";
}

function isHostFindAbortedError(err: unknown): boolean {
  const code = typeof err === "object" && err !== null && "code" in err ? (err as { code?: unknown }).code : undefined;
  return code === "aborted";
}

interface HostFindState {
  readonly key: string | null;
  readonly status: "idle" | "loading" | "ready" | "error" | "unsupported";
  readonly result: HostThreadFindResult | null;
}

const IDLE_HOST_FIND: HostFindState = { key: null, status: "idle", result: null };

export function ThreadFind({
  enabled,
  threadKey,
  historyThreadId = null,
  items,
  cwd,
  skills,
  hasOlder,
  loading,
  pageError,
  onLoadOlder,
  onLoadOlderBatch,
  onExpandFoldedTurn,
  onFindInThread,
  foldedTurns,
  oldestLoadedSeq,
  composedThreadId,
  connected,
  children,
}: {
  enabled: boolean;
  threadKey: string;
  items: readonly OrchestrationV2ProjectedTurnItem[];
  cwd?: string | undefined;
  /** This machine's id of the thread, for W4-1 history search from the bar (null: another machine's thread, no button). */
  historyThreadId?: string | null | undefined;
  skills?: readonly InlineSkill[] | undefined;
  hasOlder: boolean;
  loading: boolean;
  pageError: string | null;
  onLoadOlder: () => void;
  /** Faster batch page load (up to 500 lines) used ONLY on demand when stepping to an unloaded match. */
  onLoadOlderBatch?: (() => void) | undefined;
  /** Expands one specific folded turn on demand when stepping to a match inside it. */
  onExpandFoldedTurn?: ((runId: string) => void) | undefined;
  /** Host-side single-thread find (null/undefined on older hosts or standalone tests). */
  onFindInThread?: ((query: string, signal: AbortSignal) => Promise<HostThreadFindResult>) | null | undefined;
  foldedTurns?: ReadonlyArray<{ readonly runId: string }> | undefined;
  oldestLoadedSeq?: number | undefined;
  composedThreadId?: string | undefined;
  connected: boolean;
  children: ReactNode;
}) {
  const tr = useWebT();
  const stored = useThreadFindStore();
  const open = enabled && stored.threadKey === threadKey;
  const query = open ? stored.query : "";
  const trimmedQuery = query.trim();
  const [selected, setSelected] = useState<{ entryId: string; altEntryId?: string | undefined; occurrence: number; userNavigated: boolean } | null>(null);
  const [navigationId, setNavigationId] = useState(0);
  const [hostFind, setHostFind] = useState<HostFindState>(IDLE_HOST_FIND);
  const [retryNonce, setRetryNonce] = useState(0);
  const onDemandCursorRef = useRef<string | null>(null);
  const hostReqRef = useRef<{ key: string; controller: AbortController; timer: number } | null>(null);

  // A new focus request or another thread drops the selected match, in the render that sees it.
  const selectionScope = `${stored.focusRequestId}\0${threadKey}`;
  const [selectedScope, setSelectedScope] = useState(selectionScope);
  if (selectedScope !== selectionScope) {
    setSelectedScope(selectionScope);
    setSelected(null);
  }

  const hostQueryKey = open && trimmedQuery ? `${threadKey}\0${query}\0${retryNonce}` : null;
  const activeHostResult = hostQueryKey !== null && hostFind.key === hostQueryKey && hostFind.status === "ready" ? hostFind.result : null;
  const hostUnsupported = !onFindInThread || (hostFind.key === hostQueryKey && hostFind.status === "unsupported");
  const hostLoading = Boolean(onFindInThread) && hostQueryKey !== null && connected && !hostUnsupported && (hostFind.key !== hostQueryKey || hostFind.status === "loading");
  const hostFailed = hostQueryKey !== null && hostFind.key === hostQueryKey && hostFind.status === "error";

  const loadedMatches = findProjectedMatches(items, query, cwd, skills);
  const { matches, total } = mergeThreadFindMatches({
    items,
    loadedMatches,
    hostResult: activeHostResult,
    oldestLoadedSeq,
    foldedTurns,
    composedThreadId,
  });

  // Resolve active index while anchoring `selected` by identity (including altEntryId for composed plans)
  // so live updates or older pages never jump selection.
  let index = 0;
  if (selected) {
    const matchesEntry = (m: MergedThreadFindMatch) =>
      m.entryId === selected.entryId ||
      (selected.altEntryId !== undefined && m.entryId === selected.altEntryId);
    const exact = matches.findIndex((m) => matchesEntry(m) && m.occurrence === selected.occurrence);
    if (exact >= 0) index = exact;
    else {
      const sameEntry = matches.findIndex(matchesEntry);
      index = sameEntry >= 0 ? sameEntry : 0;
    }
  } else if (stored.start) {
    const direct = matches.findIndex((m) => m.entryId === stored.start?.entryId && m.occurrence >= (stored.start?.occurrence ?? 0));
    index = direct >= 0 ? direct : initialFindIndex(items, matches, stored.start);
  } else {
    const firstLoaded = matches.findIndex((m) => m.loaded);
    index = firstLoaded >= 0 ? firstLoaded : 0;
  }

  const startResolved = !stored.start || !hasOlder || findStartAnchor(items, stored.start) >= 0 || matches.some((m) => m.entryId === stored.start?.entryId);
  const opening = selected || selectedScope !== selectionScope || !startResolved ? undefined : matches[index];
  if (opening) {
    setSelected({ entryId: opening.entryId, altEntryId: opening.altEntryId, occurrence: opening.occurrence, userNavigated: Boolean(stored.start && opening.entryId === stored.start.entryId) });
  }

  const activeMatch = matches[index] ?? null;
  const wantOnDemandLoad = Boolean(
    open &&
    trimmedQuery &&
    connected &&
    activeMatch &&
    !activeMatch.loaded &&
    (selected?.userNavigated || (stored.start !== undefined && activeMatch.entryId === stored.start.entryId)),
  );
  const foldedRunForActive = wantOnDemandLoad && activeMatch?.runId && foldedTurns?.some((t) => t.runId === activeMatch.runId) ? activeMatch.runId : null;
  const activeTargetSeqPassed =
    activeMatch?.sourceThreadId === undefined &&
    activeMatch?.seq !== undefined &&
    oldestLoadedSeq !== undefined &&
    oldestLoadedSeq <= activeMatch.seq;
  const needsOlderPageForActive = wantOnDemandLoad && !foldedRunForActive && hasOlder && !activeTargetSeqPassed;
  // Also allow on-demand loading when opened via History Search (`stored.start`, e.g. raw input_id) on any host,
  // bounded by `hasOlder`, until the start anchor appears in loaded items.
  const needsStartPageForAnchor = Boolean(
    open && trimmedQuery && connected && stored.start && hasOlder && findStartAnchor(items, stored.start) < 0 && !matches.some((m) => m.entryId === stored.start?.entryId),
  );

  const runHostFind = useEffectEvent((q: string, signal: AbortSignal) => onFindInThread?.(q, signal));
  const triggerLoadOlder = useEffectEvent(() => (onLoadOlderBatch ?? onLoadOlder)());
  const triggerExpandFold = useEffectEvent((runId: string) => onExpandFoldedTurn?.(runId));
  const hasHostFind = Boolean(onFindInThread);

  const cancelPendingHostFind = () => {
    const current = hostReqRef.current;
    if (!current) return;
    window.clearTimeout(current.timer);
    current.controller.abort();
    hostReqRef.current = null;
  };

  // Single coordinated effect: (1) debounced host-side find scan (stored in hostReqRef so unrelated
  // state updates like loading/stepping never abort or double-fire it), (2) on-demand page/fold load
  // ONLY when navigating to an unloaded match (never an unbounded auto-load loop on Cmd+F open).
  useEffect(() => {
    if (!open || !trimmedQuery) {
      onDemandCursorRef.current = null;
      cancelPendingHostFind();
      return;
    }
    if ((needsOlderPageForActive || needsStartPageForAnchor) && !loading && !pageError && connected) {
      const cursorKey = `${activeMatch?.entryId ?? stored.start?.entryId ?? ""}:${oldestLoadedSeq ?? "none"}`;
      if (onDemandCursorRef.current !== cursorKey) {
        onDemandCursorRef.current = cursorKey;
        triggerLoadOlder();
      }
    } else if (foldedRunForActive && onExpandFoldedTurn && !loading && !pageError && connected) {
      const cursorKey = `fold:${foldedRunForActive}`;
      if (onDemandCursorRef.current !== cursorKey) {
        onDemandCursorRef.current = cursorKey;
        triggerExpandFold(foldedRunForActive);
      }
    }

    if (!hasHostFind || !connected || !hostQueryKey) {
      cancelPendingHostFind();
      return;
    }
    if (hostReqRef.current && hostReqRef.current.key !== hostQueryKey) {
      cancelPendingHostFind();
    }
    if (hostReqRef.current?.key === hostQueryKey || (hostFind.key === hostQueryKey && hostFind.status !== "loading")) {
      return;
    }

    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      if (controller.signal.aborted) return;
      setHostFind({ key: hostQueryKey, status: "loading", result: null });
      const promise = runHostFind(query, controller.signal);
      if (!promise) return;
      void promise.then(
        (result) => {
          if (hostReqRef.current?.key === hostQueryKey) hostReqRef.current = null;
          if (!controller.signal.aborted) {
            setHostFind({ key: hostQueryKey, status: "ready", result });
          }
        },
        (err: unknown) => {
          if (hostReqRef.current?.key === hostQueryKey) hostReqRef.current = null;
          if (controller.signal.aborted || isHostFindAbortedError(err)) return;
          if (isHostFindUnsupportedError(err)) {
            setHostFind({ key: hostQueryKey, status: "unsupported", result: null });
            return;
          }
          setHostFind({ key: hostQueryKey, status: "error", result: null });
        },
      );
    }, HOST_FIND_DEBOUNCE_MS);
    hostReqRef.current = { key: hostQueryKey, controller, timer };
  }, [
    open,
    query,
    trimmedQuery,
    connected,
    hostQueryKey,
    hostFind.key,
    hasHostFind,
    stored.start,
    needsOlderPageForActive,
    needsStartPageForAnchor,
    foldedRunForActive,
    activeMatch?.entryId,
    oldestLoadedSeq,
    loading,
    pageError,
  ]);

  // Escape inside a dialog (history search opened from the bar), menu or popover closes that first; the bar stays for the next Escape.
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (
        e.key === "Escape" &&
        !isImeComposingEvent(e) &&
        !(
          e.target instanceof Element &&
          e.target.closest('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"], [data-slot="popover-popup"], [data-slot="menu-popup"], [data-slot="select-popup"]')
        )
      ) {
        e.preventDefault();
        e.stopPropagation();
        closeThreadFind();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      cancelPendingHostFind();
    };
  }, [open]);

  const error = Boolean(trimmedQuery) && (hostFailed || (Boolean(pageError) && (wantOnDemandLoad || needsStartPageForAnchor)));
  const counting = Boolean(trimmedQuery) && hostLoading && matches.length === 0;
  const settled = !hostLoading && !error;

  const step = (delta: number) => {
    if (!matches.length) return;
    const nextMatch = matches[stepThreadFindIndex(index, matches.length, delta)];
    if (!nextMatch) return;
    onDemandCursorRef.current = null;
    setSelected({ entryId: nextMatch.entryId, altEntryId: nextMatch.altEntryId, occurrence: nextMatch.occurrence, userNavigated: true });
    setNavigationId((n) => n + 1);
  };

  const handleRetry = () => {
    onDemandCursorRef.current = null;
    if (hostFailed) {
      setRetryNonce((n) => n + 1);
      return;
    }
    (onLoadOlderBatch ?? onLoadOlder)();
  };

  const historyLabel = tr("search.history.title");
  const loadOlderLabel = tr("search.threadFind.loadOlder");
  const showManualLoadOlder = hostUnsupported && hasOlder && Boolean(trimmedQuery);
  const actions = (
    <>
      {showManualLoadOlder ? (
        <Button
          size="xs"
          variant="ghost"
          data-thread-find-load-older=""
          disabled={loading || !connected}
          onClick={() => onLoadOlder()}
        >
          {loadOlderLabel}
        </Button>
      ) : null}
      {historyThreadId === null ? null : (
        <Button
          size="icon-xs"
          variant="ghost"
          data-thread-find-history=""
          aria-label={historyLabel}
          title={historyLabel}
          onClick={() => openHistorySearch({ threadId: historyThreadId, projectId: null, query: trimmedQuery })}
        >
          <TextSearchIcon />
        </Button>
      )}
    </>
  );

  return (
    <ThreadFindTimelineContext.Provider
      value={{
        findOpen: open,
        findExpanded: open && Boolean(trimmedQuery),
        findQuery: open && trimmedQuery ? query : "",
        activeFindMatch: activeMatch ? { entryId: activeMatch.entryId, runId: activeMatch.runId, occurrence: activeMatch.occurrence } : null,
        findNavigationId: navigationId,
      }}
    >
      {children}
      <ThreadFindBar
        open={open}
        query={query}
        matchCount={total}
        counting={counting}
        status={error ? "error" : null}
        onRetry={handleRetry}
        activeIndex={index}
        navigationId={navigationId}
        settled={settled || matches.length > 0}
        focusRequestId={stored.focusRequestId}
        onQueryChange={(value) => {
          onDemandCursorRef.current = null;
          setThreadFindQuery(threadKey, value, value);
          setSelected(null);
          setNavigationId((n) => n + 1);
        }}
        onNext={() => step(1)}
        onPrevious={() => step(-1)}
        onClose={closeThreadFind}
        actions={actions}
      />
    </ThreadFindTimelineContext.Provider>
  );
}

// v1 ThreadFind.ts:153-171 selects the first occurrence at or after the viewport anchor, wrapping at the end.
export function initialFindIndex(
  items: readonly OrchestrationV2ProjectedTurnItem[],
  matches: ReadonlyArray<{ readonly entryId: string; readonly occurrence: number }>,
  start: { entryId: string; occurrence: number } | undefined,
): number {
  if (!start) return 0;
  const ids: string[] = items.map(projectedEntryId);
  const anchor = findStartAnchor(items, start);
  if (anchor < 0) return 0;
  const index = matches.findIndex((match) => {
    const position = ids.indexOf(match.entryId);
    return position > anchor || (position === anchor && match.occurrence >= start.occurrence);
  });
  return index < 0 ? 0 : index;
}

/** The position of find's start message among the loaded items, or -1 while its page is not loaded. */
function findStartAnchor(items: readonly OrchestrationV2ProjectedTurnItem[], start: { entryId: string }): number {
  return items.findIndex(({ item }) =>
    item.type === "user_message"
      ? item.messageId === start.entryId || item.id === `input:${start.entryId}`
      : item.type === "assistant_message"
        ? item.messageId === start.entryId
        : item.id === start.entryId,
  );
}

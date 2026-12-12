// P5-U: v1's find UI over GOAT 2's paged projection + host-side single-thread find.
// Text extraction follows apps/server/src/orchestration-v2/ThreadFind.ts:80-147 @ 916b5ccc1b2.
import { useEffect, useEffectEvent, useRef, useState, type ReactNode } from "react";
import type { OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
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
import type { HostThreadFindResult, MergedThreadFindMatch } from "./threadFindHostMerge.ts";

export type { HostThreadFindResult, MergedThreadFindMatch };

const HOST_FIND_DEBOUNCE_MS = 120;
const errCode = (e: unknown) => (typeof e === "object" && e !== null && "code" in e ? (e as { code?: unknown }).code : undefined);
const entryIdOf = ({ item }: OrchestrationV2ProjectedTurnItem) =>
  item.type === "user_message" || item.type === "assistant_message" ? item.messageId : item.id;

export function findProjectedMatches(
  items: readonly OrchestrationV2ProjectedTurnItem[],
  query: string,
  cwd?: string,
  skills?: readonly InlineSkill[],
) {
  if (!query.trim()) return [];
  const foldedAnswers = new Set(items.flatMap(({ item }) => item.type === "user_input_request" && item.questionAnswer ? [`async-answer:${item.questionAnswer.requestId}`] : []));
  return items.flatMap((entry) => {
    const { item } = entry;
    if (item.type === "user_message" && foldedAnswers.has(item.messageId)) return [];
    const segments = item.type === "proposed_plan" ? searchablePlanSegments(item.markdown, cwd)
      : item.type === "user_message" || item.type === "assistant_message" ? searchableMessageSegments({ role: item.type === "user_message" ? "user" : "assistant", text: item.text, streaming: item.type === "assistant_message" && item.streaming, context: item.type === "user_message" ? item.context : undefined }, cwd, skills) ?? [] : [];
    const count = segments.reduce((n, text) => n + countThreadSearchOccurrences(text, query), 0);
    const entryId = entryIdOf(entry);
    return Array.from({ length: count }, (_, occurrence) => ({ entryId, runId: item.runId, occurrence }));
  });
}

type MergeFn = (typeof import("./threadFindHostMerge.ts"))["mergeThreadFindMatches"];
type HostFindState = {
  readonly key: string | null;
  readonly status: "idle" | "loading" | "ready" | "error" | "unsupported";
  readonly result: HostThreadFindResult | null;
  readonly merge: MergeFn | null;
};
const IDLE_HOST_FIND: HostFindState = { key: null, status: "idle", result: null, merge: null };

export function ThreadFind({
  enabled, threadKey, historyThreadId = null, items, cwd, skills, hasOlder, loading, pageError,
  onLoadOlder, onLoadOlderBatch, onExpandFoldedTurn, onFindInThread, foldedTurns, oldestLoadedSeq, composedThreadId, connected, children,
}: {
  enabled: boolean; threadKey: string; items: readonly OrchestrationV2ProjectedTurnItem[]; cwd?: string | undefined;
  historyThreadId?: string | null | undefined; skills?: readonly InlineSkill[] | undefined;
  hasOlder: boolean; loading: boolean; pageError: string | null; onLoadOlder: () => void;
  onLoadOlderBatch?: (() => void) | undefined; onExpandFoldedTurn?: ((runId: string) => void) | undefined;
  onFindInThread?: ((query: string, signal: AbortSignal) => Promise<HostThreadFindResult>) | null | undefined;
  foldedTurns?: ReadonlyArray<{ readonly runId: string }> | undefined; oldestLoadedSeq?: number | undefined;
  composedThreadId?: string | undefined; connected: boolean; children: ReactNode;
}) {
  const tr = useWebT();
  const stored = useThreadFindStore();
  const open = enabled && stored.threadKey === threadKey;
  const query = open ? stored.query : "";
  const trimmed = query.trim();
  const [selected, setSelected] = useState<{ entryId: string; altEntryId?: string | undefined; occurrence: number; userNavigated: boolean } | null>(null);
  const [navigationId, setNavigationId] = useState(0);
  const [hostFind, setHostFind] = useState<HostFindState>(IDLE_HOST_FIND);
  const [retryNonce, setRetryNonce] = useState(0);
  const cursorRef = useRef<string | null>(null);
  const reqRef = useRef<{ key: string; controller: AbortController; timer: number } | null>(null);

  const selectionScope = `${stored.focusRequestId}\0${threadKey}`;
  const [selectedScope, setSelectedScope] = useState(selectionScope);
  if (selectedScope !== selectionScope) { setSelectedScope(selectionScope); setSelected(null); }

  const hostKey = open && trimmed ? `${threadKey}\0${query}\0${retryNonce}` : null;
  const hostResult = hostKey !== null && hostFind.key === hostKey && hostFind.status === "ready" ? hostFind.result : null;
  const hostUnsupported = !onFindInThread || (hostFind.key === hostKey && hostFind.status === "unsupported");
  const hostLoading = Boolean(onFindInThread) && hostKey !== null && connected && !hostUnsupported && (hostFind.key !== hostKey || hostFind.status === "loading");
  const hostFailed = hostKey !== null && hostFind.key === hostKey && hostFind.status === "error";

  const loadedMatches = findProjectedMatches(items, query, cwd, skills);
  const { matches, total } = hostResult && hostFind.merge
    ? hostFind.merge({ items, loadedMatches, hostResult, oldestLoadedSeq, foldedTurns, composedThreadId })
    : { matches: loadedMatches.map((m): MergedThreadFindMatch => ({ ...m, loaded: true })), total: loadedMatches.length };

  let index = 0;
  if (selected) {
    const hit = (m: MergedThreadFindMatch) => m.entryId === selected.entryId || (selected.altEntryId !== undefined && m.entryId === selected.altEntryId);
    const exact = matches.findIndex((m) => hit(m) && m.occurrence === selected.occurrence);
    index = exact >= 0 ? exact : Math.max(0, matches.findIndex(hit));
  } else if (stored.start) {
    const direct = matches.findIndex((m) => m.entryId === stored.start?.entryId && m.occurrence >= (stored.start?.occurrence ?? 0));
    index = direct >= 0 ? direct : initialFindIndex(items, matches, stored.start);
  } else {
    index = Math.max(0, matches.findIndex((m) => m.loaded));
  }

  const startResolved = !stored.start || !hasOlder || findStartAnchor(items, stored.start) >= 0 || matches.some((m) => m.entryId === stored.start?.entryId);
  const opening = selected || selectedScope !== selectionScope || !startResolved ? undefined : matches[index];
  if (opening) setSelected({ entryId: opening.entryId, altEntryId: opening.altEntryId, occurrence: opening.occurrence, userNavigated: Boolean(stored.start && opening.entryId === stored.start.entryId) });

  const active = matches[index] ?? null;
  const wantLoad = Boolean(open && trimmed && connected && active && !active.loaded && (selected?.userNavigated || (stored.start !== undefined && active.entryId === stored.start.entryId)));
  const foldRun = wantLoad && active?.runId && foldedTurns?.some((t) => t.runId === active.runId) ? active.runId : null;
  const passedSeq = active?.sourceThreadId === undefined && active?.seq !== undefined && oldestLoadedSeq !== undefined && oldestLoadedSeq <= active.seq;
  const needOlder = wantLoad && !foldRun && hasOlder && !passedSeq;
  const needStart = Boolean(open && trimmed && connected && stored.start && hasOlder && findStartAnchor(items, stored.start) < 0 && !matches.some((m) => m.entryId === stored.start?.entryId));

  const runHostFind = useEffectEvent((q: string, signal: AbortSignal) => onFindInThread?.(q, signal));
  const loadOlder = useEffectEvent(() => (onLoadOlderBatch ?? onLoadOlder)());
  const expandFold = useEffectEvent((runId: string) => onExpandFoldedTurn?.(runId));
  const hasHost = Boolean(onFindInThread);

  const cancelPending = () => {
    const c = reqRef.current;
    if (!c) return;
    window.clearTimeout(c.timer);
    c.controller.abort();
    reqRef.current = null;
  };

  useEffect(() => {
    if (!open || !trimmed) { cursorRef.current = null; cancelPending(); return; }
    if ((needOlder || needStart) && !loading && !pageError && connected) {
      const k = `${active?.entryId ?? stored.start?.entryId ?? ""}:${oldestLoadedSeq ?? "n"}`;
      if (cursorRef.current !== k) { cursorRef.current = k; loadOlder(); }
    } else if (foldRun && onExpandFoldedTurn && !loading && !pageError && connected) {
      const k = `f:${foldRun}`;
      if (cursorRef.current !== k) { cursorRef.current = k; expandFold(foldRun); }
    }
    if (!hasHost || !connected || !hostKey) { cancelPending(); return; }
    if (reqRef.current && reqRef.current.key !== hostKey) cancelPending();
    if (reqRef.current?.key === hostKey || (hostFind.key === hostKey && hostFind.status !== "loading")) return;

    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      if (controller.signal.aborted) return;
      setHostFind({ key: hostKey, status: "loading", result: null, merge: null });
      const p = runHostFind(query, controller.signal);
      if (!p) return;
      void Promise.all([p, import("./threadFindHostMerge.ts")]).then(
        ([result, mod]) => {
          if (reqRef.current?.key === hostKey) reqRef.current = null;
          if (!controller.signal.aborted) setHostFind({ key: hostKey, status: "ready", result, merge: mod.mergeThreadFindMatches });
        },
        (e: unknown) => {
          if (reqRef.current?.key === hostKey) reqRef.current = null;
          const code = errCode(e);
          if (controller.signal.aborted || code === "aborted") return;
          setHostFind({ key: hostKey, status: code === "unsupported" || code === "remote_outdated" || code === "bad_frame" ? "unsupported" : "error", result: null, merge: null });
        },
      );
    }, HOST_FIND_DEBOUNCE_MS);
    reqRef.current = { key: hostKey, controller, timer };
  }, [open, query, trimmed, connected, hostKey, hostFind.key, hostFind.status, hasHost, stored.start, needOlder, needStart, foldRun, active?.entryId, oldestLoadedSeq, loading, pageError]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !isImeComposingEvent(e) && !(e.target instanceof Element && e.target.closest('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"], [data-slot="popover-popup"], [data-slot="menu-popup"], [data-slot="select-popup"]'))) {
        e.preventDefault(); e.stopPropagation(); closeThreadFind();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => { window.removeEventListener("keydown", onKey, true); cancelPending(); };
  }, [open]);

  const error = Boolean(trimmed) && (hostFailed || (Boolean(pageError) && (wantLoad || needStart)));
  const step = (delta: number) => {
    const next = matches[stepThreadFindIndex(index, matches.length, delta)];
    if (!next) return;
    cursorRef.current = null;
    setSelected({ entryId: next.entryId, altEntryId: next.altEntryId, occurrence: next.occurrence, userNavigated: true });
    setNavigationId((n) => n + 1);
  };
  const historyLabel = tr("search.history.title");
  const actions = (
    <>
      {hostUnsupported && hasOlder && Boolean(trimmed) ? (
        <Button size="xs" variant="ghost" data-thread-find-load-older="" disabled={loading || !connected} onClick={() => onLoadOlder()}>
          {tr("search.threadFind.loadOlder")}
        </Button>
      ) : null}
      {historyThreadId === null ? null : (
        <Button size="icon-xs" variant="ghost" data-thread-find-history="" aria-label={historyLabel} title={historyLabel} onClick={() => openHistorySearch({ threadId: historyThreadId, projectId: null, query: trimmed })}>
          <TextSearchIcon />
        </Button>
      )}
    </>
  );

  return (
    <ThreadFindTimelineContext.Provider value={{ findOpen: open, findExpanded: open && Boolean(trimmed), findQuery: open && trimmed ? query : "", activeFindMatch: active ? { entryId: active.entryId, runId: active.runId, occurrence: active.occurrence } : null, findNavigationId: navigationId }}>
      {children}
      <ThreadFindBar
        open={open} query={query} matchCount={total} counting={Boolean(trimmed) && hostLoading && matches.length === 0}
        status={error ? "error" : null} onRetry={() => { cursorRef.current = null; if (hostFailed) setRetryNonce((n) => n + 1); else loadOlder(); }}
        activeIndex={index} navigationId={navigationId} settled={(!hostLoading && !error) || matches.length > 0}
        focusRequestId={stored.focusRequestId}
        onQueryChange={(v) => { cursorRef.current = null; setThreadFindQuery(threadKey, v, v); setSelected(null); setNavigationId((n) => n + 1); }}
        onNext={() => step(1)} onPrevious={() => step(-1)} onClose={closeThreadFind} actions={actions}
      />
    </ThreadFindTimelineContext.Provider>
  );
}

export function initialFindIndex(
  items: readonly OrchestrationV2ProjectedTurnItem[],
  matches: ReadonlyArray<{ readonly entryId: string; readonly occurrence: number }>,
  start: { entryId: string; occurrence: number } | undefined,
): number {
  if (!start) return 0;
  const ids = items.map(entryIdOf);
  const anchor = findStartAnchor(items, start);
  if (anchor < 0) return 0;
  const idx = matches.findIndex((m) => { const p = ids.indexOf(m.entryId); return p > anchor || (p === anchor && m.occurrence >= start.occurrence); });
  return idx < 0 ? 0 : idx;
}

function findStartAnchor(items: readonly OrchestrationV2ProjectedTurnItem[], start: { entryId: string }): number {
  return items.findIndex(({ item }) =>
    item.type === "user_message" ? item.messageId === start.entryId || item.id === `input:${start.entryId}`
      : item.type === "assistant_message" ? item.messageId === start.entryId : item.id === start.entryId,
  );
}

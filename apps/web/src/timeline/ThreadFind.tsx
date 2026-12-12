// P5-U: v1's find UI over GOAT 2's paged projection. Text extraction follows
// apps/server/src/orchestration-v2/ThreadFind.ts:80-147 @ 916b5ccc1b2.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { useShallow } from "zustand/react/shallow";
import { useRenderPhase } from "../lib/renderPhase.ts";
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

export function ThreadFind({ enabled, threadKey, historyThreadId = null, items, cwd, skills, hasOlder, loading, pageError, onLoadOlder, connected, children }: {
  enabled: boolean;
  threadKey: string; items: readonly OrchestrationV2ProjectedTurnItem[]; cwd?: string | undefined;
  /** This machine's id of the thread, for W4-1 history search from the bar (null: another machine's thread, no button). */
  historyThreadId?: string | null | undefined;
  skills?: readonly InlineSkill[] | undefined;
  hasOlder: boolean; loading: boolean; pageError: string | null; onLoadOlder: () => void; connected: boolean; children: ReactNode;
}) {
  const tr = useWebT();
  const stored = useThreadFindStore(useShallow((state) => ({
    threadKey: state.threadKey,
    query: state.query,
    start: state.start,
    focusRequestId: state.focusRequestId,
    requestId: state.requestId,
  })));
  const open = enabled && stored.threadKey === threadKey;
  const query = open ? stored.query : "";
  const [selected, setSelected] = useState<{ entryId: string; occurrence: number } | null>(null);
  const lastAttempt = useRef<number | null>(null);
  const [navigationId, setNavigationId] = useState(0);
  // A new focus request or another thread drops the selected match, in the render that sees it.
  const selectionScope = `${stored.focusRequestId}\0${threadKey}`;
  const [selectedScope, setSelectedScope] = useState(selectionScope);
  if (selectedScope !== selectionScope) { setSelectedScope(selectionScope); setSelected(null); }
  const matches = findProjectedMatches(items, query, cwd, skills);
  // lastAttempt is set by the load effect below and read on every render, as before this component compiled.
  const failed = useRenderPhase(() => Boolean(pageError) && lastAttempt.current === stored.requestId);
  // A closed bar forgets its load attempt (one effect with the load: both follow open).
  useEffect(() => { if (!open) { lastAttempt.current = null; return; } if (query.trim() && hasOlder && !loading && connected && !failed) { lastAttempt.current = stored.requestId; onLoadOlder(); } }, [open, query, hasOlder, loading, connected, onLoadOlder, failed, stored.requestId]);
  // Escape inside a dialog (history search opened from the bar), menu or popover closes that first; the bar stays for the next Escape.
  useEffect(() => { if (!open) return; const onKey = (e: KeyboardEvent) => { if (e.key === "Escape" && !isImeComposingEvent(e) && !(e.target instanceof Element && e.target.closest('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"], [data-slot="popover-popup"], [data-slot="menu-popup"], [data-slot="select-popup"]'))) { e.preventDefault(); e.stopPropagation(); closeThreadFind(); } }; window.addEventListener("keydown", onKey, true); return () => window.removeEventListener("keydown", onKey, true); }, [open]);
  const index = selected ? Math.max(0, matches.findIndex((match) => match.entryId === selected.entryId && match.occurrence === selected.occurrence)) : initialFindIndex(items, matches, stored.start);
  // The match find opens on stays selected as older pages add matches before it: only the count changes. A start
  // on a page not loaded yet (a search result's message) keeps the selection open until that page arrives.
  const startResolved = !stored.start || !hasOlder || findStartAnchor(items, stored.start) >= 0;
  const opening = selected || selectedScope !== selectionScope || !startResolved ? undefined : matches[index];
  if (opening) setSelected({ entryId: opening.entryId, occurrence: opening.occurrence });
  const error = Boolean(query.trim()) && hasOlder && (failed || !connected);
  const waiting = Boolean(query.trim()) && hasOlder && !error;
  const step = (delta: number) => { if (!matches.length) return; setSelected(matches[stepThreadFindIndex(index, matches.length, delta)] ?? null); setNavigationId((n) => n + 1); };
  const historyLabel = tr("search.history.title");
  const historyAction = historyThreadId === null ? null : (
    <Button size="icon-xs" variant="ghost" data-thread-find-history="" aria-label={historyLabel} title={historyLabel} onClick={() => openHistorySearch({ threadId: historyThreadId, projectId: null, query: query.trim() })}>
      <TextSearchIcon />
    </Button>
  );
  return <ThreadFindTimelineContext.Provider value={{ findOpen: open, findExpanded: open && !!query.trim(), findQuery: open && query.trim() ? query : "", activeFindMatch: matches[index] ?? null, findNavigationId: navigationId }}>
    {children}
    <ThreadFindBar open={open} query={query} matchCount={matches.length} counting={waiting && matches.length === 0} status={error ? "error" : null} onRetry={onLoadOlder} activeIndex={index} navigationId={navigationId} settled={!waiting || matches.length > 0} focusRequestId={stored.focusRequestId} onQueryChange={(value) => { setThreadFindQuery(threadKey, value, value); setSelected(null); setNavigationId((n) => n + 1); }} onNext={() => step(1)} onPrevious={() => step(-1)} onClose={closeThreadFind} actions={historyAction} />
  </ThreadFindTimelineContext.Provider>;
}

// v1 ThreadFind.ts:153-171 selects the first occurrence at or after the viewport anchor, wrapping at the end.
export function initialFindIndex(items: readonly OrchestrationV2ProjectedTurnItem[], matches: ReturnType<typeof findProjectedMatches>, start: { entryId: string; occurrence: number } | undefined): number {
  if (!start) return 0;
  const ids: string[] = items.map(({ item }) => item.type === "user_message" || item.type === "assistant_message" ? item.messageId : item.id);
  const anchor = findStartAnchor(items, start);
  if (anchor < 0) return 0;
  const index = matches.findIndex((match) => { const position = ids.indexOf(match.entryId); return position > anchor || (position === anchor && match.occurrence >= start.occurrence); });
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

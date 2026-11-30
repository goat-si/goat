// P5-U: v1's find UI over GOAT 2's paged projection. Text extraction follows
// apps/server/src/orchestration-v2/ThreadFind.ts:80-147 @ 916b5ccc1b2.
import { useEffect, useMemo, useState, type ReactNode } from "react";
import type { OrchestrationV2ProjectedTurnItem } from "@goat/contracts";
import { searchableMessageSegments, searchablePlanSegments } from "@goat/shared/threadFindText";
import { countThreadSearchOccurrences } from "@goat/shared/threadSearch";
import { ThreadFindBar } from "../../../components/chat/ThreadFindBar.tsx";
import { ThreadFindTimelineContext } from "../../components/chat/ThreadFindProvider.tsx";
import { closeThreadFind, setThreadFindQuery, useThreadFindStore } from "../../../components/chat/threadFindStore.ts";
import { stepThreadFindIndex } from "../../../components/chat/threadFind.ts";

export function findProjectedMatches(items: readonly OrchestrationV2ProjectedTurnItem[], query: string, cwd?: string) {
  if (!query.trim()) return [];
  const foldedAnswers = new Set(items.flatMap(({ item }) => item.type === "user_input_request" && item.questionAnswer ? [`async-answer:${item.questionAnswer.requestId}`] : []));
  return items.flatMap(({ item }) => {
    if (item.type === "user_message" && foldedAnswers.has(item.messageId)) return [];
    const segments = item.type === "proposed_plan" ? searchablePlanSegments(item.markdown, cwd)
      : item.type === "user_message" || item.type === "assistant_message" ? searchableMessageSegments({ role: item.type === "user_message" ? "user" : "assistant", text: item.text, streaming: item.type === "assistant_message" && item.streaming, context: item.type === "user_message" ? item.context : undefined }, cwd) ?? [] : [];
    const count = segments.reduce((n, text) => n + countThreadSearchOccurrences(text, query), 0);
    const entryId = item.type === "user_message" || item.type === "assistant_message" ? item.messageId : item.id;
    return Array.from({ length: count }, (_, occurrence) => ({ entryId, runId: item.runId, occurrence }));
  });
}

export function ThreadFind({ enabled, threadKey, items, cwd, hasOlder, loading, onLoadOlder, connected, children }: {
  enabled: boolean;
  threadKey: string; items: readonly OrchestrationV2ProjectedTurnItem[]; cwd?: string | undefined;
  hasOlder: boolean; loading: boolean; onLoadOlder: () => void; connected: boolean; children: ReactNode;
}) {
  const stored = useThreadFindStore();
  const open = enabled && stored.threadKey === threadKey;
  const query = open ? stored.query : "";
  const [activeIndex, setActiveIndex] = useState(0);
  const [navigationId, setNavigationId] = useState(0);
  const matches = useMemo(() => findProjectedMatches(items, query, cwd), [items, query, cwd]);
  useEffect(() => { if (open && query.trim() && hasOlder && !loading && connected) onLoadOlder(); }, [open, query, hasOlder, loading, connected, onLoadOlder]);
  useEffect(() => { if (!open) return; const onKey = (e: KeyboardEvent) => { if (e.key === "Escape" && !e.isComposing) { e.preventDefault(); e.stopPropagation(); closeThreadFind(); } }; window.addEventListener("keydown", onKey, true); return () => window.removeEventListener("keydown", onKey, true); }, [open]);
  const index = Math.min(activeIndex, Math.max(0, matches.length - 1));
  const waiting = Boolean(query.trim()) && hasOlder && connected;
  const error = Boolean(query.trim()) && hasOlder && !connected;
  const step = (delta: number) => { setActiveIndex(stepThreadFindIndex(index, matches.length, delta)); setNavigationId((n) => n + 1); };
  return <ThreadFindTimelineContext.Provider value={{ findOpen: open, findExpanded: open && !!query.trim(), findQuery: open && query.trim() ? query : "", activeFindMatch: matches[index] ?? null, findNavigationId: navigationId }}>
    {children}
    <ThreadFindBar open={open} query={query} matchCount={matches.length} counting={waiting} status={error ? "error" : null} onRetry={onLoadOlder} activeIndex={index} navigationId={navigationId} settled={!waiting} focusRequestId={stored.focusRequestId} onQueryChange={(value) => { setThreadFindQuery(threadKey, value, value); setActiveIndex(0); setNavigationId((n) => n + 1); }} onNext={() => step(1)} onPrevious={() => step(-1)} onClose={closeThreadFind} />
  </ThreadFindTimelineContext.Provider>;
}

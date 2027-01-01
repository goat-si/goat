// P5-U: v1's find UI over GOAT 2's paged projection + host-side single-thread find.
// Text extraction follows apps/server/src/orchestration-v2/ThreadFind.ts:80-147 @ 916b5ccc1b2.
import { useEffect, useEffectEvent, useRef, useState, type ReactNode, type RefObject } from "react";
import { useShallow } from "zustand/react/shallow";
import type { OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import type { InlineSkill } from "@goat2/client/inline-skills";
import { searchableMessageSegments, searchablePlanSegments } from "../lib/markdown/threadFindText.ts";
import { countThreadSearchOccurrences } from "@goat2/client/thread-search";
import { ThreadFindBar } from "../components/chat/ThreadFindBar.tsx";
import { Button } from "../components/ui/button";
import { TextSearchIcon } from "../components/solar";
import { useWebT } from "../i18n/index.ts";
const loadHistorySearch = () => import("../historySearch/historySearch.ts");
import { useMarkdownHtmlParserState } from "./markdownHtmlParserState.tsx";
import { ThreadFindTimelineContext } from "../components/chat/ThreadFindProvider.tsx";
import { closeThreadFind, setThreadFindQuery, useThreadFindStore } from "../components/chat/threadFindStore.ts";
import { stepThreadFindIndex } from "../components/chat/threadFind.ts";
import { useWindowListener } from "../hooks/useGlobalListener.ts";
import { escapeOwnedAbove } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import type { HostThreadFindResult, MergedThreadFindMatch, SelectedFind } from "./threadFindHostMerge.ts";
import type { ThreadFindContextValue } from "./LazyThreadFind.tsx";

export type { HostThreadFindResult, MergedThreadFindMatch };

const THREAD_FIND_ESCAPE_EXEMPT_SELECTOR = [
  '[role="dialog"]',
  '[role="alertdialog"]',
  '[role="menu"]',
  '[role="listbox"]',
  '[data-slot="popover-popup"]',
  '[data-slot="menu-popup"]',
  '[data-slot="select-popup"]',
  "[data-terminal-surface]",
  ".xterm",
  "[data-ghostty-terminal]",
  "[data-terminal-focus]",
  "[data-terminal-owner]",
  "[data-thread-terminal-drawer]",
  "[data-terminals-workspace]",
  "[data-diff-comment-annotation]",
  "[data-diff-comment-editor]",
  "[data-review-comment-editor]",
  "[data-file-markdown-wysiwyg]",
  "[data-file-editor]",
  "[data-code-editor]",
  ".cm-editor",
  ".monaco-editor",
  '.ProseMirror:not([data-goat2-composer-editor="true"]):not(.composer-tiptap)',
].join(", ");

const THREAD_FIND_EDITABLE_SURFACE_SELECTOR = "[data-files-surface], [data-diff-annotatable-surface]";

export function shouldThreadFindIgnoreEscape(event: KeyboardEvent): boolean {
  if (event.defaultPrevented || isImeComposingEvent(event) || escapeOwnedAbove(event.target)) {
    return true;
  }
  const path = typeof event.composedPath === "function" ? event.composedPath() : [];
  const targets: EventTarget[] = path.length > 0 ? path : event.target ? [event.target] : [];
  let sawShadowContent = false;
  for (const node of targets) {
    if (!(node instanceof Element)) continue;
    if (node.closest("[data-thread-find-bar]") !== null) {
      return false;
    }
    if (node.closest(THREAD_FIND_ESCAPE_EXEMPT_SELECTOR) !== null) {
      return true;
    }
    if (node.hasAttribute("data-content")) {
      sawShadowContent = true;
    }
    if (
      node.tagName === "DIFFS-CONTAINER" &&
      (sawShadowContent || node.shadowRoot?.activeElement?.hasAttribute("data-content") === true)
    ) {
      return true;
    }
    const tag = node.tagName;
    if (
      (tag === "INPUT" || tag === "TEXTAREA" || (node as HTMLElement).isContentEditable) &&
      node.closest(THREAD_FIND_EDITABLE_SURFACE_SELECTOR) !== null
    ) {
      return true;
    }
  }
  return false;
}

const HOST_FIND_DEBOUNCE_MS = 120;
interface HostRead { readonly key: string; readonly controller: AbortController; readonly timer: number }

function cancelHostRead(ref: RefObject<HostRead | null>): void {
  const pending = ref.current;
  if (!pending) return;
  window.clearTimeout(pending.timer);
  pending.controller.abort();
  ref.current = null;
}

const loadHostMergeMod = () => import("./threadFindHostMerge.ts");
const entryIdOf = ({ item }: OrchestrationV2ProjectedTurnItem): string =>
  item.type === "user_message" || item.type === "assistant_message" ? item.messageId : item.id;
const UNSUPPORTED_CODES = new Set<unknown>(["unsupported", "remote_outdated", "bad_frame"]);

function resolveLoadedFindView(
  open: boolean, trimmed: string, connected: boolean, hasOlder: boolean,
  items: readonly OrchestrationV2ProjectedTurnItem[],
  loadedMatches: ReturnType<typeof findProjectedMatches>,
  selected: SelectedFind | null, scopeChanged: boolean,
  start: { entryId: string; occurrence: number } | undefined, startAnchor: number,
) {
  const matches: MergedThreadFindMatch[] = loadedMatches.map((m) => ({ ...m, loaded: true }));
  const index = selected ? Math.max(0, matches.findIndex((m) => m.entryId === selected.entryId && m.occurrence === selected.occurrence)) : initialFindIndex(items, matches, start);
  const startResolved = !start || !hasOlder || startAnchor >= 0;
  return {
    matches, total: matches.length, index,
    opening: selected || scopeChanged || !startResolved ? undefined : matches[index],
    active: matches[index] ?? null, wantLoad: false, foldRun: null as string | null, needOlder: false,
    needStart: Boolean(open && trimmed && connected && start && hasOlder && startAnchor < 0),
  };
}

export function findProjectedMatches(
  items: readonly OrchestrationV2ProjectedTurnItem[],
  query: string,
  cwd?: string,
  skills?: readonly InlineSkill[],
  // Text inside HTML counts only once the HTML parser is there: the caller passes its state to count again.
  _htmlParser?: ReturnType<typeof useMarkdownHtmlParserState>,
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

type HostMergeMod = typeof import("./threadFindHostMerge.ts");
type HostFindState = {
  readonly key: string | null;
  readonly status: "idle" | "loading" | "ready" | "error" | "unsupported";
  readonly result: HostThreadFindResult | null;
  readonly mod: HostMergeMod | null;
};
const IDLE_HOST_FIND: HostFindState = { key: null, status: "idle", result: null, mod: null };

export interface ThreadFindProps {
  enabled: boolean; threadKey: string; items: readonly OrchestrationV2ProjectedTurnItem[]; cwd?: string | undefined;
  historyThreadId?: string | null | undefined; skills?: readonly InlineSkill[] | undefined;
  hasOlder: boolean; loading: boolean; pageError: string | null; onLoadOlder: () => void;
  onLoadOlderBatch?: (() => void) | undefined; onExpandFoldedTurn?: ((runId: string) => void) | undefined;
  onFindInThread?: ((query: string, signal: AbortSignal) => Promise<HostThreadFindResult>) | null | undefined;
  foldedTurns?: ReadonlyArray<{ readonly runId: string }> | undefined; oldestLoadedSeq?: number | undefined;
  inheritedCursorKey?: string | undefined;
  composedThreadId?: string | undefined; connected: boolean; children: ReactNode;
  onContextChange?: ((ctx: ThreadFindContextValue) => void) | undefined;
}

export function ThreadFind({
  enabled, threadKey, historyThreadId = null, items, cwd, skills, hasOlder, loading, pageError,
  onLoadOlder, onLoadOlderBatch, onExpandFoldedTurn, onFindInThread, foldedTurns, oldestLoadedSeq, inheritedCursorKey, composedThreadId, connected, children, onContextChange,
}: ThreadFindProps) {
  const tr = useWebT();
  const htmlParser = useMarkdownHtmlParserState();
  const stored = useThreadFindStore(useShallow((state) => ({
    threadKey: state.threadKey,
    query: state.query,
    start: state.start,
    focusRequestId: state.focusRequestId,
  })));
  const open = enabled && stored.threadKey === threadKey;
  const query = open ? stored.query : "";
  const trimmed = query.trim();
  const [selected, setSelected] = useState<SelectedFind | null>(null);
  const [navigationId, setNavigationId] = useState(0);
  const [hostFind, setHostFind] = useState<HostFindState>(IDLE_HOST_FIND);
  const [retryNonce, setRetryNonce] = useState(0);
  const cursorRef = useRef<string | null>(null);
  const reqRef = useRef<HostRead | null>(null);

  const selectionScope = `${stored.focusRequestId}\0${threadKey}`;
  const [selectedScope, setSelectedScope] = useState(selectionScope);
  const scopeChanged = selectedScope !== selectionScope;
  if (scopeChanged) { setSelectedScope(selectionScope); setSelected(null); }

  const hostKey = open && trimmed ? `${threadKey}\0${query}\0${retryNonce}` : null;
  const hasHost = Boolean(onFindInThread);
  const hs = hostKey && hostFind.key === hostKey ? hostFind.status : "idle";
  const hostUnsupported = !hasHost || hs === "unsupported";
  const hostLoading = hasHost && hostKey !== null && connected && !hostUnsupported && (hs === "idle" || hs === "loading");
  const hostFailed = hs === "error";

  const loadedMatches = findProjectedMatches(items, query, cwd, skills, htmlParser);
  const startAnchor = stored.start ? findStartAnchor(items, stored.start) : -1;
  const view = hs === "ready" && hostFind.result && hostFind.mod
    ? hostFind.mod.resolveHostFindView({ open, trimmed, connected, hasOlder, items, loadedMatches, hostResult: hostFind.result, selected, scopeChanged, start: stored.start, foldedTurns, oldestLoadedSeq, composedThreadId, initialIndex: initialFindIndex, startAnchor })
    : resolveLoadedFindView(open, trimmed, connected, hasOlder, items, loadedMatches, selected, scopeChanged, stored.start, startAnchor);
  const { matches, total, index, opening, active, wantLoad, foldRun, needOlder, needStart } = view;
  if (opening) setSelected({ entryId: opening.entryId, altEntryId: opening.altEntryId, occurrence: opening.occurrence, userNavigated: Boolean(stored.start && opening.entryId === stored.start.entryId) });

  const runHostFind = useEffectEvent((q: string, signal: AbortSignal) => onFindInThread?.(q, signal));
  const loadOlder = useEffectEvent(() => (onLoadOlderBatch ?? onLoadOlder)());
  const expandFold = useEffectEvent((runId: string) => onExpandFoldedTurn?.(runId));
  const publishContext = useEffectEvent((ctx: ThreadFindContextValue) => onContextChange?.(ctx));

  const cancelPending = () => cancelHostRead(reqRef);
  // A read asked for in a bar that went away, or in a thread that did, is not waited for.
  const [cancelWithBar] = useState(() => (shown: HTMLElement | null) => (shown ? () => cancelHostRead(reqRef) : undefined));

  useEffect(() => {
    publishContext({
      findOpen: open,
      findExpanded: open && Boolean(trimmed),
      findQuery: open && trimmed ? query : "",
      activeFindMatch: active ? { entryId: active.entryId, runId: active.runId, occurrence: active.occurrence } : null,
      findNavigationId: navigationId,
    });
    if (!open || !trimmed) { cursorRef.current = null; cancelPending(); return; }
    if ((needOlder || needStart) && !loading && !pageError && connected) {
      const k = `${active?.entryId ?? stored.start?.entryId ?? ""}:${oldestLoadedSeq ?? "n"}:${inheritedCursorKey ?? ""}`;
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
      setHostFind({ key: hostKey, status: "loading", result: null, mod: null });
      const p = runHostFind(query, controller.signal);
      if (!p) return;
      void Promise.all([p, loadHostMergeMod()]).then(
        ([result, mod]) => {
          if (reqRef.current?.key === hostKey) reqRef.current = null;
          if (!controller.signal.aborted) setHostFind({ key: hostKey, status: "ready", result, mod });
        },
        (e: unknown) => {
          if (reqRef.current?.key === hostKey) reqRef.current = null;
          const c = (e as { code?: unknown } | null)?.code;
          if (controller.signal.aborted || c === "aborted") return;
          setHostFind({ key: hostKey, status: UNSUPPORTED_CODES.has(c) ? "unsupported" : "error", result: null, mod: null });
        },
      );
    }, HOST_FIND_DEBOUNCE_MS);
    reqRef.current = { key: hostKey, controller, timer };
  }, [open, query, trimmed, connected, hostKey, hostFind.key, hostFind.status, hasHost, stored.start, needOlder, needStart, foldRun, active?.entryId, active?.runId, active?.occurrence, navigationId, oldestLoadedSeq, inheritedCursorKey, loading, pageError]);

  useWindowListener("keydown", (e) => {
    if (e.key === "Escape" && !shouldThreadFindIgnoreEscape(e)) {
      e.preventDefault(); e.stopPropagation(); closeThreadFind();
    }
  }, { capture: true, enabled: open });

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
        <Button size="icon-xs" variant="ghost" data-thread-find-history="" aria-label={historyLabel} title={historyLabel} onClick={() => void loadHistorySearch().then((m) => m.openHistorySearch({ threadId: historyThreadId, projectId: null, query: trimmed }))}>
          <TextSearchIcon />
        </Button>
      )}
    </>
  );

  const bar = (
    <ThreadFindBar
      attach={cancelWithBar}
      open={open} query={query} matchCount={total} counting={Boolean(trimmed) && hostLoading && matches.length === 0}
      status={error ? "error" : null} onRetry={() => { cursorRef.current = null; if (hostFailed) setRetryNonce((n) => n + 1); else loadOlder(); }}
      activeIndex={index} navigationId={navigationId} settled={(!hostLoading && !error) || matches.length > 0}
      focusRequestId={stored.focusRequestId}
      onQueryChange={(v) => { cursorRef.current = null; setThreadFindQuery(threadKey, v, v); setSelected(null); setNavigationId((n) => n + 1); }}
      onNext={() => step(1)} onPrevious={() => step(-1)} onClose={closeThreadFind} actions={actions}
    />
  );
  if (onContextChange) return bar;
  return (
    <ThreadFindTimelineContext.Provider value={{ findOpen: open, findExpanded: open && Boolean(trimmed), findQuery: open && trimmed ? query : "", activeFindMatch: active ? { entryId: active.entryId, runId: active.runId, occurrence: active.occurrence } : null, findNavigationId: navigationId }}>
      {children}
      {bar}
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

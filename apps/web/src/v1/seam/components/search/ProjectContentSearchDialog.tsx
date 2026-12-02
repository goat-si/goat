// Seam (G20) for v1 apps/web/src/components/search/ProjectContentSearchDialog.tsx @916b5ccc1b2:
// Live workspace content search (Cmd+Shift+F) backed by host workspace_search_contents.
import {
  Fragment,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from "react";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import {
  ThreadId,
  type ProjectContentMatch,
  type ProjectContentMatchRange,
} from "@goat/contracts";
import type { MachineRef } from "@goat2/contracts-rs";

import type { HostClient } from "../../../../host/client.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useWebT } from "../../../../i18n/index.ts";
import { isImeComposingEvent } from "../../../../ui-state/ime.ts";
import { FileIcon, LoaderCircleIcon, SearchIcon } from "../../../components/solar";
import { cn } from "../../../lib/utils";
import { useRightPanelStore } from "../../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../../goat2/environment";
import { searchWorkspaceContents } from "../../goat2/files/hostFiles.ts";
import { usePalettePort, type PaletteHostPort } from "../../goat2/palette/palettePort.ts";

const SEARCH_DEBOUNCE_MS = 150;
const SEARCH_LIMIT = 200;
const MAX_LINE_PREVIEW_LENGTH = 240;
const MAX_QUERY_LENGTH = 256;
const noSubscribe = () => () => {};

function resolveActiveThreadCwd(
  port: PaletteHostPort | null,
  hostRemoteMachine: MachineRef | null,
  hostCardCwd: string | null,
): {
  readonly activeThreadId: string | null;
  readonly cwd: string | null;
  readonly remoteMachine: MachineRef | null;
} {
  const activeThreadId = port?.activeThreadId ?? null;
  if (!activeThreadId || !port) {
    return { activeThreadId: null, cwd: null, remoteMachine: null };
  }
  const portCard = port.cards()?.[activeThreadId];
  const remoteMachine = hostRemoteMachine ?? portCard?.machine ?? null;
  const direct = port.cwd?.trim();
  if (direct) return { activeThreadId, cwd: direct, remoteMachine };
  const cardCwd = portCard?.engine.cwd?.trim() || hostCardCwd;
  return { activeThreadId, cwd: cardCwd || null, remoteMachine };
}

function useReactiveHostCardFields(
  hostClient: HostClient | null,
  threadId: string | null,
): { readonly remoteMachine: MachineRef | null; readonly cardCwd: string | null } {
  const subscribe =
    hostClient && typeof hostClient.subscribe === "function" ? hostClient.subscribe : noSubscribe;
  const remoteMachine = useSyncExternalStore(
    subscribe,
    () =>
      hostClient && typeof hostClient.getSnapshot === "function" && threadId !== null
        ? (hostClient.getSnapshot()?.state?.cards?.[threadId]?.machine ?? null)
        : null,
    () => null,
  );
  const cardCwd = useSyncExternalStore(
    subscribe,
    () =>
      hostClient && typeof hostClient.getSnapshot === "function" && threadId !== null
        ? (hostClient.getSnapshot()?.state?.cards?.[threadId]?.engine?.cwd?.trim() || null)
        : null,
    () => null,
  );
  return { remoteMachine, cardCwd };
}

function renderHighlightedLine(
  lineContent: string,
  matchRanges: ReadonlyArray<ProjectContentMatchRange>,
): ReactNode {
  const normalizedRanges = matchRanges
    .filter((range) => range.end > range.start && range.start < lineContent.length)
    .map((range) => ({
      start: Math.max(0, range.start),
      end: Math.min(lineContent.length, range.end),
    }))
    .sort((a, b) => a.start - b.start);

  const leadingWhitespace = lineContent.length - lineContent.trimStart().length;
  const firstMatchStart = normalizedRanges[0]?.start ?? leadingWhitespace;
  let windowStart = Math.min(leadingWhitespace, firstMatchStart);

  if (lineContent.length - windowStart > MAX_LINE_PREVIEW_LENGTH && firstMatchStart - windowStart > 60) {
    windowStart = Math.max(windowStart, firstMatchStart - 40);
  }
  const windowEnd = Math.min(lineContent.length, windowStart + MAX_LINE_PREVIEW_LENGTH);
  const clippedPrefix = windowStart > leadingWhitespace;
  const clippedSuffix = windowEnd < lineContent.length;
  const snippet = lineContent.slice(windowStart, windowEnd);

  if (normalizedRanges.length === 0) {
    return `${clippedPrefix ? "…" : ""}${snippet}${clippedSuffix ? "…" : ""}`;
  }

  const parts: Array<ReactNode> = [];
  if (clippedPrefix) {
    parts.push(<Fragment key="lead-ellipsis">…</Fragment>);
  }

  let cursor = windowStart;
  for (let i = 0; i < normalizedRanges.length; i += 1) {
    const range = normalizedRanges[i];
    if (!range) continue;
    const start = Math.max(range.start, cursor);
    const end = Math.min(range.end, windowEnd);
    if (start >= windowEnd) break;
    if (end <= start) continue;

    if (start > cursor) {
      parts.push(
        <Fragment key={`text-${cursor}`}>{lineContent.slice(cursor, start)}</Fragment>,
      );
    }
    parts.push(
      <mark
        className="rounded-xs bg-amber-500/25 px-0.5 text-foreground"
        key={`mark-${start}-${end}`}
      >
        {lineContent.slice(start, end)}
      </mark>,
    );
    cursor = end;
  }

  if (cursor < windowEnd) {
    parts.push(<Fragment key={`tail-${cursor}`}>{lineContent.slice(cursor, windowEnd)}</Fragment>);
  }
  if (clippedSuffix) {
    parts.push(<Fragment key="tail-ellipsis">…</Fragment>);
  }
  return parts;
}

export function ProjectContentSearchDialog(props: {
  readonly onOpenChange: (open: boolean) => void;
}) {
  const webT = useWebT();
  const port = usePalettePort();
  const hostClient = useOptionalHostClient();
  const hostFields = useReactiveHostCardFields(hostClient, port?.activeThreadId ?? null);
  const { activeThreadId, cwd, remoteMachine } = resolveActiveThreadCwd(
    port,
    hostFields.remoteMachine,
    hostFields.cardCwd,
  );
  const isRemote = remoteMachine !== null;
  const remoteMachineName = remoteMachine
    ? (remoteMachine.name.trim() || remoteMachine.nodeId.trim() || webT("remote.fallbackMachine"))
    : null;
  const canSearch = Boolean(activeThreadId && cwd && !isRemote);
  const isOffline = Boolean(port && !port.connected);

  const [query, setQuery] = useState("");
  const [caseSensitive, setCaseSensitive] = useState(false);
  const [wholeWord, setWholeWord] = useState(false);
  const [useRegex, setUseRegex] = useState(false);

  const [matches, setMatches] = useState<ReadonlyArray<ProjectContentMatch>>([]);
  const [truncated, setTruncated] = useState(false);
  const [regexFallbackError, setRegexFallbackError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [activeIndex, setActiveIndex] = useState(0);

  const requestIdRef = useRef(0);
  const activeIndexRef = useRef(0);
  const itemRefs = useRef<Map<number, HTMLButtonElement>>(new Map());

  const updateActiveIndex = (nextIndex: number) => {
    activeIndexRef.current = nextIndex;
    setActiveIndex(nextIndex);
  };

  // oxlint-disable-next-line goat/react-effect-budget -- debounced workspace content search synchronized with host query and search flags
  useEffect(() => {
    if (!cwd || isOffline || isRemote || query.length === 0) {
      requestIdRef.current += 1;
      setMatches([]);
      setTruncated(false);
      setRegexFallbackError(null);
      setLoading(false);
      setError(null);
      updateActiveIndex(0);
      return;
    }

    let cancelled = false;
    const requestId = ++requestIdRef.current;

    const timer = setTimeout(() => {
      setLoading(true);
      setError(null);
      void searchWorkspaceContents(
        {
          cwd,
          query,
          limit: SEARCH_LIMIT,
          caseSensitive,
          wholeWord,
          useRegex,
        },
        hostClient,
      )
        .then((result) => {
          if (cancelled || requestId !== requestIdRef.current) return;
          setMatches(result.matches);
          setTruncated(result.truncated);
          setRegexFallbackError(result.regexFallbackError ?? null);
          setLoading(false);
          updateActiveIndex(0);
        })
        .catch((err: unknown) => {
          if (cancelled || requestId !== requestIdRef.current) return;
          setMatches([]);
          setTruncated(false);
          setRegexFallbackError(null);
          setLoading(false);
          setError(err instanceof Error ? err.message : "Workspace contents could not be searched.");
        });
    }, SEARCH_DEBOUNCE_MS);

    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [caseSensitive, cwd, hostClient, isOffline, isRemote, query, useRegex, wholeWord]);

  const openMatch = (match: ProjectContentMatch) => {
    if (isRemote) return;
    if (activeThreadId) {
      useRightPanelStore
        .getState()
        .openFile(
          scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(activeThreadId)),
          match.path,
          match.lineNumber,
        );
    }
    props.onOpenChange(false);
  };

  const scrollIndexIntoView = (index: number) => {
    const node = itemRefs.current.get(index);
    if (node && typeof node.scrollIntoView === "function") {
      node.scrollIntoView({ block: "nearest" });
    }
  };

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (isImeComposingEvent(event)) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      props.onOpenChange(false);
      return;
    }
    if (event.key === "ArrowDown") {
      if (matches.length === 0) return;
      event.preventDefault();
      const nextIndex = (activeIndexRef.current + 1) % matches.length;
      updateActiveIndex(nextIndex);
      scrollIndexIntoView(nextIndex);
      return;
    }
    if (event.key === "ArrowUp") {
      if (matches.length === 0) return;
      event.preventDefault();
      const nextIndex = (activeIndexRef.current - 1 + matches.length) % matches.length;
      updateActiveIndex(nextIndex);
      scrollIndexIntoView(nextIndex);
      return;
    }
    if (event.key === "Enter") {
      const selected = matches[activeIndexRef.current];
      if (!selected) return;
      event.preventDefault();
      openMatch(selected);
    }
  };

  const activeMatch = matches[activeIndex];

  const toggleButtonClass = (pressed: boolean) =>
    cn(
      "inline-flex h-6 min-w-6 cursor-pointer items-center justify-center rounded-md border px-1.5 font-mono text-xs transition-colors",
      pressed
        ? "border-accent bg-accent text-accent-foreground"
        : "border-border/70 bg-transparent text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground",
    );

  return (
    <div
      className="flex h-full flex-col overflow-hidden"
      data-slot="project-content-search-dialog"
    >
      <div className="flex items-center gap-2 border-b border-border/60 px-3.5 py-2.5">
        <SearchIcon className="size-4 shrink-0 text-icon-muted" aria-hidden="true" />
        <input
          aria-activedescendant={activeMatch ? `project-content-option-${activeIndex}` : undefined}
          aria-controls="project-content-search-list"
          aria-expanded={matches.length > 0}
          aria-label="Search workspace contents"
          autoFocus
          className="h-7 w-full min-w-0 bg-transparent text-sm text-foreground outline-none placeholder:text-placeholder disabled:cursor-not-allowed disabled:opacity-60"
          disabled={!canSearch || isOffline}
          maxLength={MAX_QUERY_LENGTH}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={handleKeyDown}
          placeholder="Search workspace contents..."
          role="combobox"
          type="text"
          value={query}
        />
        {loading && (
          <LoaderCircleIcon
            aria-label="Searching workspace contents"
            className="size-4 shrink-0 animate-spin text-muted-foreground"
          />
        )}
        <div className="flex shrink-0 items-center gap-1" role="group" aria-label="Search options">
          <button
            aria-label="Match case"
            aria-pressed={caseSensitive}
            className={toggleButtonClass(caseSensitive)}
            disabled={!canSearch || isOffline}
            onClick={() => setCaseSensitive((prev) => !prev)}
            type="button"
          >
            Aa
          </button>
          <button
            aria-label="Match whole word"
            aria-pressed={wholeWord}
            className={toggleButtonClass(wholeWord)}
            disabled={!canSearch || isOffline}
            onClick={() => setWholeWord((prev) => !prev)}
            type="button"
          >
            ab
          </button>
          <button
            aria-label="Use regular expression"
            aria-pressed={useRegex}
            className={toggleButtonClass(useRegex)}
            disabled={!canSearch || isOffline}
            onClick={() => setUseRegex((prev) => !prev)}
            type="button"
          >
            .*
          </button>
        </div>
      </div>

      {regexFallbackError && (
        <div
          className="border-b border-amber-500/30 bg-amber-500/10 px-3.5 py-1.5 text-xs text-amber-700 dark:text-amber-300"
          role="status"
        >
          Invalid regular expression — searched as plain text: {regexFallbackError}
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-y-auto p-1.5">
        {isRemote && remoteMachineName !== null ? (
          <div
            role="status"
            data-remote-content-search-unavailable=""
            className="flex flex-col items-center gap-1 px-4 py-8 text-center"
          >
            <div className="text-sm font-medium text-foreground">
              {webT("remote.contentSearch.title", { machine: remoteMachineName })}
            </div>
            <div className="max-w-sm text-xs text-muted-foreground">
              {webT("remote.contentSearch.detail", { machine: remoteMachineName })}
            </div>
          </div>
        ) : !canSearch ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            Open a thread with a workspace folder to search contents.
          </div>
        ) : isOffline ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            Not connected to GOAT host.
          </div>
        ) : query.length === 0 ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            Type to search across files in this workspace.
          </div>
        ) : error ? (
          <div
            className="px-4 py-8 text-center text-sm text-destructive"
            role="alert"
          >
            {error}
          </div>
        ) : loading && matches.length === 0 ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            Searching workspace contents...
          </div>
        ) : matches.length === 0 ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            No matching lines found.
          </div>
        ) : (
          <div
            aria-label="Workspace content matches"
            className="flex flex-col gap-0.5"
            id="project-content-search-list"
            role="listbox"
          >
            {matches.map((match, index) => {
              const isSelected = index === activeIndex;
              return (
                <button
                  aria-selected={isSelected}
                  className={cn(
                    "flex w-full cursor-pointer flex-col gap-0.5 rounded-lg px-2.5 py-1.5 text-left transition-colors",
                    isSelected
                      ? "bg-accent text-accent-foreground"
                      : "text-foreground hover:bg-foreground/[0.06]",
                  )}
                  data-active={isSelected || undefined}
                  id={`project-content-option-${index}`}
                  key={`${match.path}:${match.lineNumber}:${index}`}
                  onClick={() => openMatch(match)}
                  onMouseEnter={() => updateActiveIndex(index)}
                  ref={(node) => {
                    if (node) {
                      itemRefs.current.set(index, node);
                    } else {
                      itemRefs.current.delete(index);
                    }
                  }}
                  role="option"
                  type="button"
                >
                  <div className="flex min-w-0 items-center gap-1.5 text-xs">
                    <FileIcon
                      aria-hidden="true"
                      className={cn(
                        "size-3.5 shrink-0",
                        isSelected ? "text-accent-foreground/80" : "text-icon-muted",
                      )}
                    />
                    <span className="truncate font-medium">
                      {match.path}:{match.lineNumber}
                    </span>
                  </div>
                  <code
                    className={cn(
                      "block w-full truncate pl-5 font-mono text-xs",
                      isSelected ? "text-accent-foreground/85" : "text-muted-foreground",
                    )}
                  >
                    {renderHighlightedLine(match.lineContent, match.matchRanges)}
                  </code>
                </button>
              );
            })}
          </div>
        )}
      </div>

      <div className="flex items-center justify-between gap-2 border-t border-border/60 bg-foreground/[0.025] px-3.5 py-2 text-xs text-muted-foreground">
        <span>
          {isRemote && remoteMachineName !== null
            ? webT("remote.contentSearch.footer", { machine: remoteMachineName })
            : !canSearch
              ? "Open a thread with a workspace folder"
              : query.length === 0
                ? "Search files in workspace"
                : truncated
                  ? `Showing first ${matches.length} matches (truncated)`
                  : `${matches.length} ${matches.length === 1 ? "match" : "matches"}`}
        </span>
        <span className="shrink-0">↑↓ Navigate · ↵ Open · Esc Close</span>
      </div>
    </div>
  );
}

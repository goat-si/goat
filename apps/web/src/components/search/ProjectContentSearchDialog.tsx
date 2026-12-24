import { localizeHostError } from "../../i18n/hostErrors";
import { useWebT, webT } from "../../i18n/index";
import { effectiveThreadCwd } from "../../host/threadCwd.ts";
// Seam (G20) for v1 apps/web/src/components/search/ProjectContentSearchDialog.tsx @916b5ccc1b2:
// Live workspace content search (Cmd+Shift+F) backed by host workspace_search_contents.
import {
  Fragment,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from "react";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import {
  ThreadId,
  type ProjectContentMatch,
  type ProjectContentMatchRange,
} from "@goat2/contracts";

import { findThreadCard } from "../../host/threadIdentity";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import { FileIcon, LoaderCircleIcon, SearchIcon } from "../solar";
import { cn } from "../../lib/utils";
import { useRightPanelStore } from "../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../../environment";
import { searchWorkspaceContents } from "../../files/hostFiles.ts";
import { usePalettePort, type PaletteHostPort } from "../../palette/palettePort.ts";

const SEARCH_DEBOUNCE_MS = 150;
const SEARCH_LIMIT = 200;
const MAX_LINE_PREVIEW_LENGTH = 240;
const MAX_QUERY_LENGTH = 256;

function resolveActiveThreadCwd(port: PaletteHostPort | null): {
  readonly activeThreadId: string | null;
  readonly cwd: string | null;
  readonly machine: import("@goat2/contracts-rs").MachineRef | null;
} {
  const activeThreadId = port?.activeThreadId ?? null;
  if (!activeThreadId || !port) {
    return { activeThreadId: null, cwd: null, machine: null };
  }
  const card = findThreadCard(port.cards() ?? {}, activeThreadId);
  const direct = port.cwd?.trim();
  if (direct) return { activeThreadId, cwd: direct, machine: card?.machine ?? null };
  const cardCwd = effectiveThreadCwd(card)?.trim();
  return { activeThreadId, cwd: cardCwd || null, machine: card?.machine ?? null };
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
        className="rounded-xs bg-[var(--goat2-overlay-item-selected)] px-0.5 font-medium text-foreground"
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
  const t = useWebT();
  const port = usePalettePort();
  const hostClient = useOptionalHostClient();
  const { activeThreadId, cwd, machine } = resolveActiveThreadCwd(port);
  const canSearch = Boolean(activeThreadId && cwd);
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
    if (!cwd || isOffline || query.length === 0) {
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
          ...(activeThreadId ? { threadId: activeThreadId } : {}),
          ...(machine ? { machine } : {}),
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
          setError(err instanceof Error ? err.message : webT("search.contentsFailed"));
        });
    }, SEARCH_DEBOUNCE_MS);

    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [activeThreadId, caseSensitive, cwd, hostClient, isOffline, machine, query, useRegex, wholeWord]);

  const openMatch = (match: ProjectContentMatch) => {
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
      "inline-flex h-6 min-w-6 cursor-pointer items-center justify-center rounded-md border px-1.5 font-mono text-xs transition-colors duration-[90ms] ease-out hover:duration-0 motion-reduce:transition-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
      pressed
        ? "border-[var(--border-bevel-inner)] bg-[var(--goat2-overlay-item-selected)] font-medium text-foreground"
        : "border-transparent bg-transparent text-muted-foreground hover:bg-[var(--goat2-overlay-item-hover)] hover:text-foreground",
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
          aria-label={t("search.workspaceContents")}
          autoFocus
          className="h-7 w-full min-w-0 bg-transparent text-sm text-foreground outline-none placeholder:text-placeholder disabled:cursor-not-allowed disabled:opacity-60"
          disabled={!canSearch || isOffline}
          maxLength={MAX_QUERY_LENGTH}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={handleKeyDown}
          placeholder={t("search.contentsPlaceholder")}
          role="combobox"
          type="text"
          value={query}
        />
        {loading && (
          <LoaderCircleIcon
            aria-label={t("search.contentsSearching")}
            className="size-4 shrink-0 animate-spin text-muted-foreground"
          />
        )}
        <div className="flex shrink-0 items-center gap-1" role="group" aria-label={t("search.options")}>
          <button
            aria-label={t("search.matchCase")}
            aria-pressed={caseSensitive}
            className={toggleButtonClass(caseSensitive)}
            onClick={() => setCaseSensitive((prev) => !prev)}
            type="button"
          >
            Aa
          </button>
          <button
            aria-label={t("search.wholeWord")}
            aria-pressed={wholeWord}
            className={toggleButtonClass(wholeWord)}
            onClick={() => setWholeWord((prev) => !prev)}
            type="button"
          >
            ab
          </button>
          <button
            aria-label={t("search.regex")}
            aria-pressed={useRegex}
            className={toggleButtonClass(useRegex)}
            onClick={() => setUseRegex((prev) => !prev)}
            type="button"
          >
            .*
          </button>
        </div>
      </div>

      {regexFallbackError && (
        <div
          className="border-b border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-3.5 py-1.5 text-xs text-muted-foreground"
          role="status"
        >
          {t("search.regexFallback", { error: regexFallbackError })}
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-y-auto p-1.5">
        {!canSearch ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            {t("search.workspaceRequired")}
          </div>
        ) : isOffline ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            {t("settings.machines.notConnected")}
          </div>
        ) : query.length === 0 ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            {t("search.contentsHint")}
          </div>
        ) : error ? (
          <div
            className="px-4 py-8 text-center text-sm text-[var(--goat2-danger-text)]"
            role="alert"
          >
            {localizeHostError(error)}
          </div>
        ) : loading && matches.length === 0 ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            {t("search.contentsSearchingProgress")}
          </div>
        ) : matches.length === 0 ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            {t("search.noLines")}
          </div>
        ) : (
          <div
            aria-label={t("search.contentMatches")}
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
                    "flex w-full cursor-pointer flex-col gap-0.5 rounded-[calc(var(--radius-mark)+1px)] px-2.5 py-1.5 text-left transition-colors duration-[90ms] ease-out hover:duration-0 motion-reduce:transition-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
                    isSelected
                      ? "bg-[var(--goat2-overlay-item-selected)] text-foreground"
                      : "text-foreground hover:bg-[var(--goat2-overlay-item-hover)]",
                  )}
                  data-active={isSelected || undefined}
                  data-keyboard-highlighted={isSelected ? "true" : undefined}
                  id={`project-content-option-${index}`}
                  key={`${match.path}:${match.lineNumber}:${index}`}
                  onClick={() => openMatch(match)}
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
                      className="size-3.5 shrink-0 text-icon-muted"
                    />
                    <span className="truncate font-medium tabular-nums">
                      {match.path}:{match.lineNumber}
                    </span>
                  </div>
                  <code className="block w-full truncate pl-5 font-mono text-xs text-muted-foreground">
                    {renderHighlightedLine(match.lineContent, match.matchRanges)}
                  </code>
                </button>
              );
            })}
          </div>
        )}
      </div>

      <div className="flex items-center justify-between gap-2 border-t border-[var(--goat2-overlay-divider)] bg-[var(--goat2-overlay-footer-bg)] px-3.5 py-2 text-xs text-muted-foreground">
        <span>
          {!canSearch
            ? t("files.openWorkspaceThread")
            : query.length === 0
              ? t("search.workspaceFilesHint")
              : truncated
                ? t("files.truncatedMatches", { count: matches.length })
                : t(matches.length === 1 ? "search.matchOne" : "search.matchOther", { count: matches.length })}
        </span>
        <span className="shrink-0">{t("files.keyboardHelp")}</span>
      </div>
    </div>
  );
}

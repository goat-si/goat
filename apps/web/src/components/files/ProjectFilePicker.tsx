import { localizeHostError } from "../../i18n/hostErrors";
import { useWebT, webT } from "../../i18n/index";
import { effectiveThreadCwd } from "../../host/threadCwd.ts";
// Seam (G20) for v1 apps/web/src/components/files/ProjectFilePicker.tsx @916b5ccc1b2:
// Live workspace file quick-picker (Cmd+P) backed by host workspace_search_entries.
import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { ThreadId, type ProjectEntry } from "@goat2/contracts";

import { findThreadCard } from "../../host/threadIdentity";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import { FileIcon, LoaderCircleIcon, SearchIcon } from "../solar";
import { cn } from "../../lib/utils";
import { observeVisibleAnimation } from "../../lib/visibleAnimation";
import { useRightPanelStore } from "../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../../environment";
import { searchWorkspaceEntries } from "../../files/hostFiles.ts";
import { usePalettePort, type PaletteHostPort } from "../../palette/palettePort.ts";

const SEARCH_DEBOUNCE_MS = 120;
const SEARCH_LIMIT = 80;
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

function splitEntryPath(entryPath: string): { readonly fileName: string; readonly dirPath: string } {
  const normalized = entryPath.replaceAll("\\", "/");
  const lastSlash = normalized.lastIndexOf("/");
  if (lastSlash === -1) {
    return { fileName: normalized, dirPath: "" };
  }
  return {
    fileName: normalized.slice(lastSlash + 1),
    dirPath: normalized.slice(0, lastSlash),
  };
}

export function ProjectFilePicker(props: { readonly setOpen: (open: boolean) => void }) {
  const t = useWebT();
  const port = usePalettePort();
  const hostClient = useOptionalHostClient();
  const { activeThreadId, cwd, machine } = resolveActiveThreadCwd(port);
  const canSearch = Boolean(activeThreadId && cwd);
  const isOffline = Boolean(port && !port.connected);

  const [query, setQuery] = useState("");
  const [entries, setEntries] = useState<ReadonlyArray<ProjectEntry>>([]);
  const [truncated, setTruncated] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [activeIndex, setActiveIndex] = useState(0);

  const requestIdRef = useRef(0);
  const initialLoadedCwdRef = useRef<string | null>(null);
  const activeIndexRef = useRef(0);
  const itemRefs = useRef<Map<number, HTMLButtonElement>>(new Map());

  const updateActiveIndex = (nextIndex: number) => {
    activeIndexRef.current = nextIndex;
    setActiveIndex(nextIndex);
  };

  // oxlint-disable-next-line goat/react-effect-budget -- debounced workspace file search synchronized with host query
  useEffect(() => {
    if (!cwd || isOffline) {
      requestIdRef.current += 1;
      setEntries([]);
      setTruncated(false);
      setLoading(false);
      setError(null);
      updateActiveIndex(0);
      return;
    }

    let cancelled = false;
    const requestId = ++requestIdRef.current;
    const isInitialLoad = query.length === 0 && initialLoadedCwdRef.current !== cwd;
    if (isInitialLoad) {
      initialLoadedCwdRef.current = cwd;
    }

    const executeSearch = () => {
      setLoading(true);
      setError(null);
      void searchWorkspaceEntries(
        {
          cwd,
          ...(activeThreadId ? { threadId: activeThreadId } : {}),
          ...(machine ? { machine } : {}),
          query: query.trim(),
          limit: SEARCH_LIMIT,
          kind: "file",
        },
        hostClient,
      )
        .then((result) => {
          if (cancelled || requestId !== requestIdRef.current) return;
          const fileEntries = result.entries.filter((entry) => entry.kind === "file");
          setEntries(fileEntries);
          setTruncated(result.truncated);
          setLoading(false);
          updateActiveIndex(0);
        })
        .catch((err: unknown) => {
          if (cancelled || requestId !== requestIdRef.current) return;
          setEntries([]);
          setTruncated(false);
          setLoading(false);
          setError(err instanceof Error ? err.message : webT("files.searchFailed"));
        });
    };

    if (isInitialLoad) {
      executeSearch();
      return () => {
        cancelled = true;
      };
    }

    const timer = setTimeout(executeSearch, SEARCH_DEBOUNCE_MS);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [cwd, activeThreadId, hostClient, isOffline, machine, query]);

  const openEntry = (entry: ProjectEntry) => {
    if (entry.kind !== "file") return;
    if (activeThreadId) {
      useRightPanelStore
        .getState()
        .openFile(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(activeThreadId)), entry.path);
    }
    props.setOpen(false);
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
      props.setOpen(false);
      return;
    }
    if (event.key === "ArrowDown") {
      if (entries.length === 0) return;
      event.preventDefault();
      const nextIndex = (activeIndexRef.current + 1) % entries.length;
      updateActiveIndex(nextIndex);
      scrollIndexIntoView(nextIndex);
      return;
    }
    if (event.key === "ArrowUp") {
      if (entries.length === 0) return;
      event.preventDefault();
      const nextIndex = (activeIndexRef.current - 1 + entries.length) % entries.length;
      updateActiveIndex(nextIndex);
      scrollIndexIntoView(nextIndex);
      return;
    }
    if (event.key === "Enter") {
      const selected = entries[activeIndexRef.current];
      if (!selected) return;
      event.preventDefault();
      openEntry(selected);
    }
  };

  const activeEntry = entries[activeIndex];

  return (
    <div
      className="flex max-h-105 flex-col overflow-hidden"
      data-slot="project-file-picker"
    >
      <div className="flex items-center gap-2 border-b border-border/60 px-3.5 py-2.5">
        <SearchIcon className="size-4 shrink-0 text-icon-muted" aria-hidden="true" />
        <input
          aria-activedescendant={activeEntry ? `project-file-option-${activeIndex}` : undefined}
          aria-controls="project-file-picker-list"
          aria-expanded={entries.length > 0}
          aria-label={t("files.searchFiles")}
          autoFocus
          className="h-7 w-full min-w-0 bg-transparent text-sm text-foreground outline-none placeholder:text-placeholder disabled:cursor-not-allowed disabled:opacity-60"
          disabled={!canSearch || isOffline}
          maxLength={MAX_QUERY_LENGTH}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={handleKeyDown}
          placeholder={t("files.searchPlaceholder")}
          role="combobox"
          type="text"
          value={query}
        />
        {loading && (
          <LoaderCircleIcon
            ref={observeVisibleAnimation}
            aria-label={t("files.searching")}
            className="size-4 shrink-0 motion-safe:visible-animate-spin text-muted-foreground"
          />
        )}
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto p-1.5">
        {!canSearch ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            {t("files.workspaceRequired")}
          </div>
        ) : isOffline ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            {t("settings.machines.notConnected")}
          </div>
        ) : error ? (
          <div
            className="px-4 py-8 text-center text-sm text-destructive"
            role="alert"
          >
            {localizeHostError(error)}
          </div>
        ) : loading && entries.length === 0 ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            {t("files.searchingProgress")}
          </div>
        ) : entries.length === 0 ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            {t("files.noMatches")}
          </div>
        ) : (
          <div
            aria-label={t("files.workspaceFiles")}
            className="flex flex-col gap-0.5"
            id="project-file-picker-list"
            role="listbox"
          >
            {entries.map((entry, index) => {
              const isSelected = index === activeIndex;
              const { fileName, dirPath } = splitEntryPath(entry.path);
              return (
                <button
                  aria-selected={isSelected}
                  className={cn(
                    "flex w-full cursor-pointer items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-sm transition-colors",
                    isSelected
                      ? "bg-accent text-accent-foreground"
                      : "text-foreground hover:bg-foreground/[0.06]",
                  )}
                  data-active={isSelected || undefined}
                  id={`project-file-option-${index}`}
                  key={entry.path}
                  onClick={() => openEntry(entry)}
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
                  <FileIcon
                    aria-hidden="true"
                    className={cn(
                      "size-4 shrink-0",
                      isSelected ? "text-accent-foreground/80" : "text-icon-muted",
                    )}
                  />
                  <span className="truncate font-medium">{fileName}</span>
                  {dirPath && (
                    <span
                      className={cn(
                        "truncate text-xs",
                        isSelected ? "text-accent-foreground/75" : "text-muted-foreground",
                      )}
                    >
                      {dirPath}
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        )}
      </div>

      <div className="flex items-center justify-between gap-2 border-t border-border/60 bg-foreground/[0.025] px-3.5 py-2 text-xs text-muted-foreground">
        <span>
          {!canSearch
            ? t("files.openWorkspaceThread")
            : truncated
              ? t("files.truncatedMatches", { count: entries.length })
              : t(entries.length === 1 ? "files.countOne" : "settings.memory.history.filesOther", { count: entries.length })}
        </span>
        <span className="shrink-0">{t("files.keyboardHelp")}</span>
      </div>
    </div>
  );
}

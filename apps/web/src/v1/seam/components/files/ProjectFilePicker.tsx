// Seam (G20) for v1 apps/web/src/components/files/ProjectFilePicker.tsx @916b5ccc1b2:
// Live workspace file quick-picker (Cmd+P) backed by host workspace_search_entries.
import { useEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId, type ProjectEntry } from "@goat/contracts";
import type { MachineRef } from "@goat2/contracts-rs";

import type { HostClient } from "../../../../host/client.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useWebT } from "../../../../i18n/index.ts";
import { isImeComposingEvent } from "../../../../ui-state/ime.ts";
import { FileIcon, LoaderCircleIcon, SearchIcon } from "../../../components/solar";
import { cn } from "../../../lib/utils";
import { useRightPanelStore } from "../../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../../goat2/environment";
import { searchWorkspaceEntries } from "../../goat2/files/hostFiles.ts";
import { usePalettePort, type PaletteHostPort } from "../../goat2/palette/palettePort.ts";

const SEARCH_DEBOUNCE_MS = 120;
const SEARCH_LIMIT = 80;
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
    if (!cwd || isOffline || isRemote) {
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
          setError(err instanceof Error ? err.message : "Workspace entries could not be searched.");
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
  }, [cwd, hostClient, isOffline, isRemote, query]);

  const openEntry = (entry: ProjectEntry) => {
    if (isRemote || entry.kind !== "file") return;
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
          aria-label="Search files"
          autoFocus
          className="h-7 w-full min-w-0 bg-transparent text-sm text-foreground outline-none placeholder:text-placeholder disabled:cursor-not-allowed disabled:opacity-60"
          disabled={!canSearch || isOffline}
          maxLength={MAX_QUERY_LENGTH}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={handleKeyDown}
          placeholder="Search files..."
          role="combobox"
          type="text"
          value={query}
        />
        {loading && (
          <LoaderCircleIcon
            aria-label="Searching files"
            className="size-4 shrink-0 animate-spin text-muted-foreground"
          />
        )}
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto p-1.5">
        {isRemote && remoteMachineName !== null ? (
          <div
            role="status"
            data-remote-file-picker-unavailable=""
            className="flex flex-col items-center gap-1 px-4 py-8 text-center"
          >
            <div className="text-sm font-medium text-foreground">
              {webT("remote.filePicker.title", { machine: remoteMachineName })}
            </div>
            <div className="max-w-sm text-xs text-muted-foreground">
              {webT("remote.filePicker.detail", { machine: remoteMachineName })}
            </div>
          </div>
        ) : !canSearch ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            Open a thread with a workspace folder to search files.
          </div>
        ) : isOffline ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            Not connected to GOAT host.
          </div>
        ) : error ? (
          <div
            className="px-4 py-8 text-center text-sm text-destructive"
            role="alert"
          >
            {error}
          </div>
        ) : loading && entries.length === 0 ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            Searching files...
          </div>
        ) : entries.length === 0 ? (
          <div className="px-4 py-8 text-center text-sm text-muted-foreground">
            No matching files found.
          </div>
        ) : (
          <div
            aria-label="Workspace files"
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
          {isRemote && remoteMachineName !== null
            ? webT("remote.filePicker.footer", { machine: remoteMachineName })
            : !canSearch
              ? "Open a thread with a workspace folder"
              : truncated
                ? `Showing first ${entries.length} matches (truncated)`
                : `${entries.length} ${entries.length === 1 ? "file" : "files"}`}
        </span>
        <span className="shrink-0">↑↓ Navigate · ↵ Open · Esc Close</span>
      </div>
    </div>
  );
}

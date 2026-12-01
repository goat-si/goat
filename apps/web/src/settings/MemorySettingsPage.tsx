// Settings > Memory + Pen 2 Sync Status (Lane MS-W).
// Renders calm file-based memory browsing, editing, search, forget flows, storage meters,
// and device sync status inside the V1Boundary.
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { setV1Location, V1Boundary } from "@v1/surfaces";
import { useHostContext } from "../host/HostProvider.tsx";
import {
  memoryCompact,
  memoryForget,
  memoryListFiles,
  memoryReadFile,
  memoryRebuildIndex,
  memorySearch,
  memorySyncNow,
  memoryWriteFile,
  updateMemorySettings,
  watchMemoryStatus,
  type MemoryFileEntry,
  type MemoryForgetSelector,
  type MemoryReadFileResult,
  type MemorySearchResult,
  type MemoryStatusFeed,
} from "../host/memory.ts";
import { INK, MUTED, Toggle, text } from "../providers/ui.tsx";
import { SETTINGS_MEMORY_PATH, SETTINGS_PROVIDERS_PATH } from "./SettingsMode.tsx";
import { MemoryEditor, type MemoryEditConflict } from "./memory/MemoryEditor.tsx";
import { MemoryFileTree } from "./memory/MemoryFileTree.tsx";
import { MemoryFileView } from "./memory/MemoryFileView.tsx";
import { MemoryForgetDialog, type MemoryForgetTarget } from "./memory/MemoryForgetDialog.tsx";
import { MemorySearchPanel } from "./memory/MemorySearchPanel.tsx";
import { MemoryStorageMeter } from "./memory/MemoryStorageMeter.tsx";
import { MemorySyncPanel } from "./memory/MemorySyncPanel.tsx";
import { formatMemoryBytes } from "./memory/memoryViewModel.ts";

export { SETTINGS_MEMORY_PATH };

export interface MemorySettingsMainProps {
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
}

function folderPrefixForPath(path: string): string | null {
  const slashIndex = path.indexOf("/");
  if (slashIndex <= 0) return null;
  return path.slice(0, slashIndex + 1);
}

function chooseInitialFile(
  files: readonly MemoryFileEntry[],
  current: string | null,
): string | null {
  if (current !== null && files.some((entry) => entry.path === current)) {
    return current;
  }
  const userFile = files.find((entry) => entry.path === "USER.md");
  if (userFile) return userFile.path;
  return files[0]?.path ?? null;
}

export function MemorySettingsMain({ onOpenThread }: MemorySettingsMainProps = {}) {
  const hostCtx = useHostContext();
  const { client } = hostCtx;
  const memoryTransport = hostCtx.rawTransport ?? hostCtx.transport ?? null;
  const nowMs = hostCtx.now().getTime();

  const [feed, setFeed] = useState<MemoryStatusFeed>({
    state: "loading",
    status: null,
    message: null,
  });

  const [headerSaving, setHeaderSaving] = useState(false);
  const [headerError, setHeaderError] = useState<string | null>(null);

  const [files, setFiles] = useState<readonly MemoryFileEntry[]>([]);
  const [filesTruncated, setFilesTruncated] = useState(false);
  const [filesLoading, setFilesLoading] = useState(false);
  const [filesError, setFilesError] = useState<string | null>(null);
  const [filesReloadNonce, setFilesReloadNonce] = useState(0);

  const [expandedFolders, setExpandedFolders] = useState<ReadonlySet<string>>(
    () => new Set<string>(["projects/", "conflicts/"]),
  );
  const [selectedPath, setSelectedPath] = useState<string | null>(null);

  const [activeFile, setActiveFile] = useState<MemoryReadFileResult | null>(null);
  const [fileLoading, setFileLoading] = useState(false);
  const [fileError, setFileError] = useState<string | null>(null);
  const [showHistory, setShowHistory] = useState(false);
  const [fileReloadNonce, setFileReloadNonce] = useState(0);

  const [editing, setEditing] = useState(false);
  const [editBaseRevision, setEditBaseRevision] = useState<string | null>(null);
  const [editBaseContent, setEditBaseContent] = useState("");
  const [editorDirty, setEditorDirty] = useState(false);
  const [pendingDiscardPath, setPendingDiscardPath] = useState<string | null>(null);
  const [savingEdit, setSavingEdit] = useState(false);
  const [editError, setEditError] = useState<string | null>(null);
  const [editConflict, setEditConflict] = useState<MemoryEditConflict | null>(null);
  const [requireShrinkConfirm, setRequireShrinkConfirm] = useState(false);

  const [forgetTarget, setForgetTarget] = useState<MemoryForgetTarget | null>(null);
  const [forgetting, setForgetting] = useState(false);
  const [forgetError, setForgetError] = useState<string | null>(null);

  const [searchQuery, setSearchQuery] = useState("");
  const [activeSearchQuery, setActiveSearchQuery] = useState("");
  const [searchLoading, setSearchLoading] = useState(false);
  const [searchLoadingMore, setSearchLoadingMore] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);
  const [searchResult, setSearchResult] = useState<MemorySearchResult | null>(null);

  const [syncToggleSaving, setSyncToggleSaving] = useState(false);
  const [syncingNow, setSyncingNow] = useState(false);
  const [compacting, setCompacting] = useState(false);
  const [rebuildingIndex, setRebuildingIndex] = useState(false);
  const [syncNotice, setSyncNotice] = useState<string | null>(null);
  const [compactMessage, setCompactMessage] = useState<string | null>(null);
  const [syncActionError, setSyncActionError] = useState<string | null>(null);

  const filesReqSeq = useRef(0);
  const fileReqSeq = useRef(0);
  const searchReqSeq = useRef(0);
  const selectedPathRef = useRef<string | null>(selectedPath);
  selectedPathRef.current = selectedPath;

  // oxlint-disable-next-line goat/react-effect-budget -- Sync lifted v1 router location for Settings navigation highlight on mount and unmount.
  useLayoutEffect(() => {
    setV1Location({ pathname: SETTINGS_MEMORY_PATH });
    return () => setV1Location({ pathname: SETTINGS_PROVIDERS_PATH });
  }, []);

  // oxlint-disable-next-line goat/react-effect-budget -- Subscribe to live host memory_status push frames while Settings > Memory is mounted.
  useEffect(() => watchMemoryStatus(memoryTransport, setFeed), [memoryTransport]);

  const statusReady = feed.state === "ready" && feed.status !== null;

  // oxlint-disable-next-line goat/react-effect-budget -- Load memory file listing from host when memory status becomes ready or refreshes.
  useEffect(() => {
    if (!statusReady) return;
    const seq = ++filesReqSeq.current;
    setFilesLoading(true);
    setFilesError(null);
    void memoryListFiles(client, undefined, memoryTransport).then((outcome) => {
      if (filesReqSeq.current !== seq) return;
      setFilesLoading(false);
      if (!outcome.ok) {
        setFilesError(outcome.message);
        return;
      }
      setFiles(outcome.value.files);
      setFilesTruncated(outcome.value.truncated);
      const nextSelected = chooseInitialFile(outcome.value.files, selectedPathRef.current);
      if (nextSelected !== selectedPathRef.current) {
        setSelectedPath(nextSelected);
      }
    });
  }, [client, statusReady, filesReloadNonce]);

  // oxlint-disable-next-line goat/react-effect-budget -- Read selected memory file contents and optional history from host when selection changes; paused while editing so reconnects cannot move the pinned edit base revision.
  useEffect(() => {
    if (!statusReady || selectedPath === null || editing) {
      if (selectedPath === null) {
        setActiveFile(null);
        setFileError(null);
        setFileLoading(false);
      }
      return;
    }
    const seq = ++fileReqSeq.current;
    setFileLoading(true);
    setFileError(null);
    void memoryReadFile(client, { path: selectedPath, history: showHistory }, memoryTransport).then(
      (outcome) => {
        if (fileReqSeq.current !== seq) return;
        setFileLoading(false);
        if (!outcome.ok) {
          setFileError(outcome.message);
          return;
        }
        setActiveFile(outcome.value);
      },
    );
  }, [client, memoryTransport, statusReady, selectedPath, showHistory, fileReloadNonce, editing]);

  const status = feed.status;

  const ensureFolderOpen = (prefix: string | null) => {
    if (!prefix) return;
    setExpandedFolders((prev) => {
      if (prev.has(prefix)) return prev;
      const next = new Set(prev);
      next.add(prefix);
      return next;
    });
  };

  const handleToggleFolder = (folderKey: string) => {
    setExpandedFolders((prev) => {
      const next = new Set(prev);
      if (next.has(folderKey)) {
        next.delete(folderKey);
      } else {
        next.add(folderKey);
      }
      return next;
    });
  };

  const openFileNow = (path: string) => {
    ensureFolderOpen(folderPrefixForPath(path));
    setSelectedPath(path);
    setEditing(false);
    setEditBaseRevision(null);
    setEditBaseContent("");
    setEditorDirty(false);
    setPendingDiscardPath(null);
    setEditError(null);
    setEditConflict(null);
    setRequireShrinkConfirm(false);
  };

  const handleSelectFile = (path: string) => {
    if (editing && editorDirty && path !== selectedPath) {
      setPendingDiscardPath(path);
      return;
    }
    openFileNow(path);
  };

  const handleConfirmDiscardAndSwitch = () => {
    if (!pendingDiscardPath) return;
    openFileNow(pendingDiscardPath);
  };

  const handleToggleMemoryEnabled = (next: boolean) => {
    if (headerSaving) return;
    setHeaderSaving(true);
    setHeaderError(null);
    void updateMemorySettings(client, { memoryEnabled: next }).then((outcome) => {
      setHeaderSaving(false);
      if (!outcome.ok) {
        setHeaderError(outcome.message);
      }
    });
  };

  const handleStartEdit = () => {
    if (!activeFile) return;
    setEditBaseRevision(activeFile.revision);
    setEditBaseContent(activeFile.content);
    setEditorDirty(false);
    setPendingDiscardPath(null);
    setEditing(true);
    setEditError(null);
    setEditConflict(null);
    setRequireShrinkConfirm(false);
  };

  const handleCancelEdit = () => {
    setEditing(false);
    setEditBaseRevision(null);
    setEditBaseContent("");
    setEditorDirty(false);
    setPendingDiscardPath(null);
    setEditError(null);
    setEditConflict(null);
    setRequireShrinkConfirm(false);
  };

  const submitFileWrite = (
    path: string,
    baseRevision: string,
    content: string,
    allowShrink?: boolean,
  ) => {
    if (savingEdit) return;
    setSavingEdit(true);
    setEditError(null);
    void memoryWriteFile(
      client,
      {
        path,
        baseRevision,
        content,
        ...(allowShrink !== undefined ? { allowShrink } : {}),
      },
      memoryTransport,
    ).then((outcome) => {
      setSavingEdit(false);
      if (!outcome.ok) {
        setEditError(outcome.message);
        return;
      }
      if (outcome.value.status === "ok") {
        setEditing(false);
        setEditBaseRevision(null);
        setEditBaseContent("");
        setEditorDirty(false);
        setPendingDiscardPath(null);
        setEditConflict(null);
        setRequireShrinkConfirm(false);
        setEditError(null);
        setFilesReloadNonce((n) => n + 1);
        setFileReloadNonce((n) => n + 1);
        return;
      }
      if (outcome.value.status === "conflict") {
        setEditConflict({
          currentRevision: outcome.value.currentRevision,
          currentContent: outcome.value.currentContent,
          currentUpdatedBy: outcome.value.currentUpdatedBy ?? "",
          currentUpdatedAt: outcome.value.currentUpdatedAt ?? "",
        });
        setRequireShrinkConfirm(false);
        return;
      }
      if (outcome.value.status === "shrink_confirmation_required") {
        setEditBaseRevision(baseRevision);
        setEditConflict(null);
        setRequireShrinkConfirm(true);
      }
    });
  };

  const handleSaveEdit = (content: string, options?: { readonly allowShrink?: boolean }) => {
    if (!activeFile) return;
    submitFileWrite(
      activeFile.path,
      editBaseRevision ?? activeFile.revision,
      content,
      options?.allowShrink,
    );
  };

  const handleLoadTheirs = () => {
    if (!activeFile || !editConflict) return;
    setEditBaseRevision(editConflict.currentRevision);
    setEditBaseContent(editConflict.currentContent);
    setEditorDirty(false);
    setPendingDiscardPath(null);
    setActiveFile({
      ...activeFile,
      revision: editConflict.currentRevision,
      content: editConflict.currentContent,
      updatedBy: editConflict.currentUpdatedBy || activeFile.updatedBy,
      updatedAt: editConflict.currentUpdatedAt || activeFile.updatedAt,
    });
    setEditConflict(null);
    setEditError(null);
    setRequireShrinkConfirm(false);
  };

  const handleKeepMine = (content: string) => {
    if (!activeFile || !editConflict) return;
    setEditBaseRevision(editConflict.currentRevision);
    submitFileWrite(activeFile.path, editConflict.currentRevision, content);
  };

  const handleOpenForgetFile = () => {
    if (!activeFile) return;
    setForgetError(null);
    setForgetTarget({ kind: "file", path: activeFile.path });
  };

  const handleOpenForgetHistoryLine = (lineText: string, entryId?: string) => {
    if (!activeFile) return;
    setForgetError(null);
    setForgetTarget({
      kind: "history_line",
      path: activeFile.path,
      lineText,
      ...(entryId !== undefined ? { entryId } : {}),
    });
  };

  const handleConfirmForget = (target: MemoryForgetTarget) => {
    if (forgetting) return;
    setForgetting(true);
    setForgetError(null);
    const selector: MemoryForgetSelector =
      target.kind === "file"
        ? { kind: "file", path: target.path }
        : {
            kind: "history_line",
            path: target.path,
            lineText: target.lineText,
            ...(target.entryId !== undefined ? { entryId: target.entryId } : {}),
          };

    void memoryForget(client, selector, memoryTransport).then((outcome) => {
      setForgetting(false);
      if (!outcome.ok) {
        setForgetError(outcome.message);
        return;
      }
      setForgetTarget(null);
      setForgetError(null);
      if (target.kind === "file" && selectedPathRef.current === target.path) {
        setEditing(false);
        setSelectedPath(null);
        setActiveFile(null);
        setFilesReloadNonce((n) => n + 1);
      } else {
        setFilesReloadNonce((n) => n + 1);
        setFileReloadNonce((n) => n + 1);
      }
    });
  };

  const handleSearchSubmit = (query: string) => {
    const trimmed = query.trim();
    if (trimmed.length === 0) return;
    const seq = ++searchReqSeq.current;
    setActiveSearchQuery(trimmed);
    setSearchLoading(true);
    setSearchError(null);
    void memorySearch(client, { query: trimmed }, memoryTransport).then((outcome) => {
      if (searchReqSeq.current !== seq) return;
      setSearchLoading(false);
      if (!outcome.ok) {
        setSearchError(outcome.message);
        return;
      }
      setSearchResult(outcome.value);
    });
  };

  const handleSearchLoadMore = () => {
    const cursor = searchResult?.nextCursor;
    if (!cursor || searchLoadingMore || activeSearchQuery.length === 0) return;
    const seq = ++searchReqSeq.current;
    setSearchLoadingMore(true);
    setSearchError(null);
    void memorySearch(client, { query: activeSearchQuery, cursor }, memoryTransport).then((outcome) => {
      if (searchReqSeq.current !== seq) return;
      setSearchLoadingMore(false);
      if (!outcome.ok) {
        setSearchError(outcome.message);
        return;
      }
      setSearchResult((prev) => {
        if (!prev) return outcome.value;
        const seenThreads = new Set(prev.relatedThreads.map((t) => t.threadId));
        const mergedThreads = [
          ...prev.relatedThreads,
          ...outcome.value.relatedThreads.filter((t) => !seenThreads.has(t.threadId)),
        ];
        return {
          hits: [...prev.hits, ...outcome.value.hits],
          incomplete: outcome.value.incomplete,
          incompleteReasons: outcome.value.incompleteReasons,
          ...(outcome.value.nextCursor !== undefined
            ? { nextCursor: outcome.value.nextCursor }
            : {}),
          relatedThreads: mergedThreads,
        };
      });
    });
  };

  const handleSearchClear = () => {
    searchReqSeq.current += 1;
    setSearchQuery("");
    setActiveSearchQuery("");
    setSearchLoading(false);
    setSearchLoadingMore(false);
    setSearchError(null);
    setSearchResult(null);
  };

  const handleToggleSync = (next: boolean) => {
    if (syncToggleSaving) return;
    setSyncToggleSaving(true);
    setSyncActionError(null);
    void updateMemorySettings(client, { memorySyncEnabled: next }).then((outcome) => {
      setSyncToggleSaving(false);
      if (!outcome.ok) {
        setSyncActionError(outcome.message);
      }
    });
  };

  const handleSyncNow = () => {
    if (syncingNow) return;
    setSyncingNow(true);
    setSyncActionError(null);
    setSyncNotice(null);
    void memorySyncNow(client, memoryTransport).then((outcome) => {
      setSyncingNow(false);
      if (!outcome.ok) {
        setSyncActionError(outcome.message);
        return;
      }
      setSyncNotice(outcome.value.started ? "Sync started." : "Already up to date.");
      setFilesReloadNonce((n) => n + 1);
    });
  };

  const handleCompact = () => {
    if (compacting) return;
    setCompacting(true);
    setSyncActionError(null);
    setCompactMessage(null);
    void memoryCompact(client, memoryTransport).then((outcome) => {
      setCompacting(false);
      if (!outcome.ok) {
        setSyncActionError(outcome.message);
        return;
      }
      setCompactMessage(
        outcome.value.freedBytes > 0
          ? `Compacted memory — freed ${formatMemoryBytes(outcome.value.freedBytes)}`
          : "Compacted memory — already compact",
      );
      setFilesReloadNonce((n) => n + 1);
    });
  };

  const handleRebuildIndex = () => {
    if (rebuildingIndex) return;
    setRebuildingIndex(true);
    setSyncActionError(null);
    setSyncNotice(null);
    void memoryRebuildIndex(client, memoryTransport).then((outcome) => {
      setRebuildingIndex(false);
      if (!outcome.ok) {
        setSyncActionError(outcome.message);
        return;
      }
      setSyncNotice(
        outcome.value.started ? "Search index rebuild started." : "Search index is already rebuilding.",
      );
    });
  };

  const handleOpenConflicts = () => {
    ensureFolderOpen("conflicts/");
    const firstConflict = files.find((entry) => entry.path.startsWith("conflicts/"));
    if (firstConflict) {
      handleSelectFile(firstConflict.path);
    }
  };

  return (
    <V1Boundary
      data-settings-page="memory"
      style={{
        backgroundColor: "var(--background)",
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
        height: "100%",
        overflow: "auto",
      }}
    >
      <div
        style={{
          boxSizing: "border-box",
          width: "100%",
          maxWidth: 960,
          marginInline: "auto",
          padding: "28px 32px 48px",
          display: "flex",
          flexDirection: "column",
          gap: 18,
        }}
      >
        <header
          style={{
            display: "flex",
            alignItems: "flex-start",
            justifyContent: "space-between",
            gap: 16,
            flexWrap: "wrap",
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>Memory</h1>
            <p style={{ ...text(13, MUTED), margin: 0 }}>
              Agents read USER.md and MEMORY.md at the start of each conversation.
            </p>
          </div>
          {status ? (
            <div style={{ display: "flex", alignItems: "center", gap: 10, flexShrink: 0 }}>
              <span style={text(13, INK, 500)}>Use GOAT memory in conversations</span>
              <Toggle
                label="Use GOAT memory in conversations"
                on={status.enabled}
                disabled={headerSaving || feed.state !== "ready"}
                onChange={handleToggleMemoryEnabled}
              />
            </div>
          ) : null}
        </header>

        {headerError ? (
          <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
            {headerError}
          </div>
        ) : null}

        {feed.state === "disconnected" ? (
          <div
            role="status"
            data-memory-disconnected=""
            style={{
              backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
              border: "1px solid var(--goat2-status-warn, #C27A0E)",
              borderRadius: 10,
              padding: "10px 14px",
              ...text(12, "var(--goat2-status-warn, #C27A0E)", 500),
            }}
          >
            {feed.message ?? "Disconnected from host. Reconnecting…"}
          </div>
        ) : null}

        {feed.state === "loading" && !status ? (
          <section
            aria-label="Memory status"
            data-memory-loading=""
            style={{
              backgroundColor: "var(--goat2-surface, #FFFFFF)",
              border: "1px solid var(--goat2-border, #ECECEC)",
              borderRadius: 12,
              padding: "20px 18px",
              ...text(13, MUTED),
            }}
          >
            Loading memory…
          </section>
        ) : null}

        {feed.state === "unavailable" && !status ? (
          <section
            aria-label="Memory unavailable"
            data-memory-unavailable=""
            style={{
              backgroundColor: "var(--goat2-surface, #FFFFFF)",
              border: "1px solid var(--goat2-border, #ECECEC)",
              borderRadius: 12,
              padding: "20px 18px",
              display: "flex",
              flexDirection: "column",
              gap: 6,
            }}
          >
            <div style={text(14, INK, 600)}>Memory is not available on this host yet.</div>
            {feed.message && feed.message !== "Memory is not available on this host yet." ? (
              <p style={{ ...text(12, MUTED), margin: 0 }}>{feed.message}</p>
            ) : null}
          </section>
        ) : null}

        {status ? (
          <>
            <MemorySearchPanel
              query={searchQuery}
              activeQuery={activeSearchQuery}
              loading={searchLoading}
              loadingMore={searchLoadingMore}
              error={searchError}
              result={searchResult}
              nowMs={nowMs}
              onQueryChange={setSearchQuery}
              onSubmit={handleSearchSubmit}
              onClear={handleSearchClear}
              onLoadMore={handleSearchLoadMore}
              onSelectFile={handleSelectFile}
              onOpenThread={onOpenThread}
            />

            <section
              aria-label="Memory files browser"
              data-memory-browser=""
              style={{
                backgroundColor: "var(--goat2-surface, #FFFFFF)",
                border: "1px solid var(--goat2-border, #ECECEC)",
                borderRadius: 12,
                display: "grid",
                gridTemplateColumns: "minmax(210px, 250px) minmax(0, 1fr)",
                minHeight: 380,
                overflow: "hidden",
              }}
            >
              <div
                style={{
                  borderRight: "1px solid var(--goat2-border, #ECECEC)",
                  backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                  padding: "14px 10px",
                  overflowY: "auto",
                  minWidth: 0,
                }}
              >
                {filesError ? (
                  <div role="alert" style={{ padding: "0 8px 8px", ...text(12, "var(--goat2-danger, #D83A3A)") }}>
                    {filesError}
                  </div>
                ) : null}
                <MemoryFileTree
                  files={files}
                  selectedPath={selectedPath}
                  loading={filesLoading}
                  truncated={filesTruncated}
                  expandedFolders={expandedFolders}
                  onToggleFolder={handleToggleFolder}
                  onSelectFile={handleSelectFile}
                />
              </div>

              <div
                style={{
                  padding: "16px 20px",
                  minWidth: 0,
                  display: "flex",
                  flexDirection: "column",
                }}
              >
                {editing && activeFile ? (
                  <MemoryEditor
                    key={activeFile.path}
                    path={activeFile.path}
                    initialContent={editBaseContent}
                    saving={savingEdit}
                    error={editError}
                    conflict={editConflict}
                    requireShrinkConfirm={requireShrinkConfirm}
                    pendingDiscardPath={pendingDiscardPath}
                    onDirtyChange={setEditorDirty}
                    onConfirmDiscard={handleConfirmDiscardAndSwitch}
                    onCancelDiscard={() => setPendingDiscardPath(null)}
                    onCancel={handleCancelEdit}
                    onSave={handleSaveEdit}
                    onLoadTheirs={handleLoadTheirs}
                    onKeepMine={handleKeepMine}
                    onDismissShrinkPrompt={() => setRequireShrinkConfirm(false)}
                  />
                ) : (
                  <MemoryFileView
                    file={activeFile}
                    loading={fileLoading}
                    loadingHistory={fileLoading && showHistory}
                    error={fileError}
                    showHistory={showHistory}
                    nowMs={nowMs}
                    onToggleHistory={() => setShowHistory((open) => !open)}
                    onEdit={handleStartEdit}
                    onForgetFile={handleOpenForgetFile}
                    onForgetHistoryLine={handleOpenForgetHistoryLine}
                  />
                )}
              </div>
            </section>

            <MemoryStorageMeter status={status} />

            <MemorySyncPanel
              status={status}
              nowMs={nowMs}
              disconnected={feed.state !== "ready"}
              toggleSaving={syncToggleSaving}
              syncing={syncingNow}
              compacting={compacting}
              rebuildingIndex={rebuildingIndex}
              syncNotice={syncNotice}
              compactMessage={compactMessage}
              actionError={syncActionError}
              onToggleSync={handleToggleSync}
              onSyncNow={handleSyncNow}
              onCompact={handleCompact}
              onRebuildIndex={handleRebuildIndex}
              onOpenConflicts={handleOpenConflicts}
            />
          </>
        ) : null}

        <MemoryForgetDialog
          target={forgetTarget}
          busy={forgetting}
          error={forgetError}
          onCancel={() => {
            if (forgetting) return;
            setForgetTarget(null);
            setForgetError(null);
          }}
          onConfirm={handleConfirmForget}
        />
      </div>
    </V1Boundary>
  );
}

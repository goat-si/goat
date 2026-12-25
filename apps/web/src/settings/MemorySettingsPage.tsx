import { useMemoryFolders } from "./memory/useMemoryFolders.ts";
import { useLatestRef } from "../lib/useLatest.ts";
// Settings > Memory: calm achromatic page with a history and a settings view following $dev-design and frozen contracts.
import { useEffect, useRef, useState } from "react";
import { V1Boundary } from "../surfaces.ts";
import { useHostContext, useHostSelector } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import {
  memoryCompact, memoryForget, memoryListFiles,
  memoryListHistoryRuns, memoryReadFile, memoryRebuildIndex, memoryRemoveFile,
  memoryRevertRun, memorySearch, memorySemanticAction, memorySyncNow, memoryWriteFile,
  readMemoryStatusDetail, updateBotMemoryIsolation, updateMemorySettings,
  type MemoryDreamModelConfig, type MemoryEffectivePromptPreview, type MemoryEpisodicRetention, type MemoryFileDocument,
  type MemoryFileEntry, type MemoryHistoryRun, type MemoryRevertResult, type MemoryScope,
  type MemorySearchResult, type MemorySemanticActionKind, type MemoryStatusFeed,
} from "../host/memory.ts";
import { useWebT } from "../i18n/index.ts";
import { SETTINGS_MEMORY_PATH } from "./SettingsMode.tsx";
import { useSettingsMachineScope } from "./settingsScope.tsx";
import { fanOutRemoteMemorySettings, isRemoteOrUnavailableMemoryScope, MemoryRemoteScopeView } from "./memory/MemoryScopedView.tsx";
import type { RemoteMemoryClient } from "../host/remoteMemoryClient.ts";
import { RemoteMemoryScope, useRemoteMemoryMachine } from "./memory/RemoteMemoryScope.tsx";
import { MemoryConfigureTab } from "./memory/MemoryConfigureTab.tsx";
import type { MemoryEditConflict } from "./memory/MemoryEditor.tsx";
import { MemorySettingsDialogs } from "./memory/MemorySettingsDialogs.tsx";
import type { MemoryForgetDialogTarget } from "./memory/MemoryForgetDialog.tsx";
import { MemoryHistoryTab, type MemoryHistoryFilter } from "./memory/MemoryHistoryTab.tsx";
import { MemoryExternalSources } from "./memory/MemoryExternalSources.tsx";
import { MemoryOverviewTab } from "./memory/MemoryOverviewTab.tsx";
import { MemorySettingsHeader, type MemorySettingsTab } from "./memory/MemorySettingsHeader.tsx";
import {
  chooseInitialFile, deriveBotsList, fetchEffectivePromptWithFallback,
  mergeDetailWithOverrides, type LocalDetailOverrides,
} from "./memory/memoryPageHelpers.ts";
import {
  estimateForgetPurgeScope, filterFilesByOverviewScope, formatMemoryBytes, type MemoryOverviewScopeFilter,
} from "./memory/memoryViewModel.ts";
import "./memory/memoryStyles.css";
import { MemoryDreamReviewCard } from "./memory/MemoryDreamReviewCard.tsx";
import { MemoryDreamingBar } from "./memory/MemoryDreamingBar.tsx";
import { useMemoryDreamActions } from "./memory/useMemoryDreamActions.ts";
import { useMemoryDreamReview } from "./memory/useMemoryDreamReview.ts";
import { useSettingsV1Location } from "./useSettingsV1Location.ts";
import { keptPlace, useKeptText } from "../ui-state/keptText.ts";

export { SETTINGS_MEMORY_PATH }; export type { MemorySettingsTab };

/** A file's unsaved edit and the revision it started from. */
interface MemoryFileEdit { readonly text: string; /** The file as it was then, for an editor whose file is gone by now. */ readonly file: MemoryFileDocument; readonly baseRevision: string | null; readonly baseContent: string }

export interface MemorySettingsMainProps {
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
  readonly initialTab?: MemorySettingsTab | undefined;
}

export function MemorySettingsMain(props: MemorySettingsMainProps = {}) {
  const scopeCtx = useSettingsMachineScope();
  // Another machine whose memory this home host can open there: the full page, scoped to it.
  const machine = useRemoteMemoryMachine(scopeCtx);
  if (machine) {
    return <RemoteMemoryScope key={machine.nodeId} machine={machine}>{(remote) => <LocalMemorySettingsMain {...props} remote={remote} />}</RemoteMemoryScope>;
  }
  if (isRemoteOrUnavailableMemoryScope(scopeCtx)) return <MemoryRemoteScopeView />;
  return <LocalMemorySettingsMain {...props} />;
}

function LocalMemorySettingsMain({ onOpenThread, initialTab = "overview", remote = null }: MemorySettingsMainProps & { readonly remote?: RemoteMemoryClient | null }) {
  const scopeCtx = useSettingsMachineScope();
  const webT = useWebT();
  const hostCtx = useHostContext();
  // This machine's memory, or another machine's through its scoped client.
  const client = remote ?? hostCtx.client;
  const memoryTransport = hostCtx.rawTransport ?? hostCtx.transport ?? null;
  const dreamReview = useMemoryDreamReview(remote);
  const botsRecord = useHostSelector((s) => s.state.bots);

  const [activeTab, setActiveTab] = useState<MemorySettingsTab>(initialTab);
  const [feed, setFeed] = useState<MemoryStatusFeed>({ state: "loading", status: null, message: null });
  const [headerSaving, setHeaderSaving] = useState(false);
  const [headerError, setHeaderError] = useState<string | null>(null);
  const [folderFeedback, setFolderFeedback] = useState<string | null>(null);

  const [overviewScope, setOverviewScope] = useState<MemoryOverviewScopeFilter>("all");
  const lastOverviewScopeRef = useRef(overviewScope);
  const [files, setFiles] = useState<readonly MemoryFileEntry[]>([]);
  const [filesLoading, setFilesLoading] = useState(false);
  const [filesError, setFilesError] = useState<string | null>(null);
  const [filesReloadNonce, setFilesReloadNonce] = useState(0);
  // Clock for relative times, re-read when the status or files change (a plain hostCtx.now() would stay cached once compiled).
  const [clock, setClock] = useState(() => ({ feed, files, at: hostCtx.now() }));
  if (clock.feed !== feed || clock.files !== files) setClock({ feed, files, at: hostCtx.now() });
  const nowMs = clock.at.getTime();
  const nowIso = clock.at.toISOString();
  const [creatingPage, setCreatingPage] = useState(false);
  const [expandedFolders, handleToggleFolder] = useMemoryFolders(remote?.machine.nodeId ?? "local");
  // The file edited last, so coming back to the page opens it with the edit.
  const node = remote?.machine.nodeId ?? null;
  const [editedPath, keepEditedPath] = useKeptText<string>(keptPlace("memory-edited-file", node));
  const [selectedPath, setSelectedPath] = useState<string | null>(editedPath ?? null);

  const [readFile, setActiveFile] = useState<MemoryFileDocument | null>(null);
  const [fileLoading, setFileLoading] = useState(false);
  const [fileError, setFileError] = useState<string | null>(null);
  const [showHistory, setShowHistory] = useState(false);
  const [fileReloadNonce, setFileReloadNonce] = useState(0);
  const [removingFile, setRemovingFile] = useState(false);

  const [editing, setEditing] = useState(false);
  const [editBaseRevision, setEditBaseRevision] = useState<string | null>(null);
  const [editBaseContent, setEditBaseContent] = useState("");
  const [keptEdit, keepEdit] = useKeptText<MemoryFileEdit>(keptPlace("memory-file", node, selectedPath));
  // An edit waiting for this file opens the editor on it, with the revision it was started from.
  if (keptEdit && !editing) {
    setEditing(true);
    setEditBaseRevision(keptEdit.baseRevision);
    setEditBaseContent(keptEdit.baseContent);
  }
  // While the chosen file is still being read, the one before it is no longer the file that is edited: its editor would
  // take text for the chosen file, and a save would go to the one before.
  const activeFile = editing && readFile?.path !== selectedPath ? null : readFile;
  const [savingEdit, setSavingEdit] = useState(false);
  const [editError, setEditError] = useState<string | null>(null);
  const [editConflict, setEditConflict] = useState<MemoryEditConflict | null>(null);
  const [requireShrinkConfirm, setRequireShrinkConfirm] = useState(false);

  const [forgetTarget, setForgetTarget] = useState<MemoryForgetDialogTarget | null>(null);
  const [forgetting, setForgetting] = useState(false);
  const [forgetError, setForgetError] = useState<string | null>(null);
  const [resetBotMemoryId, setResetBotMemoryId] = useState<string | null>(null);

  const [searchQuery, setSearchQuery] = useState("");
  const [activeSearchQuery, setActiveSearchQuery] = useState("");
  const [searchScope, setSearchScope] = useState<MemoryScope | "all">("all");
  const [searchLoading, setSearchLoading] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);
  const [searchResult, setSearchResult] = useState<MemorySearchResult | null>(null);

  const [promptDrawerOpen, setPromptDrawerOpen] = useState(false);
  const [promptBotId, setPromptBotId] = useState<string | null>(null);
  const [promptLoading, setPromptLoading] = useState(false);
  const [promptError, setPromptError] = useState<string | null>(null);
  const [promptPreview, setPromptPreview] = useState<MemoryEffectivePromptPreview | null>(null);

  const [historyFilter, setHistoryFilter] = useState<MemoryHistoryFilter>("all");
  const [historyRuns, setHistoryRuns] = useState<readonly MemoryHistoryRun[]>([]);
  const [historyLoading, setHistoryLoading] = useState(false);
  const [historyUnavailable, setHistoryUnavailable] = useState(false);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const [historyReloadNonce, setHistoryReloadNonce] = useState(0);
  const [revertingRunId, setRevertingRunId] = useState<string | null>(null);
  const [lastRevertResult, setLastRevertResult] = useState<MemoryRevertResult | null>(null);

  const [detailOverrides, setDetailOverrides] = useState<LocalDetailOverrides>({});
  const [botExclusionOverrides, setBotExclusionOverrides] = useState<Readonly<Record<string, boolean>>>({});
  const [savingSettings, setSavingSettings] = useState(false);
  const [semanticBusy, setSemanticBusy] = useState(false);
  const [semanticNotice, setSemanticNotice] = useState<string | null>(null);
  const [togglingBotId, setTogglingBotId] = useState<string | null>(null);

  const [syncToggleSaving, setSyncToggleSaving] = useState(false);
  const [syncingNow, setSyncingNow] = useState(false);
  const [compacting, setCompacting] = useState(false);
  const [rebuildingIndex, setRebuildingIndex] = useState(false);
  const [syncNotice, setSyncNotice] = useState<string | null>(null);
  const [compactMessage, setCompactMessage] = useState<string | null>(null);
  const [syncActionError, setSyncActionError] = useState<string | null>(null);

  const {
    dreaming,
    dreamNotice,
    dreamError,
    enablingPeerNodeId,
    canEnablePeerSync,
    handleDreamNow,
    handleCancelDream,
    handleEnablePeerSync,
    observeStatus: observeDreamStatus,
  } = useMemoryDreamActions({
    homeClient: hostCtx.client,
    client,
    transport: memoryTransport,
    scopeCtx,
    onDreamSettled: () => {
      setFilesReloadNonce((n) => n + 1);
      setHistoryReloadNonce((n) => n + 1);
      void dreamReview.reload();
    },
    onSyncStatusUpdated: (nextStatus) => {
      setFeed((prev) => ({
        state: prev.state === "disconnected" ? prev.state : "ready",
        status: nextStatus,
        message: null,
      }));
      setFilesReloadNonce((n) => n + 1);
    },
    onSyncNotice: setSyncNotice,
    onSyncActionError: setSyncActionError,
  });

  const filesReqSeq = useRef(0);
  const fileReqSeq = useRef(0);
  const searchReqSeq = useRef(0);
  const historyReqSeq = useRef(0);
  const promptReqSeq = useRef(0);
  const selectedPathRef = useLatestRef(selectedPath);
  const activeFileRef = useLatestRef(readFile);
  const keptEditRef = useLatestRef(keptEdit);
  const filesRef = useLatestRef(files);

  useSettingsV1Location(SETTINGS_MEMORY_PATH);

  // Status frames also settle a "Dream now" run that answered `running`.
  const observeDreamStatusRef = useLatestRef(observeDreamStatus);
  // oxlint-disable-next-line goat/react-effect-budget -- Subscribe to live host memory_status push frames via HostClient while Settings > Memory is mounted.
  useEffect(() => client.watchMemoryStatus((next) => {
    setFeed(next);
    observeDreamStatusRef.current(next);
  }), [client, observeDreamStatusRef]);

  const statusReady = feed.state === "ready" && feed.status !== null;
  const status = feed.status;
  const statusUpdatedAt = status?.updatedAt ?? null;
  const detail = status
    ? mergeDetailWithOverrides(status.updatedAt, readMemoryStatusDetail(status), detailOverrides)
    : null;
  // This window's bots run on this machine; another machine's memory page lists none of them.
  const botsList = remote ? [] : deriveBotsList(botsRecord, botExclusionOverrides);

  // oxlint-disable-next-line goat/react-effect-budget -- Load memory file listing from host when memory status becomes ready or refreshes.
  useEffect(() => {
    if (!statusReady || statusUpdatedAt === null) return;
    const scopeChanged = lastOverviewScopeRef.current !== overviewScope;
    lastOverviewScopeRef.current = overviewScope;
    const seq = ++filesReqSeq.current;
    setFilesLoading(true);
    setFilesError(null);
    void memoryListFiles(client, { includeConflicts: true }, memoryTransport).then((outcome) => {
      if (filesReqSeq.current !== seq) return;
      setFilesLoading(false);
      if (!outcome.ok) {
        setFilesError(outcome.message);
        return;
      }
      setFiles(outcome.value);
      const visible = filterFilesByOverviewScope(outcome.value, overviewScope);
      const selectable = visible.length > 0 ? visible : outcome.value;
      const currentPath = selectedPathRef.current;
      const nextSelected =
        !scopeChanged && currentPath !== null && (keptEditRef.current !== undefined || outcome.value.some((entry) => entry.path === currentPath))
          ? currentPath
          : chooseInitialFile(selectable, currentPath);
      if (nextSelected !== selectedPathRef.current) setSelectedPath(nextSelected);
    });
  }, [client, memoryTransport, statusReady, statusUpdatedAt, filesReloadNonce, overviewScope]);

  // oxlint-disable-next-line goat/react-effect-budget -- Read selected memory file contents and optional history from host when selection changes; paused while editing so reconnects cannot move the pinned edit base revision.
  useEffect(() => {
    if (!statusReady || statusUpdatedAt === null || selectedPath === null || (editing && activeFileRef.current?.path === selectedPath)) {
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
    void memoryReadFile(client, { path: selectedPath, includeHistory: showHistory }, memoryTransport).then(
      (outcome) => {
        if (fileReqSeq.current !== seq) return;
        setFileLoading(false);
        if (!outcome.ok) {
          setFileError(outcome.message);
          // The file is gone but its edit is not: the editor shows it, and saving says what happened to the file.
          const edit = keptEditRef.current;
          if (edit) setActiveFile(edit.file);
          return;
        }
        setActiveFile(outcome.value);
      },
    );
  }, [client, memoryTransport, statusReady, statusUpdatedAt, selectedPath, showHistory, fileReloadNonce, editing]);

  // oxlint-disable-next-line goat/react-effect-budget -- Load day-grouped history runs when the History tab is active or refreshed.
  useEffect(() => {
    if (!statusReady || activeTab !== "history") return;
    const seq = ++historyReqSeq.current;
    setHistoryLoading(true);
    setHistoryError(null);
    setHistoryUnavailable(false);
    void memoryListHistoryRuns(client, { limit: 100 }, memoryTransport).then((outcome) => {
      if (historyReqSeq.current !== seq) return;
      setHistoryLoading(false);
      if (!outcome.ok) {
        if (outcome.kind === "unavailable") {
          setHistoryUnavailable(true);
          setHistoryRuns([]);
          return;
        }
        setHistoryError(outcome.message);
        return;
      }
      setHistoryRuns(outcome.value);
    });
  }, [client, memoryTransport, statusReady, activeTab, historyReloadNonce]);

  const loadEffectivePrompt = (botId: string | null) => {
    const seq = ++promptReqSeq.current;
    setPromptLoading(true);
    setPromptError(null);
    void fetchEffectivePromptWithFallback({
      client,
      transport: memoryTransport,
      botId,
      files: filesRef.current,
      activeFile: activeFileRef.current,
      bots: botsList,
    }).then((result) => {
      if (promptReqSeq.current !== seq) return;
      setPromptLoading(false);
      if (!result.ok) {
        setPromptError(result.message);
        return;
      }
      setPromptPreview(result.preview);
    });
  };

  const clearEditorState = () => {
    setEditing(false);
    setEditBaseRevision(null);
    setEditBaseContent("");
    setEditError(null);
    setEditConflict(null);
    setRequireShrinkConfirm(false);
  };

  const dropEdit = () => {
    keepEdit(undefined);
    keepEditedPath((path) => (path === selectedPath ? undefined : path));
  };

  const handleSelectFile = (path: string) => {
    setSelectedPath(path);
    clearEditorState();
  };


  const handleOpenFolder = () => {
    const rootPath = detail?.memoryRootPath;
    if (!rootPath) return;
    // Another machine's folder is not on this disk: copy its path instead of revealing it here.
    const desktopBridge = typeof window !== "undefined" && !remote ? window.goat2Desktop : undefined;
    if (typeof desktopBridge?.revealInFinder === "function") {
      setHeaderError(null);
      void desktopBridge.revealInFinder(rootPath).catch((err: unknown) => {
        setHeaderError(err instanceof Error ? err.message : webT("settings.memory.copyPath"));
      });
      return;
    }
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      void navigator.clipboard
        .writeText(rootPath)
        .then(() => {
          setFolderFeedback(webT("settings.memory.pathCopied"));
          setTimeout(() => setFolderFeedback(null), 2400);
        })
        .catch(() => setFolderFeedback(rootPath));
      return;
    }
    setFolderFeedback(rootPath);
  };

  const handleToggleMemoryEnabled = (next: boolean) => {
    if (headerSaving) return;
    setHeaderSaving(true);
    setHeaderError(null);
    void updateMemorySettings(client, { memoryEnabled: next }, memoryTransport).then((outcome) => {
      setHeaderSaving(false);
      if (!outcome.ok) setHeaderError(outcome.message);
      void fanOutRemoteMemorySettings(client, scopeCtx, outcome.ok, outcome.ok ? null : outcome.message, { memoryEnabled: next });
    });
  };

  const handleUpdateV2Settings = (patch: {
    readonly memoryEnabled?: boolean;
    readonly memoryEpisodicRetention?: MemoryEpisodicRetention;
    readonly memoryDreamEnabled?: boolean;
    readonly memoryDreamRequireL1Approval?: boolean;
    readonly memoryDreamModel?: MemoryDreamModelConfig;
    readonly memorySemanticEnabled?: boolean;
  }) => {
    if (savingSettings) return;
    setSavingSettings(true);
    setSyncActionError(null);
    void updateMemorySettings(client, patch, memoryTransport).then((outcome) => {
      setSavingSettings(false);
      void fanOutRemoteMemorySettings(client, scopeCtx, outcome.ok, outcome.ok ? null : outcome.message, patch);
      if (!outcome.ok) { setSyncActionError(outcome.message); return; }
      if (!detail?.hasV2Fields || !status) return;
      const stampedAt = status.updatedAt;
      setDetailOverrides((prev) => ({
        ...(prev.statusUpdatedAt === stampedAt ? prev : {}),
        statusUpdatedAt: stampedAt,
        ...(patch.memoryEpisodicRetention !== undefined ? { episodicRetention: patch.memoryEpisodicRetention } : {}),
        ...(patch.memoryDreamEnabled !== undefined ? { dreamEnabled: patch.memoryDreamEnabled } : {}),
        ...(patch.memoryDreamRequireL1Approval !== undefined ? { dreamRequireL1Approval: patch.memoryDreamRequireL1Approval } : {}),
        ...(patch.memoryDreamModel !== undefined ? { dreamModel: patch.memoryDreamModel } : {}),
        ...(patch.memorySemanticEnabled !== undefined ? { semanticEnabled: patch.memorySemanticEnabled } : {}),
      }));
    });
  };

  const handleCreatePage = (path: string, initialContent: string) => {
    if (creatingPage) return;
    setCreatingPage(true);
    setFilesError(null);
    void memoryWriteFile(client, { path, content: initialContent }, memoryTransport).then((outcome) => {
      setCreatingPage(false);
      if (!outcome.ok) {
        setFilesError(outcome.message);
        return;
      }
      if (outcome.value.status === "ok") {
        setSelectedPath(path);
        setFilesReloadNonce((n) => n + 1);
        setFileReloadNonce((n) => n + 1);
        setHistoryReloadNonce((n) => n + 1);
      }
    });
  };

  const submitFileWrite = (
    path: string,
    baseRevision: string | undefined,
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
        ...(baseRevision !== undefined ? { baseRevision } : {}),
        content,
        ...(allowShrink !== undefined ? { allowShrink } : {}),
      },
      memoryTransport,
    ).then((outcome) => {
      setSavingEdit(false);
      // Another file is open by now: what went wrong is not about it. The edit still waits with its own file.
      const open = selectedPathRef.current === path;
      if (!outcome.ok) {
        if (open) setEditError(outcome.message);
        return;
      }
      if (outcome.value.status === "ok") {
        // Only what was saved goes; another file may be open by now.
        keepEdit((edit) => (edit?.text === content ? undefined : edit));
        keepEditedPath((edited) => (edited === path ? undefined : edited));
        if (open) clearEditorState();
        setFilesReloadNonce((n) => n + 1);
        setFileReloadNonce((n) => n + 1);
        setHistoryReloadNonce((n) => n + 1);
        return;
      }
      if (!open) return;
      if (outcome.value.status === "conflict") {
        setEditConflict({
          currentRevision: outcome.value.currentRevision,
          currentContent: outcome.value.currentContent,
        });
        setRequireShrinkConfirm(false);
        return;
      }
      if (outcome.value.status === "shrink_refused") {
        setEditBaseRevision(baseRevision ?? null);
        setEditConflict(null);
        setRequireShrinkConfirm(true);
      }
    });
  };

  const handleRemoveActiveFile = () => {
    if (!activeFile || removingFile) return;
    const targetPath = activeFile.path;
    setRemovingFile(true);
    setFileError(null);
    void memoryRemoveFile(
      client,
      { path: targetPath, baseRevision: activeFile.revision },
      memoryTransport,
    ).then((outcome) => {
      setRemovingFile(false);
      if (!outcome.ok) {
        setFileError(outcome.message);
        return;
      }
      if (selectedPathRef.current === targetPath) {
        setEditing(false);
        setSelectedPath(null);
        setActiveFile(null);
      }
      setFilesReloadNonce((n) => n + 1);
      setHistoryReloadNonce((n) => n + 1);
    });
  };

  const handleConfirmForget = (target: MemoryForgetDialogTarget) => {
    if (forgetting) return;
    setForgetting(true);
    setForgetError(null);
    const input =
      target.kind === "file"
        ? { path: target.path }
        : { path: target.path, sentence: target.sentence };

    void memoryForget(client, input, memoryTransport).then((outcome) => {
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
      } else {
        setFileReloadNonce((n) => n + 1);
      }
      setFilesReloadNonce((n) => n + 1);
      setHistoryReloadNonce((n) => n + 1);
    });
  };

  const handleSearchSubmit = (query: string, scope: MemoryScope | "all") => {
    const trimmed = query.trim();
    if (trimmed.length === 0) return;
    const seq = ++searchReqSeq.current;
    setActiveSearchQuery(trimmed);
    setSearchLoading(true);
    setSearchError(null);
    void memorySearch(
      client,
      { query: trimmed, ...(scope !== "all" ? { scope } : {}) },
      memoryTransport,
    ).then((outcome) => {
      if (searchReqSeq.current !== seq) return;
      setSearchLoading(false);
      if (!outcome.ok) {
        setSearchError(outcome.message);
        return;
      }
      setSearchResult(outcome.value);
    });
  };

  const handleRevertRun = (runId: string) => {
    if (revertingRunId !== null) return;
    setRevertingRunId(runId);
    setHistoryError(null);
    void memoryRevertRun(client, { runId }, memoryTransport).then((outcome) => {
      setRevertingRunId(null);
      if (!outcome.ok) {
        setHistoryError(outcome.message);
        return;
      }
      setLastRevertResult(outcome.value);
      setHistoryReloadNonce((n) => n + 1);
      setFilesReloadNonce((n) => n + 1);
      setFileReloadNonce((n) => n + 1);
    });
  };

  const handleSemanticAction = (action: MemorySemanticActionKind) => {
    if (semanticBusy) return;
    setSemanticBusy(true);
    setSyncActionError(null);
    setSemanticNotice(null);
    const stampedAt = status?.updatedAt;
    void memorySemanticAction(client, { action }, memoryTransport).then((outcome) => {
      setSemanticBusy(false);
      if (!outcome.ok) {
        setSyncActionError(outcome.message);
        return;
      }
      if (stampedAt !== undefined) {
        setDetailOverrides((prev) => ({
          ...(prev.statusUpdatedAt === stampedAt ? prev : {}),
          statusUpdatedAt: stampedAt,
          semantic: outcome.value,
        }));
      }
      setSemanticNotice(webT("settings.memory.config.semanticChunks", { count: outcome.value.indexedChunks }));
    });
  };

  const handleToggleBotExcludeShared = (botId: string, next: boolean) => {
    if (togglingBotId !== null) return;
    setTogglingBotId(botId);
    setSyncActionError(null);
    void updateBotMemoryIsolation(client, { botId, excludeSharedMemory: next }, memoryTransport).then(
      (outcome) => {
        setTogglingBotId(null);
        if (!outcome.ok) {
          setSyncActionError(outcome.message);
          return;
        }
        setBotExclusionOverrides((prev) => ({ ...prev, [botId]: next }));
      },
    );
  };

  const handleToggleSync = (next: boolean) => {
    if (syncToggleSaving) return;
    setSyncToggleSaving(true);
    setSyncActionError(null);
    void updateMemorySettings(client, { memorySyncEnabled: next }, memoryTransport).then((outcome) => {
      setSyncToggleSaving(false);
      if (!outcome.ok) setSyncActionError(outcome.message);
      void fanOutRemoteMemorySettings(client, scopeCtx, outcome.ok, outcome.ok ? null : outcome.message, { memorySyncEnabled: next });
    });
  };

  const handleSyncNow = () => {
    if (syncingNow) return;
    setSyncingNow(true);
    setSyncActionError(null);
    setSyncNotice(null);
    void memorySyncNow(client, undefined, memoryTransport).then((outcome) => {
      setSyncingNow(false);
      if (!outcome.ok) {
        setSyncActionError(outcome.message);
        return;
      }
      setFeed((prev) => ({
        state: prev.state === "disconnected" ? prev.state : "ready",
        status: outcome.value,
        message: null,
      }));
      setSyncNotice(webT("settings.memory.sync.syncStarted"));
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
        outcome.value.reclaimedBytes > 0
          ? webT("settings.memory.config.compactedFreed", {
              bytes: formatMemoryBytes(outcome.value.reclaimedBytes),
            })
          : webT("settings.memory.config.compactedAlready"),
      );
      setFilesReloadNonce((n) => n + 1);
    });
  };

  const handleRebuildIndex = () => {
    if (rebuildingIndex) return;
    setRebuildingIndex(true);
    setSyncActionError(null);
    setSyncNotice(null);
    const shouldRebuildSemantic = Boolean(detail?.hasV2Fields && detail.semantic.enabled);
    void memoryRebuildIndex(client, memoryTransport).then(async (outcome) => {
      if (!outcome.ok) {
        setRebuildingIndex(false);
        setSyncActionError(outcome.message);
        return;
      }
      if (shouldRebuildSemantic) {
        const semanticOutcome = await memorySemanticAction(client, { action: "rebuild" }, memoryTransport);
        if (!semanticOutcome.ok) {
          setRebuildingIndex(false);
          setSyncActionError(semanticOutcome.message);
          return;
        }
      }
      setRebuildingIndex(false);
      setSyncNotice(
        outcome.value.indexState === "building"
          ? webT("settings.memory.sync.rebuildStarted")
          : webT("settings.memory.sync.rebuildDone", { count: outcome.value.indexedFiles }),
      );
    });
  };

  const handleOpenConflicts = () => {
    setActiveTab("overview");
    if (!expandedFolders.has("conflicts/")) handleToggleFolder("conflicts/");
    const firstConflict = files.find(
      (entry) => entry.kind === "conflict" || entry.path.startsWith("conflicts/"),
    );
    if (firstConflict) handleSelectFile(firstConflict.path);
  };

  const desktopRevealAvailable =
    !remote &&
    typeof window !== "undefined" &&
    typeof window.goat2Desktop?.revealInFinder === "function" &&
    Boolean(detail?.memoryRootPath);

  const forgetPurgeScope =
    forgetTarget && status
      ? estimateForgetPurgeScope(
          {
            ...forgetTarget,
            ...(activeFile && activeFile.path === forgetTarget.path && activeFile.history
              ? { historyVersionCount: activeFile.history.length }
              : {}),
          },
          files,
          status,
        )
      : null;

  return (
    <V1Boundary
      data-settings-page="memory"
      style={{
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
          maxWidth: 1040,
          marginInline: "auto",
          padding: "24px 28px 48px",
          display: "flex",
          flexDirection: "column",
          gap: 18,
        }}
      >
        <MemorySettingsHeader
          feed={feed}
          status={status}
          activeTab={activeTab}
          hasMemoryRootPath={Boolean(detail?.memoryRootPath)}
          desktopRevealAvailable={desktopRevealAvailable}
          folderFeedback={folderFeedback}
          headerSaving={headerSaving}
          headerError={headerError}
          onOpenFolder={handleOpenFolder}
          onToggleMemoryEnabled={handleToggleMemoryEnabled}
          onSelectTab={setActiveTab}
        />

        {status && detail ? (
          <>
            <MemoryDreamingBar detail={detail} remoteMachine={remote?.machine ?? null} disabled={savingSettings || feed.state !== "ready"} dreaming={dreaming} dreamNotice={dreamNotice} dreamError={dreamError} onUpdateDreamModel={(memoryDreamModel) => handleUpdateV2Settings({ memoryDreamModel })} onDreamNow={handleDreamNow} onCancelDream={handleCancelDream} />
            {activeTab === "overview" ? <MemoryDreamReviewCard review={dreamReview} /> : null}
            {activeTab === "overview" ? (
              <MemoryOverviewTab
                status={status}
                dreamStage={detail.dreamStage}
                bots={botsList.map((b) => ({ botId: b.botId, name: b.name }))}
                overviewScope={overviewScope}
                searchQuery={searchQuery}
                activeSearchQuery={activeSearchQuery}
                searchScope={searchScope}
                searchLoading={searchLoading}
                searchError={searchError}
                searchResult={searchResult}
                files={files}
                filesLoading={filesLoading}
                filesError={filesError}
                creatingPage={creatingPage}
                expandedFolders={expandedFolders}
                selectedPath={selectedPath}
                activeFile={activeFile}
                fileLoading={fileLoading}
                fileError={fileError}
                showHistory={showHistory}
                removingFile={removingFile}
                editing={editing && activeFile?.path === selectedPath}
                editBaseContent={editBaseContent}
                savingEdit={savingEdit}
                editError={editError}
                editConflict={editConflict}
                requireShrinkConfirm={requireShrinkConfirm}
                editText={keptEdit?.text ?? editBaseContent}
                nowMs={nowMs}
                nowIso={nowIso}
                onOverviewScopeChange={setOverviewScope}
                onSearchQueryChange={setSearchQuery}
                onSearchScopeChange={setSearchScope}
                onSearchSubmit={handleSearchSubmit}
                onSearchClear={() => {
                  searchReqSeq.current += 1;
                  setSearchQuery("");
                  setActiveSearchQuery("");
                  setSearchLoading(false);
                  setSearchError(null);
                  setSearchResult(null);
                }}
                onToggleFolder={handleToggleFolder}
                onSelectFile={handleSelectFile}
                onCreatePage={handleCreatePage}
                onOpenConflicts={handleOpenConflicts}
                onOpenThread={onOpenThread ? (id) => onOpenThread(remote ? threadKey(id, remote.machine) : id) : undefined}
                onToggleHistory={() => setShowHistory((open) => !open)}
                onStartEdit={() => {
                  if (!activeFile) return;
                  setEditBaseRevision(activeFile.revision);
                  setEditBaseContent(activeFile.content);
                  setEditing(true);
                  setEditError(null);
                  setEditConflict(null);
                  setRequireShrinkConfirm(false);
                }}
                onRemoveFile={handleRemoveActiveFile}
                onOpenEffectivePrompt={() => {
                  setPromptBotId(null);
                  setPromptDrawerOpen(true);
                  loadEffectivePrompt(null);
                }}
                onForgetFile={() => {
                  if (!activeFile) return;
                  setForgetError(null);
                  setForgetTarget({ kind: "file", path: activeFile.path });
                }}
                onResetBotMemory={(botId) => setResetBotMemoryId(botId)}
                onForgetHistoryLine={(sentence) => {
                  if (!activeFile) return;
                  setForgetError(null);
                  setForgetTarget({ kind: "sentence", path: activeFile.path, sentence });
                }}
                onEditText={(text) => {
                  if (text === editBaseContent || !activeFile) { dropEdit(); return; }
                  keepEdit({ text, file: activeFile, baseRevision: editBaseRevision, baseContent: editBaseContent });
                  keepEditedPath(selectedPath ?? undefined);
                }}
                onCancelEdit={() => {
                  dropEdit();
                  clearEditorState();
                  setFileReloadNonce((n) => n + 1);
                }}
                onSaveEdit={(content, options) => {
                  if (!activeFile) return;
                  submitFileWrite(
                    activeFile.path,
                    editBaseRevision ?? activeFile.revision,
                    content,
                    options?.allowShrink,
                  );
                }}
                onLoadTheirs={() => {
                  if (!activeFile || !editConflict) return;
                  setEditBaseRevision(editConflict.currentRevision);
                  setEditBaseContent(editConflict.currentContent);
                  dropEdit();
                  setEditConflict(null);
                  setEditError(null);
                  setRequireShrinkConfirm(false);
                }}
                onKeepMine={(content) => {
                  if (!activeFile || !editConflict) return;
                  const nextBase =
                    editConflict.currentRevision.length > 0 ? editConflict.currentRevision : undefined;
                  setEditBaseRevision(nextBase ?? null);
                  keepEdit((edit) => edit && { ...edit, baseRevision: nextBase ?? null });
                  submitFileWrite(activeFile.path, nextBase, content);
                }}
                onDismissShrinkPrompt={() => setRequireShrinkConfirm(false)}
                onRetryFiles={() => setFilesReloadNonce((n) => n + 1)}
                onRetryFile={() => setFileReloadNonce((n) => n + 1)}
              />
            ) : null}
            {activeTab === "overview" ? (
              <MemoryExternalSources client={client} transport={memoryTransport} nowMs={nowMs} />
            ) : null}

            {activeTab === "history" ? (
              <div
                role="region"
                id="memory-panel-history"
                aria-labelledby="memory-tab-history"
                data-memory-panel="history"
              >
                <MemoryHistoryTab
                  runs={historyRuns}
                  loading={historyLoading}
                  unavailable={historyUnavailable}
                  error={historyError}
                  filter={historyFilter}
                  revertingRunId={revertingRunId}
                  lastRevertResult={lastRevertResult}
                  nowMs={nowMs}
                  onFilterChange={setHistoryFilter}
                  onRevertRun={handleRevertRun}
                  onDismissRevertNotice={() => setLastRevertResult(null)}
                  onRetry={() => setHistoryReloadNonce((n) => n + 1)}
                />
              </div>
            ) : null}

            {activeTab === "configure" ? (
              <div
                role="region"
                id="memory-panel-configure"
                aria-labelledby="memory-tab-configure"
                data-memory-panel="configure"
              >
                <MemoryConfigureTab
                  status={status}
                  detail={detail}
                  bots={botsList}
                  nowMs={nowMs}
                  disconnected={feed.state !== "ready"}
                  savingSettings={savingSettings}
                  dreaming={dreaming}
                  dreamNotice={dreamNotice}
                  semanticBusy={semanticBusy}
                  semanticNotice={semanticNotice}
                  togglingBotId={togglingBotId}
                  syncToggleSaving={syncToggleSaving}
                  syncing={syncingNow}
                  compacting={compacting}
                  rebuildingIndex={rebuildingIndex}
                  syncNotice={syncNotice}
                  compactMessage={compactMessage}
                  actionError={syncActionError}
                  onUpdateSettings={handleUpdateV2Settings}
                  onDreamNow={handleDreamNow}
                  onCancelDream={handleCancelDream}
                  onSemanticAction={handleSemanticAction}
                  onToggleBotExcludeShared={handleToggleBotExcludeShared}
                  onPreviewBotPrompt={(botId) => {
                    setPromptBotId(botId);
                    setPromptDrawerOpen(true);
                    loadEffectivePrompt(botId);
                  }}
                  onToggleSync={handleToggleSync}
                  onSyncNow={handleSyncNow}
                  onCompact={handleCompact}
                  onRebuildIndex={handleRebuildIndex}
                  onOpenConflicts={handleOpenConflicts}
                  canEnablePeerSync={canEnablePeerSync}
                  enablingPeerNodeId={enablingPeerNodeId}
                  onEnablePeerSync={handleEnablePeerSync}
                />
              </div>
            ) : null}
          </>
        ) : null}

        <MemorySettingsDialogs
          forgetTarget={forgetTarget}
          forgetting={forgetting}
          forgetError={forgetError}
          forgetPurgeScope={forgetPurgeScope}
          hasGitDir={detail?.hasGitDir}
          onCancelForget={() => { if (!forgetting) { setForgetTarget(null); setForgetError(null); } }}
          onConfirmForget={handleConfirmForget}
          resetBotMemoryId={resetBotMemoryId}
          resetBotName={resetBotMemoryId ? (botsRecord[resetBotMemoryId]?.name?.trim() || resetBotMemoryId) : ""}
          remoteMachine={remote?.machine ?? null}
          onCloseResetBotMemory={() => setResetBotMemoryId(null)}
          onResetBotMemoryDone={() => {
            if (resetBotMemoryId && selectedPathRef.current?.startsWith(`bots/${resetBotMemoryId}/`)) {
              setSelectedPath(null); setActiveFile(null);
            }
            setFilesReloadNonce((n) => n + 1); setFileReloadNonce((n) => n + 1); setHistoryReloadNonce((n) => n + 1);
          }}
          promptDrawerOpen={promptDrawerOpen}
          promptLoading={promptLoading}
          promptError={promptError}
          promptPreview={promptPreview}
          promptBotId={promptBotId}
          botsList={botsList}
          onSelectPromptBot={(botId) => { setPromptBotId(botId); loadEffectivePrompt(botId); }}
          onClosePromptDrawer={() => setPromptDrawerOpen(false)}
        />
      </div>
    </V1Boundary>
  );
}

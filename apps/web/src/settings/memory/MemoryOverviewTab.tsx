// Overview tab for Settings > Memory (search + scope filter, folder tree, preview/editor).
import type {
  MemoryFileDocument,
  MemoryFileEntry,
  MemoryScope,
  MemorySearchResult,
  MemoryStatusSnapshot,
} from "../../host/memory.ts";
import { useWebT } from "../../i18n/index.ts";
import { Button, text } from "../../providers/ui.tsx";
import { MemoryEditor, type MemoryEditConflict } from "./MemoryEditor.tsx";
import { MemoryFileTree } from "./MemoryFileTree.tsx";
import { MemoryFileView } from "./MemoryFileView.tsx";
import { MemorySearchPanel, type MemorySearchBotOption } from "./MemorySearchPanel.tsx";
import { type MemoryOverviewScopeFilter } from "./memoryViewModel.ts";

export interface MemoryOverviewTabProps {
  readonly status: MemoryStatusSnapshot;
  readonly dreamStage: string | null;
  readonly bots: readonly MemorySearchBotOption[];
  readonly overviewScope: MemoryOverviewScopeFilter;
  readonly searchQuery: string;
  readonly activeSearchQuery: string;
  readonly searchScope: MemoryScope | "all";
  readonly searchLoading: boolean;
  readonly searchError: string | null;
  readonly searchResult: MemorySearchResult | null;
  readonly files: readonly MemoryFileEntry[];
  readonly filesLoading: boolean;
  readonly filesError: string | null;
  readonly creatingPage: boolean;
  readonly expandedFolders: ReadonlySet<string>;
  readonly selectedPath: string | null;
  readonly activeFile: MemoryFileDocument | null;
  readonly fileLoading: boolean;
  readonly fileError: string | null;
  readonly showHistory: boolean;
  readonly removingFile: boolean;
  readonly editing: boolean;
  readonly editBaseContent: string;
  readonly savingEdit: boolean;
  readonly editError: string | null;
  readonly editConflict: MemoryEditConflict | null;
  readonly requireShrinkConfirm: boolean;
  readonly pendingDiscardPath: string | null;
  readonly nowMs: number;
  readonly nowIso: string;
  readonly onOverviewScopeChange: (next: MemoryOverviewScopeFilter) => void;
  readonly onSearchQueryChange: (next: string) => void;
  readonly onSearchScopeChange: (next: MemoryScope | "all") => void;
  readonly onSearchSubmit: (query: string, scope: MemoryScope | "all") => void;
  readonly onSearchClear: () => void;
  readonly onToggleFolder: (folderKey: string) => void;
  readonly onSelectFile: (path: string) => void;
  readonly onCreatePage: (path: string, initialContent: string) => void;
  readonly onOpenConflicts: () => void;
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
  readonly onToggleHistory: () => void;
  readonly onStartEdit: () => void;
  readonly onRemoveFile: () => void;
  readonly onOpenEffectivePrompt: () => void;
  readonly onForgetFile: () => void;
  readonly onForgetHistoryLine: (sentence: string) => void;
  readonly onEditorDirtyChange: (dirty: boolean) => void;
  readonly onConfirmDiscard: () => void;
  readonly onCancelDiscard: () => void;
  readonly onCancelEdit: () => void;
  readonly onSaveEdit: (content: string, options?: { readonly allowShrink?: boolean }) => void;
  readonly onLoadTheirs: () => void;
  readonly onKeepMine: (content: string) => void;
  readonly onDismissShrinkPrompt: () => void;
}

export function MemoryOverviewTab({
  status,
  dreamStage,
  bots,
  overviewScope,
  searchQuery,
  activeSearchQuery,
  searchScope,
  searchLoading,
  searchError,
  searchResult,
  files,
  filesLoading,
  filesError,
  creatingPage,
  expandedFolders,
  selectedPath,
  activeFile,
  fileLoading,
  fileError,
  showHistory,
  removingFile,
  editing,
  editBaseContent,
  savingEdit,
  editError,
  editConflict,
  requireShrinkConfirm,
  pendingDiscardPath,
  nowMs,
  nowIso,
  onOverviewScopeChange,
  onSearchQueryChange,
  onSearchScopeChange,
  onSearchSubmit,
  onSearchClear,
  onToggleFolder,
  onSelectFile,
  onCreatePage,
  onOpenConflicts,
  onOpenThread,
  onToggleHistory,
  onStartEdit,
  onRemoveFile,
  onOpenEffectivePrompt,
  onForgetFile,
  onForgetHistoryLine,
  onEditorDirtyChange,
  onConfirmDiscard,
  onCancelDiscard,
  onCancelEdit,
  onSaveEdit,
  onLoadTheirs,
  onKeepMine,
  onDismissShrinkPrompt,
}: MemoryOverviewTabProps) {
  const webT = useWebT();
  const isBudgetFull =
    status.budget.overHardCap ||
    (status.budget.filesHardBytes > 0 && status.budget.filesBytes >= status.budget.filesHardBytes);

  return (
    <div
      role="tabpanel"
      id="memory-panel-overview"
      aria-labelledby="memory-tab-overview"
      data-memory-panel="overview"
      style={{ display: "flex", flexDirection: "column", gap: 14 }}
    >
      {isBudgetFull ? (
        <div
          role="alert"
          data-memory-full-banner=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-danger, #D83A3A)",
            borderRadius: 10,
            padding: "10px 14px",
            ...text(12, "var(--goat2-danger, #D83A3A)", 500),
          }}
        >
          {webT("settings.memory.storage.fullBanner")}
        </div>
      ) : null}

      {status.conflictCount > 0 ? (
        <div
          role="status"
          data-memory-conflicts-alert=""
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            flexWrap: "wrap",
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-status-warn, #C27A0E)",
            borderRadius: 10,
            padding: "10px 14px",
          }}
        >
          <span style={text(12, "var(--goat2-status-warn, #C27A0E)", 500)}>
            {status.conflictCount === 1
              ? webT("settings.memory.file.conflictOne")
              : webT("settings.memory.file.conflictOther", { count: status.conflictCount })}
          </span>
          <Button onClick={onOpenConflicts}>
            {webT("settings.memory.sync.reviewConflicts", { count: status.conflictCount })}
          </Button>
        </div>
      ) : null}

      <MemorySearchPanel
        query={searchQuery}
        activeQuery={activeSearchQuery}
        scope={searchScope}
        overviewScope={overviewScope}
        onOverviewScopeChange={onOverviewScopeChange}
        bots={bots}
        loading={searchLoading}
        error={searchError}
        result={searchResult}
        nowMs={nowMs}
        onQueryChange={onSearchQueryChange}
        onScopeChange={onSearchScopeChange}
        onSubmit={onSearchSubmit}
        onClear={onSearchClear}
        onSelectFile={onSelectFile}
        onOpenThread={onOpenThread}
      />

      <section
        aria-label={webT("settings.memory.browserAria")}
        data-memory-browser=""
        style={{
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          border: "1px solid var(--goat2-border, #ECECEC)",
          borderRadius: 12,
          display: "grid",
          gridTemplateColumns: "minmax(220px, 260px) minmax(0, 1fr)",
          minHeight: 400,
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
            scopeFilter={overviewScope}
            creatingPage={creatingPage}
            nowIso={nowIso}
            expandedFolders={expandedFolders}
            onToggleFolder={onToggleFolder}
            onSelectFile={onSelectFile}
            onCreatePage={onCreatePage}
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
              kind={activeFile.kind}
              initialContent={editBaseContent}
              saving={savingEdit}
              error={editError}
              conflict={editConflict}
              requireShrinkConfirm={requireShrinkConfirm}
              dreamStage={dreamStage}
              pendingDiscardPath={pendingDiscardPath}
              onDirtyChange={onEditorDirtyChange}
              onConfirmDiscard={onConfirmDiscard}
              onCancelDiscard={onCancelDiscard}
              onCancel={onCancelEdit}
              onSave={onSaveEdit}
              onLoadTheirs={onLoadTheirs}
              onKeepMine={onKeepMine}
              onDismissShrinkPrompt={onDismissShrinkPrompt}
            />
          ) : (
            <MemoryFileView
              file={activeFile}
              loading={fileLoading}
              loadingHistory={fileLoading && showHistory}
              error={fileError}
              showHistory={showHistory}
              nowMs={nowMs}
              dreamStage={dreamStage}
              removing={removingFile}
              onToggleHistory={onToggleHistory}
              onEdit={onStartEdit}
              onRemoveFile={onRemoveFile}
              onOpenEffectivePrompt={onOpenEffectivePrompt}
              onForgetFile={onForgetFile}
              onForgetHistoryLine={onForgetHistoryLine}
              onSelectFile={onSelectFile}
            />
          )}
        </div>
      </section>
    </div>
  );
}

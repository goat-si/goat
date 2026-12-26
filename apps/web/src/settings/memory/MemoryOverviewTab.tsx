// Overview tab for Settings > Memory (search + scope filter, folder tree, preview/editor).
import type {
  MemoryFileDocument,
  MemoryFileEntry,
  MemoryScope,
  MemorySearchResult,
  MemoryStatusSnapshot,
} from "../../host/memory.ts";
import { HostErrorText } from "../../i18n/HostErrorText";
import { useWebT } from "../../i18n/index.ts";
import { SettingsBackToList, SettingsListDetail } from "../SettingsListDetail.tsx";
import { Button, text } from "../../providers/ui.tsx";
import type { MemoryEditConflict } from "./MemoryEditor.tsx";
import { MemoryFileTree } from "./MemoryFileTree.tsx";
import { MemoryFileView } from "./MemoryFileView.tsx";
import { MemoryNotSavedNotice } from "./MemoryNotSavedNotice.tsx";
import { MemorySearchPanel, type MemorySearchBotOption } from "./MemorySearchPanel.tsx";
import { type MemoryOverviewScopeFilter } from "./memoryViewModel.ts";
import { deferredSurface } from "../../deferredSurface.ts";
import { webT } from "../../i18n/index.ts";
import { CARD_SURFACE } from "../../cardSurface.ts";

// PR-057: the rich editor (TipTap starter kit, ProseMirror plugins, the markdown codec) is its own chunk. Opening a file
// fetches it, and Edit waits for it with the file still shown, so the editor never opens blank; a chunk that did not
// load says so in the editor's place with a retry.
function MemoryEditorLoadFailed({ retry }: { readonly retry: () => void }) {
  return (
    <div data-memory-editor-load-failed="" role="alert" style={{ display: "flex", flexDirection: "column", alignItems: "flex-start" }}>
      <p style={{ margin: "0 0 8px", ...text(13, "var(--fg-muted)") }}>{webT("app.chunkLoadFailed")}</p>
      <Button onClick={retry}>{webT("app.errorBoundary.tryAgain")}</Button>
    </div>
  );
}
const MemoryEditor = deferredSurface(() => import("./MemoryEditor.tsx").then((m) => m.MemoryEditor), {
  failed: MemoryEditorLoadFailed,
});
/** Fetch the editor ahead of Edit (a file opened in the overview). Never rejects: a failed fetch shows in its place. */
const prefetchMemoryEditor = (): Promise<void> => MemoryEditor.preload().catch(() => undefined);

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
  /** Files whose save failed. The open one shows that itself. */
  readonly notSaved: readonly string[];
  /** Drill-down (narrow card): the file list shows first; picking a file opens it; Back shows the list again. */
  readonly listShown: boolean;
  readonly onListShownChange: (shown: boolean) => void;
  readonly requireShrinkConfirm: boolean;
  /** What the editor holds now: the base content, or the unsaved edit of it. */
  readonly editText: string;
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
  readonly onResetBotMemory?: ((botId: string) => void) | undefined;
  readonly onForgetHistoryLine: (sentence: string) => void;
  readonly onEditText: (text: string) => void;
  readonly onCancelEdit: () => void;
  readonly onSaveEdit: (content: string, options?: { readonly allowShrink?: boolean }) => void;
  readonly onLoadTheirs: () => void;
  readonly onKeepMine: (content: string) => void;
  readonly onDismissShrinkPrompt: () => void;
  readonly onRetryFiles?: (() => void) | undefined;
  readonly onRetryFile?: (() => void) | undefined;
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
  notSaved,
  listShown,
  onListShownChange,
  requireShrinkConfirm,
  editText,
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
  onResetBotMemory,
  onForgetHistoryLine,
  onEditText,
  onCancelEdit,
  onSaveEdit,
  onLoadTheirs,
  onKeepMine,
  onDismissShrinkPrompt,
  onRetryFiles,
  onRetryFile,
}: MemoryOverviewTabProps) {
  const webT = useWebT();
  // Picking the file that is already open only shows it again: re-selecting it would reset the page's file state and
  // drop an edit in progress.
  const openFile = (path: string) => {
    void prefetchMemoryEditor();
    onListShownChange(false);
    if (path !== selectedPath) onSelectFile(path);
  };
  const isBudgetFull =
    status.budget.overHardCap ||
    (status.budget.filesHardBytes > 0 && status.budget.filesBytes >= status.budget.filesHardBytes);

  return (
    <div
      role="region"
      id="memory-panel-overview"
      aria-label={webT("settings.memory.tab.overview")}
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
            borderRadius: "var(--radius-control)",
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
            borderRadius: "var(--radius-control)",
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

      <MemoryNotSavedNotice files={notSaved.filter((path) => path !== selectedPath)} onOpen={openFile} />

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
        onSelectFile={openFile}
        onOpenThread={onOpenThread}
      />

      <section
        aria-label={webT("settings.memory.browserAria")}
        data-memory-browser=""
        style={{
          ...CARD_SURFACE,
          display: "flex",
          minHeight: 400,
          overflow: "hidden",
        }}
      >
        {/* UX audit R4/R10: under ~600 px the browser drills down (file list, then the file under a Back control). Back only
            shows the list again; the file and any edit in progress stay mounted. */}
        <SettingsListDetail compact open={selectedPath !== null && !listShown}>
        <div
          data-settings-ld-list=""
          style={{
            borderRight: "1px solid var(--goat2-border, #ECECEC)",
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            boxSizing: "border-box",
            flexShrink: 0,
            padding: "14px 10px",
            overflowY: "auto",
            width: 250,
            minWidth: 0,
          }}
        >
          {/* Its own editor names the problem, but the list stands in place of it now. */}
          {listShown && selectedPath !== null && notSaved.includes(selectedPath) ? (
            <div data-settings-ld-instead=""><MemoryNotSavedNotice files={[selectedPath]} onOpen={openFile} /></div>
          ) : null}
          {filesError ? (
            <div
              role="alert"
              style={{
                padding: "0 8px 8px",
                display: "flex",
                flexDirection: "column",
                alignItems: "flex-start",
                gap: 6,
                ...text(12, "var(--goat2-danger-text, var(--goat2-danger, #B42318))"),
              }}
            >
              <HostErrorText message={filesError} />
              {onRetryFiles ? <Button onClick={onRetryFiles}>{webT("settings.memory.retry")}</Button> : null}
            </div>
          ) : null}
          <MemoryFileTree
            files={files}
            selectedPath={selectedPath}
            loading={filesLoading}
            failed={filesError !== null}
            scopeFilter={overviewScope}
            botNames={new Map(bots.map((bot) => [bot.botId, bot.name]))}
            creatingPage={creatingPage}
            nowIso={nowIso}
            expandedFolders={expandedFolders}
            onToggleFolder={onToggleFolder}
            onSelectFile={openFile}
            onCreatePage={onCreatePage}
            onResetScope={overviewScope !== "all" ? () => onOverviewScopeChange("all") : undefined}
          />
        </div>

        <div
          data-settings-ld-detail=""
          style={{
            padding: "16px 20px",
            minWidth: 0,
            flex: "1 1 0%",
            display: "flex",
            flexDirection: "column",
          }}
        >
          <SettingsBackToList list={webT("settings.memory.tree.aria")} onBack={() => onListShownChange(true)} />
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
              initialText={editText}
              onTextChange={onEditText}
              onCancel={onCancelEdit}
              onSave={onSaveEdit}
              onLoadTheirs={onLoadTheirs}
              onKeepMine={onKeepMine}
              onDismissShrinkPrompt={onDismissShrinkPrompt}
            />
          ) : (
            <MemoryFileView
              file={activeFile}
              entry={activeFile ? files.find((candidate) => candidate.path === activeFile.path) : undefined}
              loading={fileLoading}
              loadingHistory={fileLoading && showHistory}
              error={fileError}
              showHistory={showHistory}
              nowMs={nowMs}
              dreamStage={dreamStage}
              removing={removingFile}
              onToggleHistory={onToggleHistory}
              onEdit={() => { void prefetchMemoryEditor().then(onStartEdit); }}
              onRemoveFile={onRemoveFile}
              onOpenEffectivePrompt={onOpenEffectivePrompt}
              onForgetFile={onForgetFile}
              onResetBotMemory={
                onResetBotMemory && activeFile?.path.startsWith("bots/")
                  ? () => {
                      const targetBotId = activeFile.path.split("/")[1];
                      if (targetBotId) onResetBotMemory(targetBotId);
                    }
                  : undefined
              }
              onForgetHistoryLine={onForgetHistoryLine}
              onSelectFile={openFile}
              onRetry={onRetryFile}
            />
          )}
        </div>
        </SettingsListDetail>
      </section>
    </div>
  );
}

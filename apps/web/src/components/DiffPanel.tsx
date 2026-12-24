// Adapted from GOAT v1 apps/web/src/components/DiffPanel.tsx @916b5ccc1b2 (lane P3-D, docs/PROVENANCE.md; owner decisions
// in PRD part3/diff.md sections 3 and 7). The header row, toolbar, file tree, code view and empty states are v1's. GOAT 2
// changes, each marked "GOAT 2" below: the thread, its folder and its running run come in as props (GOAT 2 has no v1
// route or thread shell); every scope reads the host's list first and each file's patch when it is shown or opened
// (v1's patchesDeferred path, now for turns too: PRD diff.md section 5); the scopes are This turn (the default, following
// the newest turn), a chosen turn, Thread, Uncommitted, Staged, Unstaged and Branch vs base;
// full-file context loading reads blobs from the host's issued (from, to) commits via vcs_diff_file_contents.
import { DiffFileCollapseToggle } from "./diffs/DiffFileCollapseToggle";
import { useWordWrap } from "~/hooks/useWordWrap";
import { DiffFileHeaderSuffix } from "./diffs/DiffFileHeaderSuffix";
import { GIT_REVIEW_SCOPES, type GitReviewScope } from "~/lib/reviewScopes.ts";
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import { RefreshIcon } from "~/components/ui/refresh-icon";
import { useAtomValue } from "@effect/atom-react";
import type { FileDiffContentsLoader, FileDiffMetadata } from "@pierre/diffs";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "~/lib/atomCommands.ts";
import { safeErrorLogAttributes } from "@goat2/client/safe-error-log";
import {
  CHECKPOINT_DIFF_TRUNCATED_MARKER,
  type ScopedThreadRef,
  type RunId,
} from "@goat2/contracts";
import {
  ArrowRightIcon,
  CheckIcon,
  ChevronDownIcon,
  Columns2Icon,
  FlaskConicalIcon,
  FolderTreeIcon,
  PilcrowIcon,
  Rows3Icon,
  TextWrapIcon,
} from "~/components/solar";
import { ChevronsDownUpIcon, ChevronsUpDownIcon } from "~/components/solar";
import * as Schema from "effect/Schema";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { useDiffViewControls } from "./diffs/useDiffViewControls";
import { useOpenInPreferredEditor } from "../editorPreferences";
import { useFileContextMenuHandler } from "../fileContextMenu";
import { type DraftId } from "../composerDraftStore";
import { diffRepositoryRoot, openDiffFilePrimaryAction } from "../diffFileActions";
import { usePanelThreadRef } from "../rightPanel/panelThreadContext";
import { revisionedQuery } from "~/state/revisionedQuery";
import { cn } from "~/lib/utils";
import { useWebT } from "~/timeline/webI18n";
import {
  type DiffPanelSelection,
  selectThreadDiffPanelSelection,
  useDiffPanelSessionStore,
  useDiffPanelStore,
} from "../diffPanelStore";
import { useLocalStorage } from "../hooks/useLocalStorage";
import { isTestChangedFile } from "@goat2/shared/changedFileKind";
import { useHideTestFiles } from "./diffs/useHideTestFiles";
import { useRenderedAppearance } from "../hooks/useTheme";
import { useStableCallback } from "../hooks/useStableCallback";
import {
  findPatchFile,
  getDiffCollapseIconClassName,
  getDiffLineStat,
  getRenderablePatch,
  resolveDiffThemeName,
  resolveFileDiffPath,
} from "../lib/diffRendering";
import { selectVisibleDiffFiles } from "./DiffPanel.logic";
import { DiffPanelAwaitingCheckpoint, useDiffPanelTurn } from "./diffs/DiffPanelTurn";
import { PREFERRED_HIGHLIGHTER } from "../lib/syntaxHighlighting";
import { areAllDiffFilesCollapsed, toggleAllDiffFiles } from "../lib/diffCollapse";
import { LIVE_REFRESH_MIN_INTERVAL_MS, useLiveRefresh } from "../hooks/useLiveRefresh";
import { useClientSettings, updateClientSettings } from "../hooks/useSettings";
import { formatShortTimestamp } from "../timestampFormat";
import { DiffPanelLoadingState, DiffPanelShell, type DiffPanelMode } from "./DiffPanelShell";
import { DiffStatLabel } from "./chat/DiffStatLabel";
import { AnnotatableCodeView } from "./diffs/AnnotatableCodeView";
import { DiffFileTree } from "./diffs/DiffFileTree";
import { diffFileTreeEntries } from "./diffs/diffFileTree.logic";
import { Button, InlineButton } from "./ui/button";
import { ToggleGroup, Toggle } from "./ui/toggle-group";
import { Separator } from "./ui/separator";
import { Switch } from "./ui/switch";
import {
  Combobox,
  ComboboxEmpty,
  ComboboxSearchInput,
  ComboboxItem,
  ComboboxList,
  ComboboxPopup,
  ComboboxTrigger,
} from "./ui/combobox";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "./ui/menu";
import { Tooltip, TooltipPopup, TooltipTrigger } from "./ui/tooltip";
import { useEnvironmentQuery } from "../state/query";
import { serverEnvironment } from "../state/server";
import { useAtomCommand } from "../state/use-atom-command";
import {
  goat2DiffPreviewInput,
  reviewEnvironment,
  useChangesScopeStore,
  useGoat2BranchRefs,
  useGoat2DiffList,
} from "../state/review";
import { buildBaseRefChoices, filterBaseRefChoices } from "../lib/baseRefChoices";
import { createGitDiffFileContentsLoader } from "../lib/diffFileContents";

import { getCachedFileEntry } from "./diffs/cachedFileEntry";
import { useReviewFilePatches } from "./diffs/useReviewFilePatches";
import { DiffFileLoadingBoundary } from "./diffs/DiffFileLoadingBoundary";
// GOAT 2 (diff hunk actions): per-hunk Stage / Unstage / Revert in an edited file's sticky header.
import { HunkActionsMenu } from "../changes/HunkActionsMenu";
import "../i18n/groups/threadView.ts";

type DiffThemeType = "light" | "dark";
const AUTOMATIC_BASE_REF = "__automatic_base_ref__";
const DIFF_FILE_TREE_STORAGE_KEY = "goat.diffFileTreeOpen";
const EMPTY_COLLAPSED_DIFF_FILE_KEYS: ReadonlySet<string> = new Set();
const EMPTY_AVAILABLE_EDITORS: ReadonlyArray<import("@goat2/contracts").EditorId> = [];

interface DiffPanelProps {
  checkpointControls?: ReactNode;
  mode?: DiffPanelMode;
  composerDraftTarget: ScopedThreadRef | DraftId;
  workspaceMutationId: string | null;
  visible: boolean;
  /** GOAT 2: the thread, its folder and its running run (v1 read them from the route and the thread shell). */
  threadRef: ScopedThreadRef | null;
  /** The folder of the thread whose panel this is, when it can differ from cwd. */
  panelCwd?: string | null | undefined;
  cwd: string | null;
  activeRunId: RunId | null;
  /** GOAT 2: external file reveal request (e.g. ChangesFilterToolbar chip click) for any diff scope. */
  revealFileRequest?: { readonly filePath: string; readonly requestId: number } | null;
  /** GOAT 2: default selection when the thread has no stored selection yet (human -> branch, bot/worker -> latest turn). */
  defaultSelection?: DiffPanelSelection;
  /** GOAT 2: optional external file filter predicate (ChangesFilterToolbar) applied to rendered files and file tree. */
  fileFilter?:
    | ((file: {
        readonly path: string;
        readonly previousPath?: string | null;
        readonly changeType?: string | null;
      }) => boolean)
    | null;
  /** GOAT 2: clears the active external file filter from DiffPanel's empty-filter state. */
  onResetFileFilter?: (() => void) | null;
  /** GOAT 2 (C-3b): numbers of the pull requests linked to the thread (its card); none disables the Pull request scope. */
  linkedPullRequestNumbers?: ReadonlyArray<number>;
}

/** GOAT 2: with nothing chosen the tab shows This turn and follows the newest turn (PRD diff.md decision 1). */
const LATEST_TURN = "goat2:latest-turn" as RunId;
const LATEST_TURN_SELECTION = { kind: "turn", turnId: LATEST_TURN, filePath: null, revealRequestId: 0 } as const;

export default function DiffPanel({
  checkpointControls,
  mode = "inline",
  composerDraftTarget,
  workspaceMutationId,
  visible,
  threadRef,
  panelCwd,
  cwd,
  activeRunId,
  revealFileRequest = null,
  defaultSelection = LATEST_TURN_SELECTION,
  fileFilter = null,
  onResetFileFilter = null,
  linkedPullRequestNumbers = [],
}: DiffPanelProps) {
  const t = useWebT();
  const resolvedTheme = useRenderedAppearance();
  const settings = useClientSettings((settings) => ({
    diffFilesCollapsed: settings.diffFilesCollapsed,
    diffIgnoreWhitespace: settings.diffIgnoreWhitespace,
    diffLayout: settings.diffLayout,
    timestampFormat: settings.timestampFormat,
    wordWrap: settings.wordWrap,
  }));
  const diffLayout = settings.diffLayout;
  const [wordWrap, setWordWrapOverride] = useWordWrap(settings.wordWrap);
  const diffIgnoreWhitespace =
    useDiffPanelSessionStore((state) => state.ignoreWhitespace) ?? settings.diffIgnoreWhitespace;
  // GOAT 2 (PRD diff.md decision 8, review-pane.md 4-1): until the tree is toggled on this device it is open when the
  // shown scope has two or more files and closed for one (v1 kept it closed by default).
  const [storedFileTreeOpen, setFileTreeOpen] = useLocalStorage(
    DIFF_FILE_TREE_STORAGE_KEY,
    null,
    Schema.NullOr(Schema.Boolean),
  );
  const [hideTestFiles, setHideTestFiles] = useHideTestFiles();
  const [baseRefQuery, setBaseRefQuery] = useState("");
  // GOAT 2: the thread and its folder come from the right panel (v1 useThreadRouteRef, useQuietThreadShell, useProject).
  const routeThreadRef = threadRef;
  // The diff is this thread's; its files open in the panel around it (a Side Chat's diff shows in its main thread's).
  const panelRef = usePanelThreadRef(threadRef);
  const activeThreadId = routeThreadRef?.threadId ?? null;
  const activeThread = routeThreadRef && cwd ? { environmentId: routeThreadRef.environmentId } : null;
  const canReadFiles = true;
  const activeCwd = cwd ?? undefined;
  // GOAT 2: the host lists repository-relative paths and this folder stands for the repository (v1 diffRepositoryRoot).
  const activeRepositoryRoot = activeCwd;
  const availableEditors =
    useAtomValue(serverEnvironment.availableEditorsAtom(activeThread?.environmentId ?? null)) ??
    EMPTY_AVAILABLE_EDITORS;
  const onFileContextMenu = useFileContextMenuHandler(activeThread?.environmentId ?? null);
  const openInPreferredEditor = useOpenInPreferredEditor(
    activeThread?.environmentId ?? null,
    availableEditors,
    activeCwd,
    activeThreadId,
  );
  const threadKey = routeThreadRef ? scopedThreadKey(routeThreadRef) : null;
  const storedSelection = useDiffPanelStore((state) =>
    routeThreadRef ? selectThreadDiffPanelSelection(state.byThreadKey, routeThreadRef) : null,
  );
  const hasStoredSelection = useDiffPanelStore((state) =>
    threadKey ? state.byThreadKey[threadKey] !== undefined : false,
  );
  const threadScope = useChangesScopeStore((state) =>
    threadKey ? state.threadScope[threadKey] === true : false,
  );
  const diffSelection =
    hasStoredSelection && storedSelection ? storedSelection : defaultSelection;
  // GOAT 2: which host scope this selection reads (PRD diff.md section 3).
  const hostScope =
    threadScope && diffSelection.kind !== "tool-call"
      ? "thread"
      : diffSelection.kind === "tool-call"
        ? null
        : diffSelection.kind;
  const selectedRunId = diffSelection.kind === "turn" && !threadScope ? diffSelection.turnId : null;
  const isGitSelection = diffSelection.kind !== "tool-call";
  const selectedGitScope =
    diffSelection.kind === "turn" || diffSelection.kind === "tool-call"
      ? "branch"
      : diffSelection.kind;
  const selectedBaseRef = diffSelection.kind === "branch" ? diffSelection.baseRef : null;
  const selectedFilePath =
    diffSelection.kind === "turn" || diffSelection.kind === "tool-call"
      ? diffSelection.filePath
      : null;
  const selectedFileRevealRequestId =
    diffSelection.kind === "turn" || diffSelection.kind === "tool-call"
      ? diffSelection.revealRequestId
      : 0;
  const branchDiffPreviewInput =
    hostScope && activeThreadId && activeCwd
      ? goat2DiffPreviewInput({
          cwd: activeCwd,
          threadId: activeThreadId,
          scope: hostScope,
          runId: selectedRunId && selectedRunId !== LATEST_TURN ? selectedRunId : undefined,
          baseRef: selectedBaseRef,
          ignoreWhitespace: diffIgnoreWhitespace,
        })
      : undefined;
  const hostList = useGoat2DiffList(branchDiffPreviewInput);
  const isNotGitRepository =
    hostList?.state === "not_repository" ||
    (hostList?.state === "unavailable" &&
      typeof hostList.message === "string" &&
      /not a git repository/i.test(hostList.message));
  const isGitRepo = !isNotGitRepository;
  // GOAT 2: the turns come from the host's checkpoint index (v1 useThreadCheckpointSummaries), newest first.
  const orderedTurnDiffSummaries = (hostList?.turns ?? [])
    .flatMap((turn) =>
      turn.turn > 0 && turn.runId
        ? [{ runId: turn.runId as RunId, checkpointTurnCount: turn.turn, completedAt: turn.capturedAt }]
        : [],
    )
    .toSorted((left, right) => right.checkpointTurnCount - left.checkpointTurnCount);
  const { edit } = useDiffPanelTurn({
    threadRef: routeThreadRef,
    workspaceRoot: activeCwd,
    selection: diffSelection.kind === "tool-call" ? diffSelection : { kind: "uncommitted" },
    orderedSummaries: orderedTurnDiffSummaries,
    environmentId: activeThread?.environmentId,
    ignoreWhitespace: diffIgnoreWhitespace,
    activeRunId,
    latestRunId: activeRunId,
  });
  // GOAT 2: the host applies v1 resolveDiffPanelTurn (crates/goat2-host/src/checkpoint/mod.rs turn_list).
  const awaitingCheckpoint =
    hostScope === "turn" && hostList?.state === "waiting_for_checkpoint";
  const selectedRunActive = awaitingCheckpoint && activeRunId !== null && hostList?.runId === activeRunId;
  const selectedTurn =
    hostScope === "turn" && hostList?.state === "ready" && hostList.runId && hostList.turn !== undefined
      ? { runId: hostList.runId as RunId, checkpointTurnCount: hostList.turn }
      : undefined;

  const selectedCheckpointTurnCount = selectedTurn?.checkpointTurnCount;
  const latestTurn = orderedTurnDiffSummaries[0];
  const followsLatest = selectedRunId === LATEST_TURN;
  // GOAT 2 (C-3b): with one linked pull request the scope names it; with several the host picks one (pr_scope.rs).
  const pullRequestScopeLabel =
    linkedPullRequestNumbers.length === 1
      ? `${GIT_REVIEW_SCOPES.pr.title} #${linkedPullRequestNumbers[0]}`
      : GIT_REVIEW_SCOPES.pr.title;
  const selectedScopeLabel =
    diffSelection.kind === "tool-call"
      ? t("threadView.scopeEdit")
      : hostScope === "thread"
        ? t("threadView.scopeThread")
        : hostScope === "branch"
          ? t("threadView.scopeBranch")
          : hostScope === "pr"
            ? pullRequestScopeLabel
            : selectedRunId === null
          ? GIT_REVIEW_SCOPES[selectedGitScope].title
          : followsLatest || awaitingCheckpoint || selectedTurn?.runId === latestTurn?.runId
            ? t("threadView.scopeTurn")
            : t("threadView.turnNumber", { turn: selectedCheckpointTurnCount ?? "?" });
  const reviewSectionId = selectedTurn
    ? "turn:" + selectedTurn.runId
    : hostScope === "thread"
      ? "thread"
      : (edit?.sectionId ?? selectedGitScope);
  const collapseScopeKey = routeThreadRef
    ? routeThreadRef.environmentId + ":" + routeThreadRef.threadId + ":" + reviewSectionId
    : null;
  const codeViewMountKey = collapseScopeKey ?? reviewSectionId;
  // Sent to the agent with a review comment, so it is English in every interface language.
  const reviewSectionTitle = selectedTurn
    ? "Turn " + String(selectedCheckpointTurnCount ?? "?")
    : hostScope === "thread"
      ? "Thread"
      : (edit && "Edit") || GIT_REVIEW_SCOPES[selectedGitScope].agentTitle;
  const shownSectionTitle = selectedTurn
    ? t("threadView.turnNumber", { turn: selectedCheckpointTurnCount ?? "?" })
    : hostScope === "thread"
      ? t("threadView.scopeThread")
      : edit
        ? t("threadView.scopeEdit")
        : GIT_REVIEW_SCOPES[selectedGitScope].title;
  const canRefreshGitDiff = isGitRepo && isGitSelection && activeThread != null && activeCwd != null;
  const branchDiffPreview = useEnvironmentQuery(
    branchDiffPreviewInput && activeThread
      ? revisionedQuery(
          reviewEnvironment.diffPreview({
            environmentId: activeThread.environmentId,
            input: branchDiffPreviewInput,
          }),
          canRefreshGitDiff ? workspaceMutationId : undefined,
        )
      : null,
  );
  // GOAT 2: a turn that just ended is captured after run.finished; read again until its checkpoint is there.
  const refreshWhileSealing = branchDiffPreview.refresh;
  useEffect(() => {
    if (!awaitingCheckpoint || activeRunId !== null || !visible) return;
    const timer = setTimeout(refreshWhileSealing, 500);
    return () => clearTimeout(timer);
  }, [awaitingCheckpoint, activeRunId, visible, refreshWhileSealing, hostList]);
  const activeThreadRefreshKey = routeThreadRef
    ? routeThreadRef.environmentId + ":" + routeThreadRef.threadId
    : null;

  const selectedGitSource = branchDiffPreview.data?.sources[0];
  const comparisonHeadRef = selectedGitSource?.headRef ?? "HEAD";
  const comparisonBaseRef = selectedGitSource?.baseRef ?? selectedBaseRef ?? t("threadView.automatic");
  const refreshPreviewQuery = branchDiffPreview.refresh;
  const refreshDiffFromUserAction = refreshPreviewQuery;

  const preview = branchDiffPreview.data;
  const gitDiff = selectedGitSource?.diff;
  const turnPatch = edit;
  const selectedPatch = turnPatch ? turnPatch.data?.diff : gitDiff;
  const isSelectedPatchTruncated =
    (isGitSelection && selectedGitSource?.truncated === true) ||
    (selectedTurn !== undefined &&
      selectedPatch?.endsWith(CHECKPOINT_DIFF_TRUNCATED_MARKER) === true);
  const selectedPatchQuery = turnPatch ?? branchDiffPreview;
  const isLoadingSelectedPatch =
    selectedPatchQuery.isPending &&
    (selectedPatchQuery.data === null || (isGitSelection && preview?.incomplete === true));
  const selectedPatchError =
    selectedPatchQuery.error ?? (hostList?.state === "unavailable" ? (hostList.message ?? null) : null);
  const hasResolvedPatch = typeof selectedPatch === "string";
  const hasNoNetChanges =
    hasResolvedPatch &&
    (!isGitSelection || !preview?.incomplete) &&
    selectedPatch.trim().length === 0 &&
    (!selectedGitSource?.patchesDeferred || selectedGitSource.files?.length === 0);
  const lazySource =
    isGitSelection &&
    (selectedGitSource?.truncated || selectedGitSource?.patchesDeferred) &&
    selectedGitSource.files?.length
      ? selectedGitSource
      : null;
  const renderablePatch = getRenderablePatch(
    lazySource ? undefined : selectedPatch,
    "diff-panel:" + resolvedTheme,
    { compactPartialHunkOffsets: isGitSelection, ignoreWhitespace: edit?.ignoreWhitespace },
  );
  const fileStats = new Map(lazySource?.files?.map((file) => [file.path, file]));
  const sourceLineStat =
    isGitSelection && selectedGitSource?.files
      ? selectedGitSource.files.reduce(
          (total, file) => ({
            additions: total.additions + file.additions,
            deletions: total.deletions + file.deletions,
          }),
          { additions: 0, deletions: 0 },
        )
      : null;
  // GOAT 2: full-file context expansion via vcs_diff_file_contents over the host's issued (from, to) commits (v1 createGitDiffFileContentsLoader).
  const getDiffFileContents = useAtomCommand(reviewEnvironment.diffFileContents, {
    reportFailure: false,
  });
  const currentLoadDiffFiles: FileDiffContentsLoader | undefined =
    isGitSelection &&
    activeThread &&
    activeThreadId &&
    preview &&
    selectedGitSource &&
    hostList?.from &&
    hostList?.to
      ? createGitDiffFileContentsLoader(getDiffFileContents, {
          environmentId: activeThread.environmentId,
          cwd: preview.cwd,
          sourceKind: selectedGitSource.kind,
          baseRef: selectedGitSource.baseRef,
          headRef: selectedGitSource.headRef,
          cacheKey: selectedGitSource.diffHash,
          goat2: {
            threadId: activeThreadId,
            from: hostList.from,
            to: hostList.to,
          },
        })
      : undefined;
  const loadDiffFiles: FileDiffContentsLoader = useStableCallback(async (fileDiff) => {
    if (!currentLoadDiffFiles) {
      throw new Error("Diff file contents are unavailable for this selection.");
    }
    return currentLoadDiffFiles(fileDiff);
  });
  // GOAT 2: the branch base picker reads the folder's branches through the host's list_refs (v1 vcsEnvironment.listRefs).
  const canSelectBranchBase = hostScope === "branch" && isGitRepo;
  const branchRefsCwd = activeCwd;
  const localBranchRefs = useGoat2BranchRefs(
    canSelectBranchBase && branchRefsCwd ? { cwd: branchRefsCwd, refKind: "local", query: baseRefQuery } : null,
  );
  const remoteBranchRefs = useGoat2BranchRefs(
    canSelectBranchBase && branchRefsCwd ? { cwd: branchRefsCwd, refKind: "remote", query: baseRefQuery } : null,
  );
  const baseRefChoices = buildBaseRefChoices(
    localBranchRefs.data?.refs.filter((ref) => ref.name !== comparisonHeadRef) ?? [],
    remoteBranchRefs.data?.refs ?? [],
  );
  const matchingBaseRefChoices = filterBaseRefChoices(baseRefChoices, baseRefQuery);
  const valueForBaseRefChoice = (choice: (typeof baseRefChoices)[number]) =>
    selectedBaseRef && selectedBaseRef === choice.remote?.name
      ? selectedBaseRef
      : (choice.local?.name ?? choice.remote?.name ?? choice.id);
  const baseRefItems = [AUTOMATIC_BASE_REF, ...baseRefChoices.map(valueForBaseRefChoice)];
  const filteredBaseRefItems = [
    ...(baseRefQuery.trim().length === 0 ? [AUTOMATIC_BASE_REF] : []),
    ...matchingBaseRefChoices.map(valueForBaseRefChoice),
  ];
  const {
    scope: filePatchScope,
    isPending: areFilePatchesPending,
    fileStates,
    retry,
    requestFile,
    readyFilePaths,
    renderableFiles,
    settledFileCount,
    loadNextFiles,
  } = useReviewFilePatches({
    environmentId: activeThread?.environmentId,
    cwd: branchDiffPreview.data?.cwd,
    source: lazySource,
    baseRef: lazySource?.baseRef ?? selectedBaseRef,
    ignoreWhitespace: diffIgnoreWhitespace,
    theme: resolvedTheme,
    previewInput: branchDiffPreviewInput,
    preview: renderablePatch,
  });
  const refreshBranchDiffPreview = refreshPreviewQuery;
  // GOAT 2 (diff hunk actions): edited files in the Uncommitted, Unstaged and Staged scopes get per-hunk Stage /
  // Unstage / Revert in their sticky header; the diff re-reads after each change to the index or working tree.
  const renderHunkActions = (fileDiff: FileDiffMetadata) =>
    activeThreadId && activeCwd && !edit ? (
      <HunkActionsMenu
        fileDiff={fileDiff}
        scope={hostScope}
        threadId={activeThreadId}
        cwd={activeCwd}
        exact={!diffIgnoreWhitespace}
        onShowWhitespace={() => useDiffPanelSessionStore.getState().setIgnoreWhitespace(false)}
        onApplied={refreshBranchDiffPreview}
      />
    ) : null;
  // Edits outside GOAT bump no mutation id; showing the panel revalidates older reads.
  useLiveRefresh(
    branchDiffPreview.data !== null && !branchDiffPreview.isPending
      ? () => {
          if (Date.now() - branchDiffPreview.dataUpdatedAt < LIVE_REFRESH_MIN_INTERVAL_MS) return;
          refreshBranchDiffPreview();
        }
      : null,
    {
      enabled: visible && canReadFiles && canRefreshGitDiff,
      key: "diff:" + (activeThreadRefreshKey ?? ""),
      intervalMs: null,
      refreshOnShow: true,
    },
  );

  const isRefreshingDiff = branchDiffPreview.isPending || areFilePatchesPending;
  const renderableFileEntries = renderableFiles.map(getCachedFileEntry);
  const diffFileKeys = renderableFileEntries.map((file) => file.fileKey);
  const testFileCount = renderableFiles.filter((file) =>
    isTestChangedFile(resolveFileDiffPath(file)),
  ).length;
  const { selectedPatchFile, visibleFiles } = selectVisibleDiffFiles(
    renderableFiles,
    selectedFilePath,
    activeCwd,
    hideTestFiles,
  );
  // GOAT 2: apply ChangesFilterToolbar predicate to rendered diffs and file tree.
  const filteredVisibleFiles = fileFilter
    ? visibleFiles.filter((file) => {
        const path = resolveFileDiffPath(file);
        const stat = fileStats.get(path);
        return fileFilter({
          path,
          previousPath: stat?.previousPath ?? file.prevName ?? null,
          changeType: stat?.changeType ?? file.type,
        });
      })
    : visibleFiles;
  const visibleFileSet = new Set(filteredVisibleFiles);
  const isFileShown = (file: FileDiffMetadata) => visibleFileSet.has(file);
  const shownFileEntries = renderableFileEntries.filter(({ fileDiff }) => isFileShown(fileDiff));
  const shownFileKeys = shownFileEntries.map((file) => file.fileKey);
  const defaultCollapsedDiffFileKeys = settings.diffFilesCollapsed
    ? new Set(diffFileKeys)
    : EMPTY_COLLAPSED_DIFF_FILE_KEYS;
  const storedCollapsedDiffFileKeys = useDiffPanelSessionStore((state) =>
    collapseScopeKey ? state.collapsedFileKeysByScopeKey[collapseScopeKey] : undefined,
  );
  const collapsedDiffFileKeys = storedCollapsedDiffFileKeys ?? defaultCollapsedDiffFileKeys;
  const updateCollapsedDiffFiles = (
    update: (current: ReadonlySet<string>) => ReadonlySet<string>,
  ) => {
    if (!collapseScopeKey) return;
    useDiffPanelSessionStore
      .getState()
      .updateCollapsedFileKeys(collapseScopeKey, defaultCollapsedDiffFileKeys, update);
  };
  const codeViewFiles = shownFileEntries
    .filter(
      ({ fileDiff }) =>
        !lazySource || !readyFilePaths || readyFilePaths.has(resolveFileDiffPath(fileDiff)),
    )
    .map(({ fileDiff, fileKey, fileVersion }) => ({
      fileDiff,
      filePath: resolveFileDiffPath(fileDiff),
      fileKey,
      fileVersion,
      collapsed:
        collapsedDiffFileKeys.has(fileKey) || fileDiff.cacheKey?.endsWith(":pending") === true,
    }));
  const pendingFiles = renderableFiles.filter(
    (file) => file.cacheKey?.endsWith(":pending") && isFileShown(file),
  );
  const renderLoadingBoundary = () =>
    settledFileCount < renderableFiles.length && (!fileFilter || pendingFiles.length > 0) ? (
      <DiffFileLoadingBoundary
        load={loadNextFiles}
        count={renderableFiles.length - settledFileCount}
      />
    ) : null;
  const allDiffFilesCollapsed = areAllDiffFilesCollapsed(shownFileKeys, collapsedDiffFileKeys);
  const diffLineStat = sourceLineStat ?? getDiffLineStat(renderableFiles);
  const fileTreeOpen = storedFileTreeOpen ?? renderableFiles.length >= 2;
  const fileTreeEntries = diffFileTreeEntries(filteredVisibleFiles).map((entry) =>
    fileStates.get(entry.path)?.unknownChangeType ? { path: entry.path } : entry,
  );
  const treeRevealScope = JSON.stringify([collapseScopeKey, diffSelection]);
  const remainingFileCount = renderableFiles.length - settledFileCount;
  const {
    reveal: codeViewReveal,
    scroll: codeViewScroll,
    attach: attachCodeView,
    flush: flushCodeView,
  } = useDiffViewControls(
    treeRevealScope,
    collapseScopeKey,
    !isRefreshingDiff && remainingFileCount === 0,
    remainingFileCount > 0 ? loadNextFiles : null,
  );
  const revealDiffFile = useStableCallback((filePath: string) => {
    const index = renderableFileEntries.findIndex(
      (candidate) => resolveFileDiffPath(candidate.fileDiff) === filePath,
    );
    const file = renderableFileEntries[index];
    if (!file) return false;
    codeViewScroll.discard();
    updateCollapsedDiffFiles((current) => {
      const next = new Set(current);
      next.delete(file.fileKey);
      return next;
    });
    if (lazySource) requestFile(filePath);
    codeViewReveal.request(file.fileKey);
    return true;
  });

  const selectedPatchFilePath = selectedPatchFile ? resolveFileDiffPath(selectedPatchFile) : null;
  const externalRevealRef = useRef<{ selectionKey: string | null; propRequestId: number }>({
    selectionKey: null,
    propRequestId: 0,
  });
  useEffect(() => {
    // GOAT 2: ChangesFilterToolbar chip clicks reveal files across every scope (turn/thread/uncommitted/branch).
    if (
      revealFileRequest &&
      revealFileRequest.requestId !== externalRevealRef.current.propRequestId
    ) {
      const matched = findPatchFile(renderableFiles, revealFileRequest.filePath, activeCwd);
      const targetPath = matched ? resolveFileDiffPath(matched) : revealFileRequest.filePath;
      if (revealDiffFile(targetPath)) {
        externalRevealRef.current.propRequestId = revealFileRequest.requestId;
      }
      return;
    }
    if (!selectedPatchFilePath) {
      externalRevealRef.current.selectionKey = null;
      return;
    }
    const key = JSON.stringify([
      collapseScopeKey,
      reviewSectionId,
      selectedPatchFilePath,
      selectedFileRevealRequestId,
    ]);
    if (externalRevealRef.current.selectionKey === key) return;
    if (revealDiffFile(selectedPatchFilePath)) {
      externalRevealRef.current.selectionKey = key;
    }
  }, [
    collapseScopeKey,
    reviewSectionId,
    selectedPatchFilePath,
    selectedFileRevealRequestId,
    revealFileRequest,
    renderableFiles,
    activeCwd,
    revealDiffFile,
  ]);

  const openDiffFile = (filePath: string) => {
    openDiffFilePrimaryAction({
      threadRef: panelRef,
      panelCwd,
      filePath,
      activeCwd,
      repositoryRoot: activeRepositoryRoot,
      openInEditor: (targetPath) => {
        void (async () => {
          const result = await openInPreferredEditor(targetPath);
          if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
            console.warn("Failed to open diff file in editor.", {
              operation: "open-diff-file",
              ...(routeThreadRef
                ? {
                    environmentId: routeThreadRef.environmentId,
                    threadId: routeThreadRef.threadId,
                  }
                : {}),
              ...safeErrorLogAttributes(squashAtomCommandFailure(result)),
            });
          }
        })();
      },
    });
  };
  const toggleDiffFileCollapsed = useStableCallback((fileKey: string) => {
    updateCollapsedDiffFiles((current) => {
      const next = new Set(current);
      if (next.has(fileKey)) {
        next.delete(fileKey);
      } else {
        next.add(fileKey);
      }
      return next;
    });
  });
  // Find can ask again before the unfolded file reaches the viewer, so this must never fold.
  const unfoldDiffFile = useStableCallback((fileKey: string) => {
    updateCollapsedDiffFiles((current) => {
      if (!current.has(fileKey)) return current;
      const next = new Set(current);
      next.delete(fileKey);
      return next;
    });
  });

  const toggleDiffFileCollapse = () => {
    codeViewScroll.discard();
    updateCollapsedDiffFiles((current) => toggleAllDiffFiles(shownFileKeys, current));
  };

  const selectTurn = (runId: RunId) => {
    if (!routeThreadRef) return;
    useDiffPanelStore.getState().selectTurn(routeThreadRef, runId);
  };
  const selectGitScope = (scope: GitReviewScope) => {
    if (!routeThreadRef) return;
    useDiffPanelStore.getState().selectGitScope(routeThreadRef, scope);
  };
  const selectBranchBaseRef = (baseRef: string | null) => {
    if (!routeThreadRef) return;
    useDiffPanelStore.getState().selectBranchBaseRef(routeThreadRef, baseRef);
  };
  const selectedTurnValue = selectedTurn && !followsLatest ? `turn:${selectedTurn.runId}` : "";
  // GOAT 2: This turn follows the newest turn (no stored selection), Thread is GOAT 2's own scope.
  const selectedScopeValue =
    diffSelection.kind === "tool-call"
      ? ""
      : hostScope === "thread"
        ? "thread"
        : selectedRunId === null
          ? selectedGitScope
          : followsLatest
            ? "latest"
            : selectedTurnValue;
  const setThreadScope = (on: boolean) => {
    if (threadKey) useChangesScopeStore.getState().setThreadScope(threadKey, on);
  };
  const selectScopeValue = (value: string) => {
    if (
      value === "uncommitted" ||
      value === "staged" ||
      value === "unstaged" ||
      value === "branch" ||
      value === "pr"
    ) {
      setThreadScope(false);
      selectGitScope(value);
    } else if (value === "thread") {
      setThreadScope(true);
    } else if (value === "latest") {
      setThreadScope(false);
      // GOAT 2: persist explicit "This turn" selection so it stays sticky even on human threads whose default is Branch vs base.
      selectTurn(LATEST_TURN);
    } else {
      const turn = orderedTurnDiffSummaries.find((summary) => `turn:${summary.runId}` === value);
      setThreadScope(false);
      if (turn) selectTurn(turn.runId);
    }
  };

  const headerRow = (
    <>
      <div className="@container/diff-refs flex min-w-0 flex-1 items-center gap-3 [-webkit-app-region:no-drag]">
        <DropdownMenu>
          <DropdownMenuTrigger
            render={<Button size="xs" variant="secondary" />}
            className="max-w-full"
            aria-label={t("threadView.diffScope", { scope: selectedScopeLabel })}
            data-workspace-focus-default
          >
            <span className="truncate">{selectedScopeLabel}</span>
            <ChevronDownIcon className="size-3.5 shrink-0 opacity-70" />
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start">
            <DropdownMenuRadioGroup value={selectedScopeValue} onValueChange={selectScopeValue}>
              {/* GOAT 2 scopes. */}
              <DropdownMenuRadioItem value="latest" closeOnClick>
                <span>{t("threadView.scopeTurn")}</span>
              </DropdownMenuRadioItem>
              <DropdownMenuRadioItem value="thread" closeOnClick>
                <span>{t("threadView.scopeThread")}</span>
              </DropdownMenuRadioItem>
              <DropdownMenuRadioItem value="uncommitted" closeOnClick>
                <span>{t("appError.scopeUncommitted")}</span>
              </DropdownMenuRadioItem>
              <DropdownMenuRadioItem value="staged" closeOnClick>
                <span>{t("appError.scopeStaged")}</span>
              </DropdownMenuRadioItem>
              <DropdownMenuRadioItem value="unstaged" closeOnClick>
                <span>{t("appError.scopeUnstaged")}</span>
              </DropdownMenuRadioItem>
              <DropdownMenuRadioItem value="branch" closeOnClick>
                <span>{t("threadView.scopeBranch")}</span>
              </DropdownMenuRadioItem>
              {/* GOAT 2 (C-3b): the linked pull request's commits (host DiffScope::Pr). */}
              <DropdownMenuRadioItem
                value="pr"
                closeOnClick
                disabled={linkedPullRequestNumbers.length === 0}
              >
                {linkedPullRequestNumbers.length === 0 ? (
                  <span className="flex flex-col">
                    <span>{GIT_REVIEW_SCOPES.pr.title}</span>
                    <span className="text-xs text-muted-foreground">{t("threadView.scopeNoPr")}</span>
                  </span>
                ) : (
                  <span>{pullRequestScopeLabel}</span>
                )}
              </DropdownMenuRadioItem>
            </DropdownMenuRadioGroup>
            <DropdownMenuSub>
              <DropdownMenuSubTrigger>{t("threadView.scopeTurnMenu")}</DropdownMenuSubTrigger>
              <DropdownMenuSubContent>
                <DropdownMenuRadioGroup value={selectedTurnValue} onValueChange={selectScopeValue}>
                  {orderedTurnDiffSummaries.map((summary) => {
                    const turnCount = summary.checkpointTurnCount;
                    return (
                      <DropdownMenuRadioItem
                        key={summary.runId}
                        value={`turn:${summary.runId}`}
                        closeOnClick
                      >
                        <span className="flex items-center gap-2">
                          <span>{t("threadView.turnNumber", { turn: turnCount })}</span>
                          <span className="ml-auto text-xs tabular-nums text-muted-foreground">
                            {formatShortTimestamp(summary.completedAt, settings.timestampFormat)}
                          </span>
                        </span>
                      </DropdownMenuRadioItem>
                    );
                  })}
                </DropdownMenuRadioGroup>
              </DropdownMenuSubContent>
            </DropdownMenuSub>
          </DropdownMenuContent>
        </DropdownMenu>
        {canSelectBranchBase && (
          <div
            className="flex min-w-0 max-w-full items-center gap-2 overflow-hidden text-xs text-muted-foreground"
            aria-label={t("threadView.comparing", { head: comparisonHeadRef, base: comparisonBaseRef })}
          >
            <Tooltip>
              <TooltipTrigger
                render={
                  <span className="flex min-w-[min(3rem,calc(100%-2.75rem))] items-center gap-2 overflow-hidden" />
                }
              >
                <span className="min-w-0 max-w-48 truncate">{comparisonHeadRef}</span>
                <ArrowRightIcon className="size-3.5 shrink-0 opacity-70" />
              </TooltipTrigger>
              <TooltipPopup side="top">
                {`${comparisonHeadRef} → ${comparisonBaseRef}`}
              </TooltipPopup>
            </Tooltip>
            <Combobox
              items={baseRefItems}
              filteredItems={filteredBaseRefItems}
              value={selectedBaseRef ?? AUTOMATIC_BASE_REF}
              onOpenChange={(open) => {
                if (!open) setBaseRefQuery("");
              }}
              onValueChange={(value) => {
                if (!value) return;
                selectBranchBaseRef(value === AUTOMATIC_BASE_REF ? null : value);
              }}
            >
              <ComboboxTrigger
                render={<Button variant="ghost-muted" size="xs" />}
                className="min-w-9 max-w-48 shrink"
                aria-label={t("threadView.changeTarget", { base: comparisonBaseRef })}
              >
                <span className="min-w-0 truncate">{comparisonBaseRef}</span>
                <ChevronDownIcon className="size-3.5 shrink-0 opacity-70" />
              </ComboboxTrigger>
              <ComboboxPopup
                align="start"
                className="w-72 min-w-0 max-w-[calc(100vw-1rem)] overflow-hidden"
              >
                <ComboboxSearchInput
                  placeholder={t("threadView.searchRefs")}
                  value={baseRefQuery}
                  onChange={(event) => setBaseRefQuery(event.target.value)}
                />
                <div className="grid shrink-0 grid-cols-[1rem_minmax(0,1fr)] items-center gap-2 border-b border-border/70 ps-3 pe-6.5 pt-2 pb-1.5 font-medium text-3xs text-muted-foreground uppercase tracking-wide">
                  <span aria-hidden="true" />
                  <div className="grid min-w-0 grid-cols-[minmax(0,1fr)_2rem] items-center">
                    <span>{t("threadView.refBranch")}</span>
                    <span className="text-right">{t("threadView.refRemote")}</span>
                  </div>
                </div>
                <ComboboxEmpty>{t("threadView.noRefs")}</ComboboxEmpty>
                <ComboboxList className="min-w-0 overflow-x-hidden" scrollAreaClassName="max-h-64">
                  <ComboboxItem
                    className="w-full min-w-0 grid-cols-[1rem_minmax(0,1fr)]"
                    value={AUTOMATIC_BASE_REF}
                  >
                    <span className="block min-w-0 truncate">{t("threadView.automatic")}</span>
                  </ComboboxItem>
                  {baseRefChoices.map((choice) => {
                    const item = valueForBaseRefChoice(choice);
                    const hasBoth = choice.local !== null && choice.remote !== null;
                    const useRemote = choice.remote?.name === item;
                    return (
                      <ComboboxItem
                        key={choice.id}
                        className="w-full min-w-0 grid-cols-[1rem_minmax(0,1fr)]"
                        value={item}
                      >
                        <div className="grid w-full min-w-0 grid-cols-[minmax(0,1fr)_2rem] items-center overflow-hidden">
                          <span className="block min-w-0 truncate pe-2">{choice.label}</span>
                          {hasBoth ? (
                            <div
                              className="flex justify-end"
                              onClick={(event) => event.stopPropagation()}
                              onPointerDown={(event) => event.stopPropagation()}
                            >
                              <Switch
                                aria-label={t("threadView.useRemoteRef", { name: choice.label })}
                                checked={useRemote}
                                className="[--thumb-size:--spacing(3)]"
                                onCheckedChange={(checked) => {
                                  const nextRef = checked
                                    ? choice.remote?.name
                                    : choice.local?.name;
                                  if (nextRef) selectBranchBaseRef(nextRef);
                                }}
                              />
                            </div>
                          ) : choice.remote ? (
                            <Tooltip>
                              <TooltipTrigger
                                render={
                                  <span className="flex justify-end text-muted-foreground">
                                    <CheckIcon
                                      role="img"
                                      aria-label={t("threadView.remoteOnly")}
                                      className="size-3"
                                    />
                                  </span>
                                }
                              />
                              <TooltipPopup side="top">{t("threadView.remoteOnly")}</TooltipPopup>
                            </Tooltip>
                          ) : null}
                        </div>
                      </ComboboxItem>
                    );
                  })}
                </ComboboxList>
              </ComboboxPopup>
            </Combobox>
          </div>
        )}
        {/* GOAT 2 (C-3b): the pull request's range as the host read it (several linked PRs: the one it picked). */}
        {hostScope === "pr" && isGitRepo && selectedGitSource?.headRef && selectedGitSource.baseRef ? (
          <div
            className="flex min-w-0 max-w-full items-center gap-2 overflow-hidden text-xs text-muted-foreground"
            aria-label={t("threadView.comparing", { head: selectedGitSource.headRef, base: selectedGitSource.baseRef })}
          >
            <span className="min-w-0 max-w-48 truncate">{selectedGitSource.headRef}</span>
            <ArrowRightIcon className="size-3.5 shrink-0 opacity-70" />
            <span className="min-w-0 max-w-48 truncate">{selectedGitSource.baseRef}</span>
          </div>
        ) : null}
      </div>
      {checkpointControls ? (
        <div className="flex min-w-0 items-center overflow-x-auto [scrollbar-width:none]">
          {checkpointControls}
        </div>
      ) : null}
      {/* One toolbar grammar: every control is a 28px ghost square in a fixed slot, grouped as actions | layout |
          view options. A control with nothing to act on stays in its slot, disabled, so the strip never reflows. */}
      <div
        className="flex shrink-0 items-center gap-1 [-webkit-app-region:no-drag]"
        data-diff-toolbar=""
      >
        {codeViewFiles.length > 0 || (isGitSelection && selectedGitSource?.files?.length) ? (
          <DiffStatLabel
            additions={diffLineStat.additions}
            deletions={diffLineStat.deletions}
            className="mr-1 text-2xs"
            layout="inline"
          />
        ) : null}
        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                type="button"
                size="icon-sm"
                variant="ghost"
                disabled={!canRefreshGitDiff}
                data-diff-toolbar-slot="refresh"
                aria-label={isRefreshingDiff ? t("threadView.diffRefreshing") : t("threadView.diffRefresh")}
                onClick={refreshDiffFromUserAction}
              />
            }
          >
            <RefreshIcon size="sm" refreshing={isRefreshingDiff} />
          </TooltipTrigger>
          <TooltipPopup side="top">
            {isRefreshingDiff ? t("threadView.diffRefreshingDots") : t("threadView.diffRefresh")}
          </TooltipPopup>
        </Tooltip>
        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                type="button"
                size="icon-sm"
                variant="ghost"
                disabled={diffFileKeys.length === 0}
                data-diff-toolbar-slot="collapse"
                aria-label={allDiffFilesCollapsed ? t("threadView.diffExpandAll") : t("threadView.diffCollapseAll")}
                onClick={toggleDiffFileCollapse}
              />
            }
          >
            {allDiffFilesCollapsed ? (
              <ChevronsUpDownIcon className="size-3.5" />
            ) : (
              <ChevronsDownUpIcon className="size-3.5" />
            )}
          </TooltipTrigger>
          <TooltipPopup side="top">
            {allDiffFilesCollapsed ? t("threadView.diffExpandAll") : t("threadView.diffCollapseAll")}
          </TooltipPopup>
        </Tooltip>
        <Separator orientation="vertical" className="mx-0.5 h-4" />
        <ToggleGroup
          aria-label={t("threadView.diffLayout")}
          className="shrink-0 gap-1"
          variant="default"
          value={[diffLayout]}
          onValueChange={(value) => {
            const next = value[0];
            if (next === "stacked" || next === "split") {
              updateClientSettings({ diffLayout: next });
            }
          }}
        >
          <Toggle
            aria-label={t("threadView.diffStacked")}
            value="stacked"
            variant="ghost"
            size="sm"
            data-diff-toolbar-slot="stacked"
          >
            <Rows3Icon className="size-3.5" />
          </Toggle>
          <Toggle
            aria-label={t("threadView.diffSplit")}
            value="split"
            variant="ghost"
            size="sm"
            data-diff-toolbar-slot="split"
          >
            <Columns2Icon className="size-3.5" />
          </Toggle>
        </ToggleGroup>
        <Separator orientation="vertical" className="mx-0.5 h-4" />
        <Tooltip>
          <TooltipTrigger
            render={
              <Toggle
                aria-label={wordWrap ? t("changes.panel.wrapOffAria") : t("changes.panel.wrapOnAria")}
                variant="ghost"
                size="sm"
                data-diff-toolbar-slot="wrap"
                pressed={wordWrap}
                onPressedChange={(pressed) => {
                  setWordWrapOverride(Boolean(pressed));
                }}
              />
            }
          >
            <TextWrapIcon className="size-3.5" />
          </TooltipTrigger>
          <TooltipPopup side="top">
            {wordWrap ? t("changes.panel.wrapOff") : t("changes.panel.wrapOn")}
          </TooltipPopup>
        </Tooltip>
        <Tooltip>
          <TooltipTrigger
            render={
              <Toggle
                aria-label={
                  diffIgnoreWhitespace ? t("changes.panel.whitespaceShow") : t("changes.panel.whitespaceHide")
                }
                variant="ghost"
                size="sm"
                data-diff-toolbar-slot="whitespace"
                pressed={diffIgnoreWhitespace}
                onPressedChange={(pressed) =>
                  useDiffPanelSessionStore.getState().setIgnoreWhitespace(Boolean(pressed))
                }
              />
            }
          >
            <PilcrowIcon className="size-3.5" />
          </TooltipTrigger>
          <TooltipPopup side="top">
            {diffIgnoreWhitespace ? t("changes.panel.whitespaceShow") : t("changes.panel.whitespaceHide")}
          </TooltipPopup>
        </Tooltip>
        <Tooltip>
          <TooltipTrigger
            render={
              <Toggle
                aria-label={t("changes.panel.testHide")}
                variant="ghost"
                size="sm"
                disabled={testFileCount === 0}
                className="disabled:opacity-64"
                data-diff-toolbar-slot="tests"
                pressed={hideTestFiles}
                onPressedChange={(pressed) => setHideTestFiles(Boolean(pressed))}
              />
            }
          >
            <FlaskConicalIcon className="size-3.5" />
          </TooltipTrigger>
          <TooltipPopup side="top">
            {hideTestFiles && testFileCount > 0
              ? t(testFileCount === 1 ? "changes.panel.testShowOne" : "changes.panel.testShowOther", { count: testFileCount })
              : t("changes.panel.testHide")}
          </TooltipPopup>
        </Tooltip>
        <Tooltip>
          <TooltipTrigger
            render={
              <Toggle
                aria-label={fileTreeOpen ? t("changes.panel.treeHide") : t("changes.panel.treeShow")}
                variant="ghost"
                size="sm"
                disabled={diffFileKeys.length === 0}
                className="disabled:opacity-64"
                data-diff-toolbar-slot="tree"
                pressed={fileTreeOpen}
                onPressedChange={(pressed) => setFileTreeOpen(Boolean(pressed))}
              />
            }
          >
            <FolderTreeIcon className="size-3.5" />
          </TooltipTrigger>
          <TooltipPopup side="top">
            {fileTreeOpen ? t("changes.panel.treeHide") : t("changes.panel.treeShow")}
          </TooltipPopup>
        </Tooltip>
      </div>
    </>
  );

  return (
    <DiffPanelShell mode={mode} header={headerRow}>
      {!activeThread ? (
        <div className="flex flex-1 items-center justify-center px-5 text-center text-xs text-muted-foreground/70">
          {t("changes.panel.selectThread")}
        </div>
      ) : !isGitRepo && diffSelection.kind !== "tool-call" ? (
        <div
          role="status"
          data-diff-panel-not-git=""
          className="flex flex-1 flex-col items-center justify-center gap-1.5 px-6 text-center"
        >
          <p className="text-xs font-medium text-foreground">{t("changes.panel.notGitTitle")}</p>
          <p className="max-w-xs text-xs text-muted-foreground/80">{t("changes.panel.notGitBody")}</p>
        </div>
      ) : awaitingCheckpoint ? (
        <DiffPanelAwaitingCheckpoint runActive={selectedRunActive} />
      ) : hostList?.state === "no_checkpoint" ? (
        // GOAT 2: the host names the run when its turn has no checkpoint.
        hostList.runId ? (
          <DiffPanelAwaitingCheckpoint runActive={false} />
        ) : (
          <div className="flex flex-1 items-center justify-center px-5 text-center text-xs text-muted-foreground/70">
            {t("changes.panel.noTurns")}
          </div>
        )
      ) : (hostScope === "branch" || hostScope === "pr") &&
        hostList?.state === "unavailable" &&
        !renderablePatch &&
        !lazySource ? (
        <div
          role="status"
          {...(hostScope === "pr"
            ? { "data-diff-panel-pr-unavailable": "" }
            : { "data-diff-panel-branch-unavailable": "" })}
          className="flex flex-1 flex-col items-center justify-center gap-2 px-6 text-center"
        >
          <p className="text-xs font-medium text-foreground">
            {hostScope === "pr" ? t("changes.panel.prUnavailable") : t("changes.panel.branchUnavailable")}
          </p>
          <p className="max-w-xs text-xs text-muted-foreground/80">
            {hostList.message ??
              (hostScope === "pr"
                ? t("changes.panel.prUnavailableBody")
                : t("changes.panel.branchUnavailableBody"))}
          </p>
          <div className="flex flex-wrap items-center justify-center gap-3 pt-1">
            <InlineButton onClick={() => selectScopeValue("uncommitted")}>
              {t("changes.panel.viewUncommitted")}
            </InlineButton>
            {orderedTurnDiffSummaries.length > 0 ? (
              <InlineButton onClick={() => selectScopeValue("latest")}>
                {t("changes.panel.viewTurn")}
              </InlineButton>
            ) : null}
          </div>
        </div>
      ) : (
        <>
          <div
            data-glass-layer
            className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background"
          >
            {isGitSelection && preview?.incomplete && (
              <p className="shrink-0 border-b border-border/70 bg-muted/40 px-3 py-1.5 text-2xs text-muted-foreground">
                {selectedPatchError
                  ? t("changes.panel.untrackedFailed")
                  : t("changes.panel.untrackedLoading")}
              </p>
            )}
            {isSelectedPatchTruncated && !lazySource && (
              <p className="shrink-0 border-b border-border/70 bg-muted/40 px-3 py-1.5 text-2xs text-muted-foreground">
                {t("changes.panel.truncated")}
                {selectedGitSource?.files ? " " + t("changes.panel.truncatedTotals") : ""}
              </p>
            )}
            {selectedPatchError && !renderablePatch && (
              <div className="px-3">
                <p className="mb-2 text-2xs text-error/80">{selectedPatchError}</p>
              </div>
            )}
            {!renderablePatch && !lazySource ? (
              isLoadingSelectedPatch ? (
                <DiffPanelLoadingState
                  label={
                    selectedTurn
                      ? t("changes.panel.loadingCheckpoint")
                      : selectedGitScope === "unstaged"
                        ? t("changes.panel.loadingUncommitted")
                        : t("changes.panel.loadingChanges")
                  }
                />
              ) : (
                <div className="flex h-full items-center justify-center px-3 py-2 text-xs text-muted-foreground/70">
                  <p>
                    {hasNoNetChanges
                      ? t("changes.panel.noNetChanges")
                      : t("changes.panel.noPatch")}
                  </p>
                </div>
              )
            ) : visibleFiles.length === 0 && testFileCount > 0 ? (
              <div className="flex h-full flex-wrap items-center justify-center gap-2 px-3 py-2 text-xs text-muted-foreground/70">
                <p>
                  {t(testFileCount === 1 ? "changes.panel.testHiddenOne" : "changes.panel.testHiddenOther", { count: testFileCount })}
                </p>
                <InlineButton onClick={() => setHideTestFiles(false)}>{t("changes.panel.showTests")}</InlineButton>
              </div>
            ) : shownFileEntries.length === 0 && fileFilter && visibleFiles.length > 0 ? (
              <div
                data-diff-panel-filter-empty=""
                className="flex h-full flex-wrap items-center justify-center gap-2 px-3 py-2 text-xs text-muted-foreground/70"
              >
                <p>{t("changes.panel.filterEmpty")}</p>
                {onResetFileFilter ? (
                  <InlineButton onClick={onResetFileFilter}>{t("changes.panel.resetFilter")}</InlineButton>
                ) : null}
              </div>
            ) : lazySource || renderablePatch?.kind === "files" ? (
              <div className="flex min-h-0 flex-1 overflow-hidden">
                <div
                  className="min-h-0 min-w-0 flex-1"
                  onClickCapture={(event) => {
                    const composedPath = event.nativeEvent.composedPath?.() ?? [];
                    for (const node of composedPath) {
                      if (!(node instanceof HTMLElement)) continue;
                      // Header buttons own their clicks; bubbling a chevron click would toggle twice.
                      if (node instanceof HTMLButtonElement || node instanceof HTMLAnchorElement) {
                        return;
                      }
                    }
                    const title = composedPath.find(
                      (node): node is HTMLElement =>
                        node instanceof HTMLElement && node.hasAttribute("data-title"),
                    );
                    const filePath = title?.textContent;
                    if (filePath) {
                      openDiffFile(filePath);
                      return;
                    }
                    const header = composedPath.find(
                      (node): node is HTMLElement =>
                        node instanceof HTMLElement && node.hasAttribute("data-diffs-header"),
                    );
                    const headerFilePath = header?.querySelector("[data-title]")?.textContent;
                    if (!headerFilePath) return;
                    const file = codeViewFiles.find(
                      (candidate) => candidate.filePath === headerFilePath,
                    );
                    if (file) toggleDiffFileCollapsed(file.fileKey);
                  }}
                  onContextMenuCapture={(event) => {
                    const composedPath = event.nativeEvent.composedPath?.() ?? [];
                    const title = composedPath.find(
                      (node): node is HTMLElement =>
                        node instanceof HTMLElement && node.hasAttribute("data-title"),
                    );
                    const filePath = title?.textContent?.trim();
                    if (!filePath) return;
                    event.preventDefault();
                    onFileContextMenu(
                      {
                        environmentId: activeThread?.environmentId ?? null,
                        filePath,
                        workspaceRoot: activeCwd,
                        repositoryRoot: activeRepositoryRoot,
                      },
                      event,
                    );
                  }}
                >
                  <AnnotatableCodeView
                    environmentId={activeThread?.environmentId}
                    key={collapseScopeKey ?? reviewSectionId}
                    viewerRef={attachCodeView}
                    onScroll={codeViewScroll.onScroll}
                    codeViewKey={`${codeViewMountKey}:${lazySource ? filePatchScope : "preview"}`}
                    className="h-full min-h-0 overflow-auto"
                    files={codeViewFiles}
                    pendingFiles={pendingFiles}
                    renderCodeViewFooter={renderLoadingBoundary}
                    sectionId={reviewSectionId}
                    sectionTitle={reviewSectionTitle}
                    composerDraftTarget={composerDraftTarget}
                    renderHeaderFilenameSuffix={(fileDiff) => {
                      const path = resolveFileDiffPath(fileDiff);
                      const state = fileStates.get(path);
                      return (
                        <DiffFileHeaderSuffix
                          filePath={path}
                          hasStat={fileStats.has(path)}
                          error={state?.error ?? false}
                          {...state}
                          onRetry={retry}
                        />
                      );
                    }}
                    {...(lazySource
                      ? {
                          unsafeCSSExtra:
                            "[data-additions-count], [data-deletions-count] { display: none; }",
                          renderHeaderMetadata: (fileDiff: FileDiffMetadata) => {
                            const stat = fileStats.get(resolveFileDiffPath(fileDiff));
                            return (
                              <>
                                {stat ? (
                                  <DiffStatLabel
                                    additions={stat.additions}
                                    deletions={stat.deletions}
                                  />
                                ) : null}
                                {renderHunkActions(fileDiff)}
                              </>
                            );
                          },
                        }
                      : { renderHeaderMetadata: renderHunkActions })}
                    onRevealSearchMatch={unfoldDiffFile}
                    renderHeaderPrefix={(fileDiff, fileKey) => {
                      const unavailable = fileDiff.cacheKey?.endsWith(":pending") === true;
                      return (
                        <DiffFileCollapseToggle
                          filePath={resolveFileDiffPath(fileDiff)}
                          fileKey={fileKey}
                          collapsed={unavailable || collapsedDiffFileKeys.has(fileKey)}
                          unavailable={unavailable}
                          iconClassName={getDiffCollapseIconClassName(fileDiff)}
                          onToggle={toggleDiffFileCollapsed}
                        />
                      );
                    }}
                    options={{
                      diffStyle: diffLayout === "split" ? "split" : "unified",
                      lineDiffType: "none",
                      overflow: wordWrap ? "wrap" : "scroll",
                      theme: resolveDiffThemeName(resolvedTheme),
                      preferredHighlighter: PREFERRED_HIGHLIGHTER,
                      themeType: resolvedTheme as DiffThemeType,
                      stickyHeaders: true,
                      onPostRender: flushCodeView,
                      ...(currentLoadDiffFiles ? { loadDiffFiles } : {}),
                    }}
                  />
                </div>
                {/* GOAT 2: the Changes tree is 178px with a 0.5px line on its left (PRD part3/diff.md, Paper D1 67S-2). */}
                <DiffFileTree
                  open={fileTreeOpen}
                  className="w-[min(178px,40%)] min-w-40 shrink-0 border-l-[0.5px] border-border/60"
                  ariaLabel={t("threadView.sectionFiles", { section: shownSectionTitle })}
                  entries={fileTreeEntries}
                  selectedPath={selectedFilePath ?? revealFileRequest?.filePath ?? null}
                  revealRequestId={
                    selectedFilePath
                      ? selectedFileRevealRequestId
                      : (revealFileRequest?.requestId ?? 0)
                  }
                  onSelectFile={revealDiffFile}
                />
              </div>
            ) : (
              <div className="min-h-0 flex-1 overflow-auto p-2">
                <div className="space-y-2">
                  <p className="text-2xs text-muted-foreground/75">
                    {renderablePatch?.kind === "raw" ? renderablePatch.reason : null}
                  </p>
                  <pre
                    className={cn(
                      "max-h-[72vh] rounded-md border border-border/70 bg-background/70 p-3 font-mono text-2xs leading-relaxed text-muted-foreground/90",
                      wordWrap
                        ? "overflow-auto whitespace-pre-wrap wrap-break-word"
                        : "overflow-auto",
                    )}
                  >
                    {renderablePatch?.kind === "raw" ? renderablePatch.text : null}
                  </pre>
                </div>
              </div>
            )}
          </div>
        </>
      )}
    </DiffPanelShell>
  );
}

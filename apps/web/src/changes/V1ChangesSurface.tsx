// GOAT 2 (lane P3-D + U-24 + Wave B-2): the right panel's Changes tab. v1 RightPanelSurfaceContent.tsx:105-116 renders the lifted
// DiffPanel (embedded, keyed by thread); GOAT 2 passes the thread, its folder and its running run, which v1 read from its
// route and thread shell, installs the host client the review seam reads (seam state/review.ts), provides a changed
// file finder strip (path search, status pills, hide generated, synced with DiffPanel's hide-test-files toggle, with
// click-to-reveal file chips), live mid-turn mutation tracking so DiffPanel refreshes as edits land mid-turn, and
// one-click checkpoint rollback + undo safety for ready turn checkpoints.
import { ThreadId, type RunId } from "@goat2/contracts";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { findThreadCard } from "../host/threadIdentity.ts";
import { scopedThreadKey, scopeThreadRef } from "@goat2/client/scoped-refs";
import { isTestChangedFile } from "./changedFileKind";
import { isKnownTurnItem, type ThreadCard } from "@goat2/contracts-rs";
import { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { useClient, useThread, useThreadView } from "../host/HostProvider.tsx";
import type { DiffFileStat, LogLine } from "../host/wire.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useHideTestFiles } from "../components/diffs/useHideTestFiles";
import { Button } from "../components/ui/button";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { ListFilterIcon, RotateCcwIcon } from "../components/solar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import {
  type DiffPanelSelection,
  selectThreadDiffPanelSelection,
  useDiffPanelSessionStore,
  useDiffPanelStore,
} from "../diffPanelStore";
import { useClientSettings } from "../hooks/useSettings";
import { applyCheckpointPlan } from "../state/checkpointPlanRestore.ts";
import {
  executeCheckpointRollback,
  readDiffListRestoreSafety,
  useCheckpointRollbackStore,
} from "../state/checkpointRollback.ts";
import {
  goat2DiffPreviewInput,
  installReviewHost,
  useChangesScopeStore,
  useGoat2DiffList,
} from "../state/review";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { useWorkspaceMutationRevision } from "../files/hostFiles";
import { usePullRequestRefreshRevision } from "../state/pullRequests";
import { TimelineThreadContext } from "../timeline/threadContext.ts";
import { useRemoteCheckpointControls } from "../timeline/remoteCheckpointControls.ts";
import {
  CheckpointRollbackDialog,
  type CheckpointRollbackDialogRequest,
} from "../timeline/CheckpointRollbackDialog.tsx";
import {
  countChangesByStatus,
  filterChangeFiles,
  hasActiveChangesFilter,
  matchesChangesFilter,
  normalizeChangeStatus,
  selectChangesFilter,
  useChangesFilterStore,
  type ChangesStatusFilter,
  type NormalizedChangeStatus,
} from "./changesFilterStore";
import { ReviewCommentBatchBar } from "./ReviewCommentBatchBar.tsx";
import "../motion/microMotion.css";

// v1 RightPanelSurfaceContent.tsx:30: the panel (and its diff workers) loads only when the tab opens.
const DiffPanel = lazy(() => import("../components/DiffPanel"));

export const LATEST_TURN = "goat2:latest-turn" as RunId;
export const LATEST_TURN_SELECTION = {
  kind: "turn",
  turnId: LATEST_TURN,
  filePath: null,
  revealRequestId: 0,
} as const satisfies DiffPanelSelection;

export const BRANCH_DEFAULT_SELECTION = {
  kind: "branch",
  baseRef: null,
} as const satisfies DiffPanelSelection;

/**
 * Default diff scope by thread kind (sticky per thread once the user picks a scope in useDiffPanelStore):
 * - Bot/Worker threads (`kind === "bot" | "worker"`), delegated children (`parent !== null`), or
 *   agent-launched threads (`launchedBy != null`) default to "This turn".
 * - Human coding threads (`kind === "user"` with `parent === null` and no `launchedBy`) default to
 *   "Branch vs <base>" (automatic baseRef).
 */
export function resolveDefaultDiffSelection(
  card: Pick<ThreadCard, "kind" | "parent" | "launchedBy"> | null | undefined,
): DiffPanelSelection {
  if (
    card &&
    (card.kind === "bot" ||
      card.kind === "worker" ||
      card.parent !== null ||
      card.launchedBy != null)
  ) {
    return LATEST_TURN_SELECTION;
  }
  return BRANCH_DEFAULT_SELECTION;
}

const STATUS_OPTIONS: readonly { readonly value: ChangesStatusFilter; readonly labelKey: WebTranslationKey }[] = [
  { value: "all", labelKey: "fleet.filter.all" },
  { value: "added", labelKey: "providers.badge.added" },
  { value: "modified", labelKey: "changes.modified" },
  { value: "deleted", labelKey: "changedFiles.deleted" },
];

const STATUS_BADGE: Record<NormalizedChangeStatus, { readonly code: string; readonly className: string }> = {
  added: { code: "A", className: "text-emerald-600 dark:text-emerald-400" },
  modified: { code: "M", className: "text-[color:var(--goat2-diff-modified,#1ca1c7)]" },
  deleted: { code: "D", className: "text-rose-600 dark:text-rose-400" },
};

/**
 * Derives a workspace mutation token for `<DiffPanel workspaceMutationId={...} />` that advances whenever:
 * 1. A run starts or finishes (`activeRunId` / `lastRunFinishedAt`),
 * 2. A `file_change` or `command_execution` turn item completes mid-turn (even while `activeRunId` stays constant),
 * 3. A checkpoint rollback or undo succeeds (`rollbackEpoch`), or
 * 4. External workspace mutations occur (`workspaceMutationRevision`: git actions, Files tab saves, `workspace_changed`).
 */
export function deriveWorkspaceMutationRevision(input: {
  readonly activeRunId: string | null;
  readonly lastRunFinishedAt: string | null;
  readonly lines: ReadonlyArray<LogLine> | undefined;
  readonly rollbackEpoch: number;
  readonly workspaceMutationRevision?: number;
}): string | null {
  const base = input.activeRunId ?? input.lastRunFinishedAt ?? null;
  const externalRev = input.workspaceMutationRevision ?? 0;
  let lastMutationSeq = 0;
  if (input.lines) {
    for (let i = input.lines.length - 1; i >= 0; i--) {
      const line = input.lines[i];
      if (
        line &&
        line.type === "item.completed" &&
        isKnownTurnItem(line.item) &&
        (line.item.type === "file_change" || line.item.type === "command_execution")
      ) {
        lastMutationSeq = line.seq;
        break;
      }
    }
  }
  if (base === null && lastMutationSeq === 0 && input.rollbackEpoch === 0 && externalRev === 0) return null;
  return externalRev > 0
    ? `${base ?? "idle"}:m${lastMutationSeq}:r${input.rollbackEpoch}:w${externalRev}`
    : `${base ?? "idle"}:m${lastMutationSeq}:r${input.rollbackEpoch}`;
}

export interface ChangesFilterToolbarProps {
  readonly threadId: string;
  readonly files: readonly DiffFileStat[];
  readonly hideTestFiles?: boolean;
  readonly onSelectFile: (filePath: string) => void;
  readonly trailingAction?: ReactNode;
}

export function ChangesFilterToolbar({
  threadId,
  files,
  hideTestFiles = false,
  onSelectFile,
  trailingAction,
}: ChangesFilterToolbarProps) {
  const t = useWebT();
  const filter = useChangesFilterStore((state) => selectChangesFilter(state.byThreadId, threadId));
  const setQuery = useChangesFilterStore((state) => state.setQuery);
  const setStatus = useChangesFilterStore((state) => state.setStatus);
  const toggleHideGenerated = useChangesFilterStore((state) => state.toggleHideGenerated);
  const resetFilter = useChangesFilterStore((state) => state.resetFilter);

  const visibleFiles = hideTestFiles ? files.filter((file) => !isTestChangedFile(file.path)) : files;
  if (visibleFiles.length === 0) return null;

  const effectiveFilter = {
    query: filter.query,
    status: filter.status,
    hideTests: false,
    hideGenerated: filter.hideGenerated,
  };
  const filterActive = hasActiveChangesFilter(effectiveFilter);
  const counts = countChangesByStatus(visibleFiles);
  const matchingFiles = filterChangeFiles(visibleFiles, effectiveFilter);

  const activeStatus = STATUS_OPTIONS.find((option) => option.value === filter.status);
  const filterControls = (
    <>
      <div role="group" aria-label={t("changes.statusFilter")} className="flex flex-wrap items-center gap-1">
        {STATUS_OPTIONS.map((option) => {
          const pressed = filter.status === option.value;
          const count = counts[option.value];
          return (
            <button
              key={option.value}
              type="button"
              aria-pressed={pressed}
              data-status-filter={option.value}
              onClick={() => setStatus(threadId, option.value)}
              className={
                pressed
                  ? "inline-flex h-6 items-center gap-1 rounded-md border border-border bg-accent px-2 font-medium text-accent-foreground"
                  : "inline-flex h-6 items-center gap-1 rounded-md border border-transparent px-2 text-muted-foreground hover:bg-muted/60 hover:text-foreground"
              }
            >
              <span>{t(option.labelKey)}</span>
              <span className="tabular-nums opacity-75">{count}</span>
            </button>
          );
        })}
      </div>
      <button
        type="button"
        aria-pressed={filter.hideGenerated}
        data-filter-toggle="hide-generated"
        onClick={() => toggleHideGenerated(threadId)}
        className={
          filter.hideGenerated
            ? "inline-flex h-6 items-center rounded-md border border-border bg-accent px-2 font-medium text-accent-foreground"
            : "inline-flex h-6 items-center rounded-md border border-border/60 px-2 text-muted-foreground hover:bg-muted/60 hover:text-foreground"
        }
      >
        {t("changes.hideGenerated")}
      </button>
    </>
  );

  return (
    <div
      data-changes-frontier-filters=""
      role="region"
      aria-label={t("changes.findFiles")}
      className="@container/changes flex shrink-0 flex-col gap-1.5 border-b border-border/60 bg-background px-2.5 py-1 text-xs"
    >
      <div className="flex flex-wrap items-center gap-1.5">
        <input
          type="search"
          aria-label={t("changes.findFiles")}
          placeholder={t("changes.findPlaceholder")}
          value={filter.query}
          onChange={(event) => setQuery(threadId, event.currentTarget.value)}
          onKeyDown={(event) => {
            if (isImeComposingEvent(event)) return;
            if (event.key === "Escape" && filter.query.length > 0) {
              event.preventDefault();
              event.stopPropagation();
              setQuery(threadId, "");
            }
          }}
          className="h-6 min-w-32 flex-1 rounded-md border border-border bg-muted/40 px-2 text-xs text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
        />
        <div className="hidden items-center gap-1.5 @3xl/changes:flex">{filterControls}</div>
        <Popover>
          <PopoverTrigger render={
            <Button size="xs" variant="ghost" className="@3xl/changes:hidden"
              aria-label={t("changes.statusFilter")} data-changes-filter-menu="">
              <ListFilterIcon aria-hidden className="size-3.5" />
              {t(activeStatus?.labelKey ?? "fleet.filter.all")}
            </Button>
          } />
          <PopoverPopup align="end" padding="compact">
            <div className="flex flex-col items-start gap-1.5">{filterControls}</div>
          </PopoverPopup>
        </Popover>
        {filterActive ? (
          <div className="ml-auto flex items-center gap-1.5">
            <span data-changes-match-count="" className="tabular-nums text-muted-foreground">
              {t(visibleFiles.length === 1 ? "changes.matchCountOne" : "changes.matchCountOther", { shown: matchingFiles.length, total: visibleFiles.length })}
            </span>
            <button
              type="button"
              onClick={() => resetFilter(threadId)}
              className="inline-flex h-6 items-center rounded-md px-1.5 text-muted-foreground hover:bg-muted/60 hover:text-foreground"
            >
              {t("settings.memory.search.clear")}
            </button>
          </div>
        ) : null}
        {trailingAction ? (
          <div className={filterActive ? "flex items-center" : "ml-auto flex items-center"}>
            {trailingAction}
          </div>
        ) : null}
      </div>
      {filterActive ? (
        matchingFiles.length === 0 ? (
          <div
            data-changes-filter-empty=""
            className="flex items-center justify-between gap-2 rounded-md border border-border/60 bg-muted/30 px-2.5 py-1.5 text-muted-foreground"
          >
            <span>{t("changes.noMatchingFiles")}</span>
            <button
              type="button"
              onClick={() => resetFilter(threadId)}
              className="inline-flex h-6 shrink-0 items-center rounded-md border border-border bg-background px-2 font-medium text-foreground hover:bg-muted/60"
            >
              {t("settings.projects.reset")}
            </button>
          </div>
        ) : (
          <ul
            data-changes-filtered-list=""
            aria-label={t("changes.matchingFiles")}
            className="flex max-h-24 flex-wrap gap-1 overflow-y-auto pt-0.5"
          >
            {matchingFiles.map((file) => {
              const badge = STATUS_BADGE[normalizeChangeStatus(file.changeType)];
              return (
                <li key={file.path} className="max-w-full">
                  <button
                    type="button"
                    data-changes-file-jump={file.path}
                    onClick={() => onSelectFile(file.path)}
                    className="inline-flex max-w-full cursor-pointer items-center gap-1.5 rounded border border-border/60 bg-muted/30 px-1.5 py-0.5 font-mono text-xs text-foreground hover:border-border hover:bg-muted/70"
                  >
                    <span className={`font-semibold ${badge.className}`}>{badge.code}</span>
                    <span className="truncate">{file.path}</span>
                    <span className="shrink-0 tabular-nums text-muted-foreground">
                      {`+${file.additions} -${file.deletions}`}
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        )
      ) : null}
    </div>
  );
}

/** panelCwd: the folder of the thread whose panel shows these changes, when threadId is another thread (a side chat). */
export function V1ChangesSurface({ threadId, cwd, panelCwd, visible }: { threadId: string; cwd: string | null; panelCwd?: string | null; visible: boolean }) {
  const tr = useWebT();
  const client = useClient();
  const [rollbackDialog, setRollbackDialog] = useState<CheckpointRollbackDialogRequest | null>(null);
  useLayoutEffect(() => installReviewHost(client), [client]);
  // installReviewHost also reads again, each time the connection opens again, what failed while it was down (review r1 P2).
  const activeRollbackDialog = rollbackDialog?.threadId === threadId ? rollbackDialog : null;

  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
  const threadKey = scopedThreadKey(threadRef);
  const thread = useThread(threadId);
  const view = useThreadView(threadId);
  const card = useSyncExternalStore(
    cardsSubscribeOf(client),
    () => findThreadCard(client.getSnapshot().state.cards, threadId),
  );
  const defaultSelection = resolveDefaultDiffSelection(card);
  const activeRunId = (thread.activeRunId ?? card?.activeRunId ?? null) as RunId | null;
  const workspaceMutationRevision = useWorkspaceMutationRevision(client, cwd, threadId);
  const rollbackEpoch = useCheckpointRollbackStore((state) => state.diffEpochByThread[threadId] ?? 0);
  const isReverting = useCheckpointRollbackStore((state) => state.revertingByThread[threadId] === true);

  // Advances on run start/end, mid-turn file_change/command_execution completions, rollback/undo, and workspace mutations.
  const revision = deriveWorkspaceMutationRevision({
    activeRunId,
    lastRunFinishedAt: thread.lastRun?.finishedAt ?? null,
    lines: view?.lines,
    rollbackEpoch,
    workspaceMutationRevision,
  });

  const storedSelection = useDiffPanelStore((state) =>
    selectThreadDiffPanelSelection(state.byThreadKey, threadRef),
  );
  const hasStoredSelection = useDiffPanelStore((state) => state.byThreadKey[threadKey] !== undefined);
  const threadScope = useChangesScopeStore((state) => state.threadScope[threadKey] === true);
  const defaultIgnoreWhitespace = useClientSettings((settings) => settings.diffIgnoreWhitespace);
  const diffIgnoreWhitespace =
    useDiffPanelSessionStore((state) => state.ignoreWhitespace) ?? defaultIgnoreWhitespace;
  const [hideTestFiles] = useHideTestFiles();

  const diffSelection = hasStoredSelection ? storedSelection : defaultSelection;
  const hostScope =
    threadScope && diffSelection.kind !== "tool-call"
      ? "thread"
      : diffSelection.kind === "tool-call"
        ? null
        : diffSelection.kind;
  const selectedRunId = diffSelection.kind === "turn" && !threadScope ? diffSelection.turnId : null;
  const selectedBaseRef = diffSelection.kind === "branch" ? diffSelection.baseRef : null;
  // C-3b: the Pull request scope reads the card's linked pull requests (none = disabled) and reads its list again
  // when the host's pull request refresh epoch moves (a pushed head, a new link), through the panel's mutation token.
  const linkedPullRequestNumbers = (card?.pullRequests ?? []).map((pr) => pr.number);
  const pullRequestRefreshRevision = usePullRequestRefreshRevision(client, hostScope === "pr");
  const diffMutationRevision = hostScope === "pr" ? `${revision ?? ""}:pr-refresh:${pullRequestRefreshRevision}` : revision;
  const previewInput =
    hostScope && cwd
      ? goat2DiffPreviewInput({
          cwd,
          threadId,
          scope: hostScope,
          runId: selectedRunId && selectedRunId !== LATEST_TURN ? selectedRunId : undefined,
          baseRef: selectedBaseRef,
          ignoreWhitespace: diffIgnoreWhitespace,
        })
      : undefined;
  const hostList = useGoat2DiffList(previewInput);
  const filter = useChangesFilterStore((state) => selectChangesFilter(state.byThreadId, threadId));
  const effectiveFilter = {
    query: filter.query,
    status: filter.status,
    hideTests: false,
    hideGenerated: filter.hideGenerated,
  };
  const filterActive = hasActiveChangesFilter(effectiveFilter);

  const revealScopeKey = `${hostScope ?? "tool-call"}:${selectedRunId ?? ""}:${selectedBaseRef ?? ""}`;
  const [revealRequest, setRevealRequest] = useState<{
    readonly scope: string;
    readonly filePath: string;
    readonly requestId: number;
  } | null>(null);
  const activeRevealRequest =
    revealRequest && revealRequest.scope === revealScopeKey ? revealRequest : null;

  const handleSelectFile = (filePath: string) => {
    setRevealRequest((previous) => ({
      scope: revealScopeKey,
      filePath,
      requestId: (previous?.requestId ?? 0) + 1,
    }));
  };

  const isRemoteThread = card?.machine != null;
  const remoteCheckpoints = useRemoteCheckpointControls(client, isRemoteThread, isRemoteThread);
  const isTurnGitList =
    hostList !== null &&
    hostList.scope === "turn" &&
    hostList.state !== "not_repository";

  const isLiveTurnDiff = isTurnGitList && activeRunId !== null;
  const isSealedTurnDiff = isTurnGitList && activeRunId === null && hostList.state === "ready";

  const [sealedAnnouncement, setSealedAnnouncement] = useState("");
  const wasLiveTurnRef = useRef<{ threadId: string; live: boolean }>({ threadId, live: false });
  // ratchet-allow react-effect-hooks -- updates persistent polite live-region announcement only on live-to-sealed transition
  useEffect(() => {
    const prev = wasLiveTurnRef.current;
    if (prev.threadId !== threadId) {
      wasLiveTurnRef.current = { threadId, live: isLiveTurnDiff };
      setSealedAnnouncement("");
      return;
    }
    if (isLiveTurnDiff) {
      wasLiveTurnRef.current = { threadId, live: true };
      setSealedAnnouncement("");
    } else if (prev.live && isSealedTurnDiff) {
      wasLiveTurnRef.current = { threadId, live: false };
      setSealedAnnouncement(tr("changes.status.sealedAnnouncement"));
    }
  }, [isLiveTurnDiff, isSealedTurnDiff, threadId, tr]);

  const canShowRestoreButton =
    remoteCheckpoints.rollback &&
    !card?.sideChatOf && // A side chat shares its main thread's folder; its timeline offers no restore either.
    isTurnGitList &&
    hostList.state === "ready" &&
    hostList.turn !== undefined;
  const restoreDisabled = activeRunId !== null || isReverting;
  const canRollbackViewedTurn = canShowRestoreButton && !restoreDisabled;

  const viewedTurn = canShowRestoreButton && hostList.turn !== undefined ? hostList.turn : null;
  const rollbackButtonLabel =
    viewedTurn === 0
      ? tr("changes.restore.threadStart")
      : tr("changes.restore.turn", { turn: viewedTurn ?? 0 });

  const openRollbackDialog = () => {
    if (!canRollbackViewedTurn || hostList === null || hostList.turn === undefined) return;
    setRollbackDialog({
      threadId,
      turn: hostList.turn,
      runId: hostList.runId ?? null,
      source: "changes-panel",
      filesSummary: hostList.totals,
      restoreSafety: readDiffListRestoreSafety(hostList),
    });
  };

  const confirmRollback = (planHash?: string): Promise<{ readonly stale?: boolean } | void> | void => {
    if (!activeRollbackDialog) return;
    const req = activeRollbackDialog;
    // Part 2-02 §3.1: when the dialog previewed a plan with checkpoint_restore, apply exactly that plan.
    if (planHash !== undefined) {
      return applyCheckpointPlan({
        client,
        threadId: req.threadId,
        turn: req.turn,
        planHash,
      }).then((outcome) => (outcome.ok ? setRollbackDialog(null) : { stale: outcome.stale }));
    }
    void executeCheckpointRollback({
      client,
      threadId: req.threadId,
      turn: req.turn,
      restoreFiles: true,
      isWorking: activeRunId !== null,
    }).then((outcome) => {
      if (outcome.ok) setRollbackDialog(null);
    });
  };

  const turnStatusBadge = isLiveTurnDiff ? (
    <span
      data-changes-turn-status="live"
      className="inline-flex h-5 shrink-0 items-center rounded-md border border-border/70 bg-muted/40 px-1.5 text-xs font-medium text-muted-foreground"
    >
      {tr("changes.status.liveUpdating")}
    </span>
  ) : isSealedTurnDiff ? (
    <span
      data-changes-turn-status="sealed"
      className="inline-flex h-5 shrink-0 items-center rounded-md border border-border/70 bg-muted/40 px-1.5 text-xs font-medium text-muted-foreground"
    >
      {tr("changes.status.sealed")}
    </span>
  ) : null;

  const rawRestoreButton = canShowRestoreButton ? (
    <button
      type="button"
      data-changes-rollback-turn={String(viewedTurn)}
      aria-disabled={restoreDisabled ? "true" : undefined}
      onClick={(event) => {
        if (restoreDisabled) {
          event.preventDefault();
          return;
        }
        openRollbackDialog();
      }}
      className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md border border-border bg-background px-2 text-xs font-medium text-foreground transition-colors hover:bg-muted/60 aria-disabled:cursor-not-allowed aria-disabled:opacity-50"
    >
      <RotateCcwIcon className="size-3 shrink-0" />
      <span>{isReverting ? tr("changes.restore.rollingBack") : rollbackButtonLabel}</span>
    </button>
  ) : null;

  const rollbackButton =
    rawRestoreButton && restoreDisabled ? (
      <Tooltip>
        <TooltipTrigger render={rawRestoreButton} />
        <TooltipPopup side="bottom">
          {isReverting
            ? tr("changes.restore.restoringTooltip")
            : tr("changes.restore.stopTurnTooltip")}
        </TooltipPopup>
      </Tooltip>
    ) : (
      rawRestoreButton
    );

  const headerTrailing =
    turnStatusBadge || rollbackButton ? (
      <div className="flex shrink-0 items-center gap-1.5">
        {turnStatusBadge}
        {rollbackButton}
      </div>
    ) : null;

  const visibleFilterFiles =
    hostList !== null
      ? hideTestFiles
        ? hostList.files.filter((file) => !isTestChangedFile(file.path))
        : hostList.files
      : [];
  const showsFilterToolbar = visibleFilterFiles.length > 0;

  return (
    <div
      className="flex min-h-0 flex-1 flex-col"
      data-changes-filter-active={filterActive ? "true" : "false"}
      data-changes-mutation-revision={revision ?? ""}
      data-goat-view-enter=""
    >
      <span className="sr-only" aria-live="polite" data-changes-sealed-live-region="">
        {sealedAnnouncement}
      </span>
      {showsFilterToolbar && hostList !== null ? (
        <ChangesFilterToolbar
          threadId={threadId}
          files={hostList.files}
          hideTestFiles={hideTestFiles}
          onSelectFile={handleSelectFile}
          trailingAction={headerTrailing}
        />
      ) : null}
      <ReviewCommentBatchBar
        threadId={threadId}
        sendThreadId={card?.id ?? threadId}
        machine={card?.machine ?? null}
        fenced={card?.fenced != null}
        card={card ?? null}
      />
      <div className="flex min-h-0 flex-1 flex-col">
        <TimelineThreadContext.Provider value={threadId}>
          <Suspense
            fallback={
              <div
                role="status"
                aria-busy="true"
                data-changes-loading-skeleton=""
                className="flex flex-1 flex-col gap-3 p-3"
              >
                <span className="sr-only">{tr("changes.panel.loadingChanges")}</span>
                <div data-goat-skeleton-delay="" aria-hidden="true" className="flex flex-col gap-3">
                  <div className="flex items-center justify-between gap-2">
                    <span className="goat2-skeleton-bar h-6 w-40 rounded-md" />
                    <span className="goat2-skeleton-bar h-6 w-24 rounded-md" />
                  </div>
                  <div className="flex flex-col gap-2 rounded-lg border border-border/60 p-3">
                    <span className="goat2-skeleton-bar h-3.5 w-48" />
                    <span className="goat2-skeleton-bar h-3 w-full" />
                    <span className="goat2-skeleton-bar h-3 w-5/6" />
                    <span className="goat2-skeleton-bar h-3 w-2/3" />
                  </div>
                </div>
              </div>
            }
          >
            <DiffPanel
              key={threadKey}
              mode="embedded"
              checkpointControls={!showsFilterToolbar && headerTrailing ? (
                <div
                  data-changes-checkpoint-bar=""
                  className="flex shrink-0 items-center gap-1.5 text-xs"
                >
                  {headerTrailing}
                </div>
              ) : null}
              composerDraftTarget={threadRef}
              workspaceMutationId={diffMutationRevision}
              visible={visible}
              threadRef={threadRef}
              panelCwd={panelCwd}
              cwd={cwd}
              activeRunId={activeRunId}
              linkedPullRequestNumbers={linkedPullRequestNumbers}
              revealFileRequest={activeRevealRequest}
              defaultSelection={defaultSelection}
              fileFilter={
                filterActive
                  ? (file) => matchesChangesFilter(file, effectiveFilter)
                  : null
              }
              onResetFileFilter={
                filterActive
                  ? () => useChangesFilterStore.getState().resetFilter(threadId)
                  : null
              }
            />
          </Suspense>
        </TimelineThreadContext.Provider>
      </div>
      <CheckpointRollbackDialog
        request={activeRollbackDialog}
        isWorking={activeRunId !== null}
        busy={isReverting}
        onClose={() => setRollbackDialog(null)}
        onConfirmRestore={confirmRollback}
      />
    </div>
  );
}

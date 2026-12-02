// GOAT 2 seam (lane F, wp7 / Wave 2C / Wave B-2; owner 2026-11-29 decision: the thread view renders from v1 components):
// a GOAT 2 thread drawn by v1's own MessagesTimeline (lifted unchanged, with its LegendList, rows, ChatMarkdown
// and folds). Wires local/tool-output image expansion (ExpandedImageDialog), inline file-change & turn diffs
// (deriveTurnDiffSummaries + onOpenTurnDiff -> DiffPanel), Turn Fork (onForkFromRun + TurnForkMenu),
// Checkpoint Rollback (onRevertToTurnCount + onRollbackCheckpoint + CheckpointRollbackDialog + Undo safety),
// scroll-to-bottom pill (ScrollToEndButton), and optional calm bot presentation (`variant="bot"` for BotChat).
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import type { LegendListRef } from "@legendapp/list/react";
import { MessageId, RunId, ThreadId, type AssistantCitation, type OrchestrationV2ProjectedTurnItem } from "@goat/contracts";
import type { ForkWorktreeOptions, ThreadCard } from "@goat2/contracts-rs";
import type { InlineSkill } from "../../../packages/shared/src/inlineSkills.ts";
import type { ChatMessage } from "../../../types.ts";
import { scopedThreadKey, scopeThreadRef } from "@goat/client-runtime/environment";
import { useIncrementalTimelineEntries } from "../../../hooks/useIncrementalTimelineEntries.ts";
import { useStableCallback } from "../../../hooks/useStableCallback.ts";
import { HtmlRenderFrame } from "../../../components/chat/HtmlRenderFrame.tsx";
import { MessagesTimeline, type MessagesTimelineHistoryControls } from "../../../components/chat/MessagesTimeline.tsx";
import { TimelineSystemDivider } from "../../../components/chat/TimelineSystemDivider.tsx";
import { GitForkIcon } from "../../../components/solar/index.tsx";
import type { MessagesTimelineRow } from "../../../components/chat/MessagesTimeline.logic.ts";
import { TimelineRowCtx } from "../../../components/chat/timelineRowContext.ts";
import { useComposerReplyTarget } from "../../../components/chat/composerReplyTarget.ts";
import { toastManager } from "../../../components/ui/toast.tsx";
import { useDiffPanelStore } from "../../../diffPanelStore.ts";
import { useRightPanelStore } from "../../../rightPanelStore.ts";
import type { OpenTurnDiff } from "../../diffPanelStore.ts";
import { ComposerHandleContext, useThreadComposerHandleRef } from "../../composerHandleContext.ts";
import { useChangesScopeStore } from "../../state/review.ts";
import { useClientSettings } from "../../hooks/useSettings.ts";
import { useRenderedAppearance } from "../../hooks/useTheme.ts";
import { ExpandedImageDialog } from "../../components/chat/ExpandedImageDialog.tsx";
import type { ExpandedImagePreview } from "../../components/chat/ExpandedImagePreview.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { ScreenCellImagesContext, screenCellImagesByToolItem } from "./screenCellThumbnails.tsx";
import { ToolRowDecorationsContext, cachedToolRowDecorations } from "./toolRowDecorations.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useWebT } from "../../../../i18n/index.ts";
import { useMainComposer } from "../../../../threads/mainComposer.ts";
import { useProviderEntries } from "../../../../providers/context.tsx";
import { upgradeLegacyContextMessage } from "../../../packages/shared/src/composerContextLegacy.ts";
import {
  collapseCapabilityContextForDraft,
  extractCapabilityContextForDisplay,
} from "../composer/composerCapabilityContext.ts";
import { composerDraftKeyForThread, setComposerDraftText } from "../composer/composerDraftStore.ts";
import { runProjectScriptInDrawer, setProjectScriptRunError } from "../terminal/projectScriptRun.ts";
import { useChildCardsForThread } from "./childSubagentRows.ts";
import { installHistoryAddresses, installTimelineHost } from "./hostItems.ts";
import {
  extractConversationSubagents,
  type ConversationSubagentCandidate,
} from "./conversationLinks.ts";
import {
  TimelineConversationLinkContext,
  TimelineCopyToComposerContext,
  TimelineIsGitRepoContext,
  TimelineProjectedItemsContext,
  TimelineThreadContext,
  TimelineWorkspaceContext,
  type TimelineConversationLinkContextValue,
} from "./threadContext.ts";
import { composeGoat2History, projectGoat2Lines, qualifyHistoryId, qualifyHistoryMessageId, withStreaming, type Goat2RunSummary, type Goat2ThreadInput, type HistoryAddress } from "./projectThread.ts";
import { deriveTurnDiffSummaries, toTimelineTurnDiffSummaries } from "./turnDiffSummaries.ts";
import { ScrollToEndButton } from "./TimelineOverlays.tsx";
import { ThreadFind } from "./ThreadFind.tsx";
import { useTimelineFollow } from "./useTimelineFollow.ts";
import { TurnForkMenu, type TurnForkMenuState } from "./TurnForkMenu.tsx";
import { EditFromHereMenu, type EditFromHereMenuState } from "./EditFromHereMenu.tsx";
import {
  CheckpointRollbackDialog,
  type CheckpointRollbackDialogRequest,
} from "./CheckpointRollbackDialog.tsx";
import { isThreadCardForkable } from "../../state/v2ItemSupport.ts";
import {
  currentThreadUndoMarker,
  executeCheckpointRollback,
  isUndoStateValidForThread,
  resolveCheckpointItemRollbackTarget,
  useCheckpointRollbackStore,
  useThreadCheckpoints,
} from "../../state/checkpointRollback.ts";
import { ComputerUseApprovalReceipt, ComputerUseEscStopHistoryLine, type CuaLocale } from "../cua/index.ts";
import type { ComputerUseHistoryEntry } from "./cuaReceipts.ts";
import { findThreadCard } from "../../../../host/threadIdentity.ts";

export interface V1ThreadTimelineProps extends Goat2ThreadInput {
  readonly onOpenThread: (threadId: string) => void;
  readonly parentThreadLink?: { readonly threadId: string; readonly title: string } | null;
  readonly forkedFromLink?: { readonly threadId: string; readonly title: string } | null;
  /** Visual variant: "thread" (full coding timeline) or "bot" (calm bot prose presentation). */
  readonly variant?: "thread" | "bot" | undefined;
  /** Rows after the last entry (GOAT 2's outbox: messages not yet confirmed by the host). */
  readonly footer?: ReactNode;
  /** Older log pages the host can still send (v1 TimelineHistoryControl). */
  readonly history?: { readonly hasOlder: boolean; readonly loading: boolean; readonly error?: string | null; readonly onLoadOlder: () => void } | undefined;
  /** The thread's working directory, for markdown file links and workspace assets. */
  readonly cwd?: string | undefined;
  /** The thread waits on the person (the needs-you dock is open): v1 stops the Working line. */
  readonly awaitingUser?: "approval" | "input" | null;
  /** The person's messages the host has not logged yet (GOAT 2's outbox), drawn as v1 optimistic user messages. */
  readonly pending?: ReadonlyArray<{ readonly id: string; readonly text: string; readonly createdAt: string }>;
  /** Rows another GOAT 2 surface already shows (P3-A agents section), hidden after v1 derives them; keep it a stable reference. */
  readonly rowsFilter?: (rows: MessagesTimelineRow[]) => MessagesTimelineRow[];
  /** The host admitted an input to start the next run that no run carries yet: working, as v1's connecting phase
   * (ChatView.tsx isWorking counts phase "connecting"). */
  readonly starting?: boolean;
  /** The host stopped writing this thread (card.fenced, lane C C5-3): no run is live, whatever the log says. */
  readonly stopped?: boolean;
  /** P5-W: retry a failed workspace preparation (retry_thread; v1 retryWorkspacePreparation, useWorktreeSetup.ts:141-148). */
  readonly onRetryWorkspacePreparation?: ((runId: string) => void) | undefined;
  /** Runs a fenced shell code block in the thread's drawer terminal (v1 useChatTerminalActions.ts:308-315). */
  readonly onRunShellCommand?: ((command: string) => void) | undefined;
  /** Override turn diff opener (defaults to opening the right-panel Diff surface when cwd is present). */
  readonly onOpenTurnDiff?: ((runId: string, filePath?: string) => void) | undefined;
  readonly onShowTurnDiff?: (() => void) | undefined;
  /** Wave B-2: override "Fork from this response" action; defaults to host-backed TurnForkMenu + fork_thread. */
  readonly onForkFromRun?:
    | ((input: {
        readonly sourceThreadId: string;
        readonly runId: string;
        readonly anchor?: { readonly x: number; readonly y: number };
      }) => Promise<void>)
    | undefined;
  /** Wave B-2: enable host-backed turn fork on completed assistant responses (default: thread variant + connected). */
  readonly enableTurnFork?: boolean | undefined;
  /** Wave B-2: enable checkpoint rollback ("Edit from here" & checkpoint item inspector rollback). */
  readonly enableCheckpointRollback?: boolean | undefined;
  /** Optional explicit git-repository flag (false hides checkpoint rollback and uses "Copy to composer"). */
  readonly isGitRepo?: boolean | undefined;
  /** Wave B-2: sets the thread composer draft (used by "Edit from here" restore/copy actions). */
  readonly onSetComposerDraft?: ((text: string) => void) | undefined;
  /** G25-5: subagent entries projected for this thread so `conversation://<uuid>` links can match & open them. */
  readonly conversationSubagents?: ReadonlyArray<ConversationSubagentCandidate> | undefined;
  /** G25-5: opens this thread's right-panel Agents tab (optionally selecting a specific subagent key). */
  readonly onOpenAgentsPanel?: ((selectedAgentKey?: string) => void) | undefined;
  readonly enableFind?: boolean;
  /** Inline skills whose display names should match inside ThreadFind (`⌘F`). */
  readonly skills?: readonly InlineSkill[] | undefined;
  /** Active bot display name used for Computer Use approval receipts. */
  readonly botName?: string | null | undefined;
  /** Optional locale override for Computer Use history receipt rows. */
  readonly locale?: CuaLocale | undefined;
  /** Optional explicit resume handler for the active Esc emergency-stop history line. */
  readonly onResumeComputerUse?: (() => void | Promise<unknown>) | undefined;
}

import { DefaultHtmlRenderRow, NO_OPTIMISTIC_MESSAGES, NO_SUBSCRIBE, READ_FALSE, READ_NULL_CARD } from "./timelineHelpers.tsx";
import { cachedScreenCellImagesByToolItem, latestRunOf, noop, renderComputerUseHistoryEntry, reportedUndecodable } from "./timelineHelpers.tsx";
export { renderComputerUseHistoryEntry };
const READ_NULL_HISTORY = () => null;
function sameHistoryAddresses(a: ReadonlyMap<string, HistoryAddress>, b: ReadonlyMap<string, HistoryAddress>): boolean {
  if (a.size !== b.size) return false;
  for (const [key, value] of a) {
    const other = b.get(key);
    if (!other || value.sourceThreadId !== other.sourceThreadId || value.originalItemId !== other.originalItemId || value.originalRunId !== other.originalRunId) return false;
  }
  return true;
}

export function V1ThreadTimeline(props: V1ThreadTimelineProps) {
  const {
    threadId,
    lines,
    streaming,
    streamKinds,
    running,
    childCards: childCardsProp,
    onOpenThread,
    parentThreadLink,
    forkedFromLink,
    variant = "thread",
    footer,
    history,
    cwd,
    awaitingUser = null,
    pending,
    starting = false,
    stopped = false,
    onRetryWorkspacePreparation,
    onRunShellCommand,
    onOpenTurnDiff: onOpenTurnDiffProp,
    onShowTurnDiff,
    onForkFromRun: onForkFromRunProp,
    enableTurnFork,
    enableCheckpointRollback,
    isGitRepo: isGitRepoProp,
    onSetComposerDraft,
    conversationSubagents,
    onOpenAgentsPanel,
    rowsFilter,
    enableFind = false,
    skills,
    botName,
    locale,
    onResumeComputerUse,
  } = props;
  const webT = useWebT();
  const listRef = useRef<LegendListRef | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const composerFormRef = useRef<HTMLFormElement | null>(null);
  const composerHandleRef = useThreadComposerHandleRef(threadId);
  const mainComposer = useMainComposer(threadId);
  const attachComposerReplyTarget = useComposerReplyTarget(composerFormRef, composerHandleRef);
  const hasActiveComposer = composerHandleRef.current !== null;
  const [uiState, setUiState] = useState<{
    readonly threadId: string;
    readonly expandedImage: ExpandedImagePreview | null;
    readonly contentOverflows: boolean;
  }>(() => ({
    threadId,
    expandedImage: null,
    contentOverflows: false,
  }));
  const expandedImage = uiState.threadId === threadId ? uiState.expandedImage : null;
  const contentOverflows = uiState.threadId === threadId ? uiState.contentOverflows : false;
  if (uiState.threadId !== threadId) {
    setUiState({ threadId, expandedImage: null, contentOverflows: false });
  }
  const setExpandedImage = useStableCallback((next: ExpandedImagePreview | null) =>
    setUiState((current) => ({
      threadId,
      expandedImage: next,
      contentOverflows: current.threadId === threadId ? current.contentOverflows : false,
    })),
  );
  const setContentOverflows = useStableCallback((next: boolean) =>
    setUiState((current) =>
      current.threadId === threadId && current.contentOverflows === next
        ? current
        : {
            threadId,
            expandedImage: current.threadId === threadId ? current.expandedImage : null,
            contentOverflows: next,
          },
    ),
  );
  const tr = webT;
  const [forkMenu, setForkMenu] = useState<TurnForkMenuState | null>(null);
  const [editFromHereMenu, setEditFromHereMenu] = useState<EditFromHereMenuState | null>(null);
  const [forking, setForking] = useState(false);
  const forkInFlightRef = useRef(false);
  const [rollbackDialog, setRollbackDialog] = useState<CheckpointRollbackDialogRequest | null>(null);
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const resolvedTheme = useRenderedAppearance();

  // Register the column's composer form with v1's composerReplyTarget registry so AssistantReplyButton works.
  useEffect(() => {
    if (!hasActiveComposer) return;
    const form =
      rootRef.current
        ?.closest("[data-chat-column]")
        ?.querySelector<HTMLFormElement>('[data-chat-composer-form="true"]') ?? null;
    if (!form) return;
    return attachComposerReplyTarget(form);
  }, [attachComposerReplyTarget, composerHandleRef, hasActiveComposer, threadId]);

  const handleCiteAssistantText = useCallback(
    (citation: AssistantCitation): boolean => {
      return composerHandleRef.current?.replyToResponse(citation) ?? false;
    },
    [composerHandleRef],
  );

  // Close the fork popover, edit-from-here popover, and rollback dialog when switching threads.
  useEffect(() => {
    setForkMenu(null);
    setEditFromHereMenu(null);
    setRollbackDialog(null);
  }, [threadId]);

  // The expanded inspector & workspace file actions read/write through this host (get_turn_item, workspace_write_file).
  // Optional: a timeline rendered without a host (browser tests) has none, and its inspector says not connected.
  const client = useOptionalHostClient();
  const providers = useProviderEntries();
  const hostChildCards = useChildCardsForThread(client, threadId, providers);
  const childCards = childCardsProp ?? hostChildCards;
  useLayoutEffect(() => (client ? installTimelineHost(client) : undefined), [client]);

  const card = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    client ? () => findThreadCard(client.getSnapshot().state.cards, threadId) : READ_NULL_CARD,
    READ_NULL_CARD,
  );
  const inherited = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    client ? () => client.getSnapshot().state.threads[threadId]?.inherited ?? null : READ_NULL_HISTORY,
    READ_NULL_HISTORY,
  );
  const connected = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    client ? () => client.getSnapshot().connection === "open" : READ_FALSE,
    READ_FALSE,
  );
  const computerUseStopped = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    client ? () => client.getSnapshot().computerUseState?.emergencyStopped === true : READ_FALSE,
    READ_FALSE,
  );
  const [resumingComputerUse, setResumingComputerUse] = useState(false);
  const resumeComputerUseSeqRef = useRef(0);
  const handleResumeComputerUse = () => {
    if (resumingComputerUse) return;
    if (!onResumeComputerUse && (!client || !connected)) return;
    const seq = resumeComputerUseSeqRef.current + 1;
    resumeComputerUseSeqRef.current = seq;
    setResumingComputerUse(true);
    const pendingResume = onResumeComputerUse
      ? Promise.resolve(onResumeComputerUse())
      : client
        ? client.resumeComputerUse().then((result) => {
            if (!result.ok) {
              toastManager.add({
                type: "error",
                title: webT("cua.resume.failedTitle"),
                description: result.error?.message || webT("cua.resume.failedDescription"),
              });
            }
          })
        : Promise.resolve();
    void pendingResume
      .catch((err: unknown) => {
        toastManager.add({
          type: "error",
          title: webT("cua.resume.failedTitle"),
          description: err instanceof Error ? err.message : webT("cua.resume.failedDescription"),
        });
      })
      .finally(() => {
        if (resumeComputerUseSeqRef.current === seq) {
          setResumingComputerUse(false);
        }
      });
  };

  // v1 ChatView.tsx:3481 / useChatTerminalActions.ts:308-315: run fenced shell blocks in a drawer terminal.
  const canRunShell = onRunShellCommand !== undefined || (client !== null && Boolean(cwd) && !stopped);
  const runShellCommand = useCallback(
    (command: string) => {
      if (onRunShellCommand) {
        onRunShellCommand(command);
        return;
      }
      if (!client || !cwd) return;
      setProjectScriptRunError(threadId, null);
      void runProjectScriptInDrawer({
        client,
        threadId,
        cwd,
        script: { name: "Chat code block", command },
      }).then((error) => {
        if (error !== null) {
          setProjectScriptRunError(threadId, error);
          toastManager.add({ type: "error", title: "Could not run command", description: error });
        }
      });
    },
    [client, cwd, onRunShellCommand, threadId],
  );

  // Lines project once per new line; a streamed delta only decodes the streaming items (perf budget: 5k tokens at
  // 60fps, no task over 50 ms).
  const projectedLines = useMemo(() => projectGoat2Lines(threadId, lines, childCards), [threadId, lines, childCards]);
  const screenCellImages = cachedScreenCellImagesByToolItem(lines);
  const toolRowDecorations = cachedToolRowDecorations(lines, running);
  let latestEscStopAttachmentId: string | null = null;
  for (const [attachmentId, entry] of projectedLines.computerUseHistoryByAttachmentId) {
    if (entry.kind === "esc_stop") {
      latestEscStopAttachmentId = attachmentId;
    }
  }
  const renderCuaOrHtmlRow =
    projectedLines.computerUseHistoryByAttachmentId.size > 0
      ? (row: Extract<MessagesTimelineRow, { kind: "html-render" }>) => {
          const cuaEntry = projectedLines.computerUseHistoryByAttachmentId.get(
            row.htmlRender.attachmentId,
          );
          if (cuaEntry) {
            const canResumeEscStop =
              cuaEntry.kind === "esc_stop" &&
              row.htmlRender.attachmentId === latestEscStopAttachmentId &&
              (onResumeComputerUse !== undefined || (client !== null && connected && computerUseStopped));
            return renderComputerUseHistoryEntry(cuaEntry, {
              botName: botName ?? null,
              ...(locale !== undefined ? { locale } : {}),
              ...(canResumeEscStop
                ? { onResume: handleResumeComputerUse, resuming: resumingComputerUse }
                : {}),
            });
          }
          return <DefaultHtmlRenderRow row={row} />;
        }
      : undefined;
  const childProjected = useMemo(
    () => withStreaming(projectedLines, { threadId, streaming, ...(streamKinds ? { streamKinds } : {}), ...(running ? { running } : {}) }),
    [projectedLines, threadId, streaming, streamKinds, running],
  );
  const hasFork = card?.forkedFrom != null;
  const inheritedProjection = useMemo(() => inherited && hasFork ? composeGoat2History(inherited.segments.map((segment) => ({ ...segment, inherited: true }))) : null, [inherited?.segments, hasFork]);
  const childProjection = useMemo(() => inheritedProjection ? composeGoat2History([{ threadId, lines, projected: childProjected, streaming, ...(running ? { running } : {}) }]) : null, [inheritedProjection, threadId, lines, childProjected, streaming, running]);
  const composed = useMemo(() => inheritedProjection && childProjection ? {
    visibleTurnItems: [...inheritedProjection.visibleTurnItems, ...childProjection.visibleTurnItems.map((row) => ({ ...row, position: row.position + inheritedProjection.visibleTurnItems.length }))],
    addresses: new Map([...inheritedProjection.addresses, ...childProjection.addresses]),
    runs: new Map([...inheritedProjection.runs, ...childProjection.runs]),
    decorationKeys: new Map([...inheritedProjection.decorationKeys, ...childProjection.decorationKeys]),
  } : null, [inheritedProjection, childProjection]);
  const addressesRef = useRef<ReadonlyMap<string, HistoryAddress> | null>(null);
  if (composed === null) addressesRef.current = null;
  else if (addressesRef.current === null || !sameHistoryAddresses(addressesRef.current, composed.addresses)) addressesRef.current = composed.addresses;
  const addresses = addressesRef.current;
  useLayoutEffect(() => client && addresses ? installHistoryAddresses(client, threadId, addresses) : undefined, [client, threadId, addresses]);
  const projected = useMemo(() => composed ? {
    ...childProjected,
    visibleTurnItems: composed.visibleTurnItems,
    runs: childProjected.runs.map((run) => ({ ...run, runId: qualifyHistoryId(threadId, run.runId) })),
    activeRunId: childProjected.activeRunId === null ? null : qualifyHistoryId(threadId, childProjected.activeRunId),
    retryablePreparationRunIds: new Set([...childProjected.retryablePreparationRunIds].map((id) => qualifyHistoryId(threadId, id))),
  } : childProjected, [childProjected, composed, threadId]);
  const historyScreenCellImages = useMemo(() => {
    if (!composed || !inherited) return screenCellImages;
    const mapped = new Map<string, (typeof screenCellImages extends ReadonlyMap<string, infer T> ? T : never)>();
    for (const source of [...inherited.segments, { threadId, lines }]) {
      for (const [key, value] of screenCellImagesByToolItem(source.lines)) {
        const id = composed.decorationKeys.get(qualifyHistoryId(source.threadId, key));
        if (id) mapped.set(id, value);
      }
    }
    return mapped;
  }, [composed, inherited, screenCellImages, threadId, lines]);
  const historyToolDecorations = useMemo(() => {
    if (!composed || !inherited) return toolRowDecorations;
    const mapped = new Map<string, (typeof toolRowDecorations extends ReadonlyMap<string, infer T> ? T : never)>();
    for (const source of inherited.segments) {
      for (const [key, value] of cachedToolRowDecorations(source.lines)) {
        const id = composed.decorationKeys.get(qualifyHistoryId(source.threadId, key));
        if (id) mapped.set(id, value);
      }
    }
    for (const [key, value] of toolRowDecorations) {
      const id = composed.decorationKeys.get(qualifyHistoryId(threadId, key));
      if (id) mapped.set(id, value);
    }
    return mapped;
  }, [composed, inherited, toolRowDecorations, threadId]);
  for (const bad of projected.undecodable) {
    const key = `${threadId}:${bad.itemId}`;
    if (reportedUndecodable.has(key)) continue;
    reportedUndecodable.add(key);
    console.error("v1 timeline: an item v1 cannot decode", bad);
  }
  const threadRef = useMemo(() => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)), [threadId]);
  const threadKey = scopedThreadKey(threadRef);

  // ratchet-allow manual-memo-hooks -- prevents O(M) context re-render storm across timeline rows on every streaming token delta
  const projectedItemsById = useMemo(() => {
    const map = new Map<string, OrchestrationV2ProjectedTurnItem>();
    for (const item of projectedLines.visibleTurnItems) {
      map.set(item.sourceItemId, item);
    }
    return map;
  }, [projectedLines.visibleTurnItems]);

  const isWorking = !stopped && (projected.activeRunId !== null || starting);
  const completedRunCount = projectedLines.runs.filter((run) => run.finishedAt !== null).length;

  // Checkpoint rollback store & host turn discovery (local git repos only).
  const rollbackEpoch = useCheckpointRollbackStore((state) => state.diffEpochByThread[threadId] ?? 0);
  const isRevertingCheckpoint = useCheckpointRollbackStore((state) => state.revertingByThread[threadId] === true);
  const undoState = useCheckpointRollbackStore((state) => state.undoByThread[threadId] ?? null);
  const currentUndoMarker = currentThreadUndoMarker(card);
  const visibleUndoState =
    !isWorking && isUndoStateValidForThread(undoState, currentUndoMarker, completedRunCount)
      ? undoState
      : null;

  const isRemoteThread = card?.machine != null;
  const cardAllowsRollback = card === null || (card.kind !== "bot" && !card.sideChatOf && !card.fenced);
  const rollbackSurfaceEligible =
    (enableCheckpointRollback ?? (variant === "thread" && !stopped && Boolean(cwd))) &&
    cardAllowsRollback &&
    !isRemoteThread &&
    client !== null;

  const hostCheckpoints = useThreadCheckpoints({
    client,
    threadId,
    cwd,
    enabled: rollbackSurfaceEligible && connected && isGitRepoProp !== false,
    completedRunCount,
    rollbackEpoch,
    isGitRepoHint: isGitRepoProp,
  });

  const effectiveIsGitRepo = isGitRepoProp === false ? false : hostCheckpoints.isGitRepo;
  const checkpointLoadError = rollbackSurfaceEligible && isGitRepoProp !== false ? hostCheckpoints.error : null;
  const supportsConversationRollback =
    rollbackSurfaceEligible && effectiveIsGitRepo && checkpointLoadError === null;
  const isConfirmedNonGit =
    rollbackSurfaceEligible &&
    !effectiveIsGitRepo &&
    (isGitRepoProp === false || (hostCheckpoints.loaded && checkpointLoadError === null));

  // Wire turn diff summaries (aligned strictly with authoritative host turn numbers) and click-to-open Diff surface.
  const turnDiffSummaries = useMemo(
    () => deriveTurnDiffSummaries(projectedLines.visibleTurnItems, projectedLines.runs, cwd, hostCheckpoints.turns),
    [projectedLines.visibleTurnItems, projectedLines.runs, cwd, hostCheckpoints.turns],
  );
  const timelineTurnDiffSummaries = toTimelineTurnDiffSummaries(turnDiffSummaries).map((summary) => {
    if (!composed) return summary;
    const runId = RunId.make(qualifyHistoryId(threadId, summary.runId));
    const answer = childProjection?.visibleTurnItems.findLast((row) => row.item.type === "assistant_message" && row.item.runId === runId)?.item;
    return {
      ...summary,
      runId,
      assistantMessageId: summary.assistantMessageId === null ? null : answer?.type === "assistant_message" ? answer.messageId : MessageId.make(qualifyHistoryMessageId(threadId, summary.assistantMessageId, summary.runId)),
    };
  });

  const readyHostTurns = hostCheckpoints.turns.filter((t) => t.status === "ready");
  const availableRevertTurnCounts: ReadonlySet<number> | undefined = supportsConversationRollback
    ? new Set(readyHostTurns.map((t) => t.turn))
    : undefined;

  const firstVisibleRun = projectedLines.runs[0];
  const firstVisibleRunHostTurn = firstVisibleRun
    ? hostCheckpoints.turns.find((t) => t.runId === firstVisibleRun.runId)?.turn
    : undefined;
  const firstVisibleRunStartsAtTurn1 =
    !history?.hasOlder &&
    (firstVisibleRun === undefined ||
      firstVisibleRunHostTurn === 1 ||
      (firstVisibleRun.finishedAt === null && readyHostTurns.every((t) => t.turn === 0)));

  const threadStartCheckpointAvailable =
    supportsConversationRollback &&
    (availableRevertTurnCounts?.has(0) ?? false) &&
    firstVisibleRunStartsAtTurn1;

  const openTurnDiff = useCallback<OpenTurnDiff>(
    (runId, filePath, sourceItem) => {
      const address = composed?.runs.get(runId);
      if (composed && (address ? address.sourceThreadId !== threadId : !childProjected.runs.some((run) => run.runId === runId))) return;
      const hostRunId = address ? RunId.make(address.originalRunId) : runId;
      if (onOpenTurnDiffProp) {
        onOpenTurnDiffProp(hostRunId, filePath);
        return;
      }
      useChangesScopeStore.getState().setThreadScope(threadKey, false);
      if (sourceItem) {
        useDiffPanelStore.getState().selectToolCall(threadRef, sourceItem, filePath);
      } else {
        useDiffPanelStore.getState().selectTurn(threadRef, hostRunId, filePath);
      }
      useRightPanelStore.getState().open(threadRef, "diff");
      onShowTurnDiff?.();
    },
    [childProjected.runs, composed, onOpenTurnDiffProp, onShowTurnDiff, threadId, threadKey, threadRef],
  );
  const effectiveOpenTurnDiff = onOpenTurnDiffProp !== undefined || ((variant === "thread" || onShowTurnDiff !== undefined) && Boolean(cwd))
    ? openTurnDiff
    : undefined;

  const {
    liveFollowEnabled,
    showScrollToEnd,
    attachTimelineViewport,
    handleIsAtEndChange,
    handleToolOutputCollapsedAtEnd,
    scrollToEnd: handleScrollToEnd,
  } = useTimelineFollow({
    threadKey,
    listRef,
    pending,
  });

  // Turn Fork (`onForkFromRun`): worktree fork is local git repo only.
  const canForkIntoWorktree =
    !isRemoteThread &&
    (hostCheckpoints.loaded
      ? hostCheckpoints.isGitRepo
      : Boolean(card?.workspace?.branch || card?.workspace?.worktreePath));
  const inWorktree = Boolean(card?.workspace?.worktreePath);

  const executeFork = async (
    sourceThreadId: string,
    runId: string,
    worktree?: ForkWorktreeOptions,
    initialDraft?: string,
  ) => {
    if (forkInFlightRef.current) return;
    if (!client) {
      toastManager.add({
        type: "error",
        title: "Could not fork thread",
        description: "Not connected to GOAT host.",
      });
      return;
    }
    forkInFlightRef.current = true;
    setForking(true);
    try {
      const result = await client.command({
        type: "fork_thread",
        threadId: sourceThreadId,
        runId,
        ...(worktree ? { worktree } : {}),
      });
      if (!result.ok) {
        toastManager.add({
          type: "error",
          title: "Could not fork thread",
          description: result.error?.message || "Failed to fork thread.",
        });
        return;
      }
      setForkMenu(null);
      setEditFromHereMenu(null);
      const forkedId = result.value?.threadId;
      if (forkedId) {
        if (initialDraft !== undefined) {
          setComposerDraftText(composerDraftKeyForThread(forkedId), initialDraft);
        }
        onOpenThread(forkedId);
      }
    } finally {
      forkInFlightRef.current = false;
      setForking(false);
    }
  };

  const defaultForkEnabled =
    (enableTurnFork ?? (variant === "thread" && !stopped && client !== null)) &&
    (client === null || isThreadCardForkable(card, connected));

  const handleDefaultForkFromRun = async (input: {
    readonly sourceThreadId: ThreadId;
    readonly runId: RunId;
    readonly anchor?: { readonly x: number; readonly y: number };
  }) => {
    if (canForkIntoWorktree) {
      setForkMenu({
        sourceThreadId: input.sourceThreadId,
        runId: input.runId,
        anchor: input.anchor ?? { x: 160, y: 160 },
        inWorktree,
      });
      return;
    }
    await executeFork(input.sourceThreadId, input.runId);
  };

  const forkHandler = onForkFromRunProp
    ? (input: {
        readonly sourceThreadId: ThreadId;
        readonly runId: RunId;
        readonly anchor?: { readonly x: number; readonly y: number };
      }) => onForkFromRunProp(input)
    : defaultForkEnabled
      ? handleDefaultForkFromRun
      : undefined;
  const effectiveOnForkFromRun = forkHandler ? (input: { readonly sourceThreadId: ThreadId; readonly runId: RunId; readonly anchor?: { readonly x: number; readonly y: number } }) => {
    if (!composed) return forkHandler(input);
    const address = composed.runs.get(input.runId);
    if (!address || address.sourceThreadId !== input.sourceThreadId) return Promise.reject(new Error("The source run is no longer available."));
    return forkHandler({ ...input, sourceThreadId: ThreadId.make(address.sourceThreadId), runId: RunId.make(address.originalRunId) });
  } : undefined;

  // Wave B-2: Checkpoint Rollback handlers (timeline "Edit from here" + V2ItemInspector "Roll back").
  const applyMessageToComposer = (text: string) => {
    if (onSetComposerDraft) {
      onSetComposerDraft(text);
      return;
    }
    if (mainComposer?.replaceDraft) {
      mainComposer.replaceDraft(text);
      return;
    }
    composerHandleRef.current?.insertTextAtEnd(text);
    composerHandleRef.current?.focusAtEnd();
  };

  const handleRevertToTurnCount = (targetTurnCount: number, messageId: MessageId) => {
    if (!supportsConversationRollback) return;
    let messageText = "";
    for (const projectedItem of projected.visibleTurnItems) {
      const item = projectedItem.item;
      if (item.type === "user_message" && (item.messageId === messageId || String(item.id) === String(messageId))) {
        messageText = collapseCapabilityContextForDraft(item.text);
        break;
      }
    }
    const summary =
      targetTurnCount > 0
        ? turnDiffSummaries.find((s) => s.checkpointTurnCount === targetTurnCount)
        : undefined;
    const hostTurn = hostCheckpoints.turns.find((t) => t.turn === targetTurnCount);
    const completedRuns = projectedLines.runs.filter((run) => run.finishedAt !== null);
    const resolvedRunId =
      targetTurnCount >= 1
        ? (summary?.runId ?? hostTurn?.runId ?? completedRuns[targetTurnCount - 1]?.runId ?? null)
        : null;
    const filesSummary =
      hostTurn?.files ??
      (summary?.filesTotal && summary.filesTotal.count > 0 && summary.filesTotal.additions !== undefined && summary.filesTotal.deletions !== undefined
        ? { count: summary.filesTotal.count, additions: summary.filesTotal.additions, deletions: summary.filesTotal.deletions } : null);
    const request: CheckpointRollbackDialogRequest = {
      threadId,
      turn: targetTurnCount,
      runId: resolvedRunId,
      source: "user-message",
      messageText,
      filesSummary,
      restoreSafety: hostCheckpoints.restoreSafety,
    };
    const activeRect =
      typeof document !== "undefined" && document.activeElement instanceof HTMLElement
        ? document.activeElement.getBoundingClientRect()
        : null;
    const anchor =
      activeRect && (activeRect.width > 0 || activeRect.height > 0)
        ? { x: activeRect.left, y: activeRect.bottom }
        : { x: 180, y: 180 };
    setEditFromHereMenu({
      request,
      anchor,
      canFork: defaultForkEnabled && resolvedRunId !== null,
    });
  };

  const handleEditFromHereFork = () => {
    const runId = editFromHereMenu?.request.runId;
    if (!editFromHereMenu || !editFromHereMenu.canFork || !runId) return;
    const req = editFromHereMenu.request;
    void executeFork(req.threadId, runId, undefined, req.messageText);
  };

  const handleEditFromHereRestore = () => {
    if (!editFromHereMenu) return;
    const req = editFromHereMenu.request;
    setEditFromHereMenu(null);
    setRollbackDialog(req);
  };

  const handleRollbackCheckpoint = (input: { readonly checkpointId: string; readonly scopeId: string }) => {
    if (!supportsConversationRollback) return;
    const { turn: matchedTurn, runId: matchedRunId, filesSummary } =
      resolveCheckpointItemRollbackTarget({
        checkpointId: input.checkpointId,
        visibleTurnItems: projected.visibleTurnItems,
        hostCheckpoints: hostCheckpoints.turns,
        turnDiffSummaries,
      });
    if (matchedTurn === null) {
      toastManager.add({
        type: "error",
        title: "Could not roll back checkpoint",
        description: "The target turn for this checkpoint could not be identified.",
      });
      return;
    }
    setRollbackDialog({
      threadId,
      turn: matchedTurn,
      runId: matchedRunId,
      source: "checkpoint-item",
      filesSummary,
      restoreSafety: hostCheckpoints.restoreSafety,
    });
  };

  const handleConfirmRollbackRestore = () => {
    if (!rollbackDialog || !client) return;
    const req = rollbackDialog;
    void executeCheckpointRollback({
      client,
      threadId: req.threadId,
      turn: req.turn,
      restoreFiles: true,
      isWorking,
      completedRunCount,
    }).then((outcome) => {
      if (outcome.ok) {
        setRollbackDialog(null);
        if (req.source === "user-message" && req.messageText !== undefined) {
          applyMessageToComposer(req.messageText);
        }
      }
    });
  };

  const handleCopyToComposerOnly = () => {
    if (!rollbackDialog || rollbackDialog.messageText === undefined) return;
    const text = rollbackDialog.messageText;
    setRollbackDialog(null);
    applyMessageToComposer(text);
  };

  const handleInspectRollbackDiff = () => {
    if (!rollbackDialog) return;
    const runId = rollbackDialog.runId;
    setRollbackDialog(null);
    if (runId && effectiveOpenTurnDiff) {
      effectiveOpenTurnDiff(RunId.make(runId));
      return;
    }
    useRightPanelStore.getState().open(threadRef, "diff");
  };

  const handleUndoRollback = () => {
    if (!client) return;
    void executeCheckpointRollback({
      client,
      threadId,
      restoreFiles: true,
      undo: true,
      isWorking,
    });
  };

  // v1 shows a message the server has not confirmed as an optimistic user message (session-logic optimisticMessages).
  const optimisticMessages = useMemo<ReadonlyArray<ChatMessage>>(
    () =>
      pending && pending.length > 0
        ? pending.map((m) => {
            const extracted = extractCapabilityContextForDisplay(m.text);
            if (extracted) {
              const upgradedLegacy = upgradeLegacyContextMessage(extracted.text);
              const records =
                upgradedLegacy.records.length > 0
                  ? [...extracted.records, ...upgradedLegacy.records]
                  : [...extracted.records];
              return {
                id: MessageId.make(m.id),
                role: "user",
                text: upgradedLegacy.records.length > 0 ? upgradedLegacy.text : extracted.text,
                context: { version: 1 as const, records },
                runId: null,
                streaming: false,
                createdAt: m.createdAt,
                updatedAt: m.createdAt,
              };
            }
            return {
              id: MessageId.make(m.id),
              role: "user",
              text: m.text,
              runId: null,
              streaming: false,
              createdAt: m.createdAt,
              updatedAt: m.createdAt,
            };
          })
        : NO_OPTIMISTIC_MESSAGES,
    [pending],
  );
  const entries = useIncrementalTimelineEntries(threadKey, {
    visibleTurnItems: projected.visibleTurnItems,
    optimisticMessages,
  });
  const latestRun = latestRunOf(projected.runs);
  const historyControls: MessagesTimelineHistoryControls | undefined = history
    ? { hasMoreHistory: history.hasOlder, loading: history.loading, error: history.error ?? null, onLoadEarlier: history.onLoadOlder }
    : undefined;
  const undecodable = projected.undecodable.length;

  const mergedConversationSubagents = useMemo(
    () => extractConversationSubagents(lines, running, conversationSubagents),
    [lines, running, conversationSubagents],
  );
  const conversationLinkContext = useMemo<TimelineConversationLinkContextValue>(
    () => ({
      subagents: mergedConversationSubagents,
      onOpenThread,
      ...(onOpenAgentsPanel ? { onOpenAgentsPanel } : {}),
    }),
    [mergedConversationSubagents, onOpenThread, onOpenAgentsPanel],
  );

  return (
    // P3-R / Wave 2C / G25-5 / Wave B-2: rows that load a thread's kept files, workspace assets, item support, or conversation:// links read context here.
    <TimelineThreadContext.Provider value={threadId}>
      <TimelineWorkspaceContext.Provider value={cwd ?? null}>
        <TimelineIsGitRepoContext.Provider value={isGitRepoProp === false ? false : hostCheckpoints.loaded ? hostCheckpoints.isGitRepo : null}>
        <TimelineCopyToComposerContext.Provider value={isConfirmedNonGit ? applyMessageToComposer : null}>
        <TimelineProjectedItemsContext.Provider value={projectedItemsById}>
        <TimelineConversationLinkContext.Provider value={conversationLinkContext}>
        <ScreenCellImagesContext value={historyScreenCellImages}>
        <ToolRowDecorationsContext value={historyToolDecorations}>
        <ComposerHandleContext.Provider value={composerHandleRef}>
        <div
          ref={rootRef}
          data-goat2-timeline-root=""
          data-bot-calm-timeline={variant === "bot" ? "" : undefined}
          className={variant === "bot" ? "goat-bot-prose relative flex min-h-0 min-w-0 flex-1 flex-col" : "relative flex min-h-0 min-w-0 flex-1 flex-col"}
        >
          <ThreadFind enabled={enableFind} threadKey={threadKey} items={projected.visibleTurnItems} cwd={cwd} skills={skills} hasOlder={history?.hasOlder ?? false} loading={history?.loading ?? false} pageError={history?.error ?? null} onLoadOlder={history?.onLoadOlder ?? noop} connected={connected}>
          {inherited?.status === "incomplete" ? <div role="status" className="mx-auto w-full max-w-3xl px-5 pt-1 text-sm text-muted-foreground">Some inherited history is unavailable.</div> : null}
          {!parentThreadLink && forkedFromLink ? (
            <div data-forked-from-divider="" className="mx-auto w-full max-w-3xl px-5 pt-1 sm:pt-2">
              <TimelineSystemDivider
                label={webT("timeline.forkedFrom")}
                detail={forkedFromLink.title}
                icon={GitForkIcon}
                actionLabel={webT("timeline.openParentThread")}
                onAction={() => onOpenThread(forkedFromLink.threadId)}
              />
            </div>
          ) : null}
          <MessagesTimeline
            isWorking={isWorking}
            activeTurnInProgress={isWorking}
            activeTurnStartedAt={stopped ? null : projected.activeRunStartedAt}
            awaitingUser={awaitingUser}
            listRef={listRef}
            timelineEntries={entries}
            latestRun={latestRun}
            runningRunId={stopped || projected.activeRunId === null ? null : RunId.make(projected.activeRunId)}
            turnDiffSummaries={timelineTurnDiffSummaries}
            runs={[]}
            retryableWorkspacePreparationRunIds={projected.retryablePreparationRunIds as ReadonlySet<RunId>}
            {...(hasActiveComposer ? { onCiteAssistantText: handleCiteAssistantText } : {})}
            {...(onRetryWorkspacePreparation ? { onRetryWorkspacePreparation: (runId: RunId) => {
              const address = composed?.runs.get(runId);
              if (composed && (!address || address.sourceThreadId !== threadId)) return;
              onRetryWorkspacePreparation(address?.originalRunId ?? runId);
            } } : {})}
            {...(canRunShell ? { onRunShellCommand: runShellCommand } : {})}
            {...(effectiveOpenTurnDiff ? { onOpenTurnDiff: effectiveOpenTurnDiff } : {})}
            {...(effectiveOnForkFromRun ? { onForkFromRun: effectiveOnForkFromRun } : {})}
            // v1 MessagesTimeline.tsx:1119-1132 @ 916b5ccc1b2 renders the parent divider.
            parentThreadLink={parentThreadLink ? { threadId: ThreadId.make(parentThreadLink.threadId), title: parentThreadLink.title } : null}
            routeThreadKey={threadKey}
            onOpenThread={onOpenThread}
            onRollbackCheckpoint={handleRollbackCheckpoint}
            supportsConversationRollback={supportsConversationRollback}
            threadStartCheckpointAvailable={threadStartCheckpointAvailable}
            availableRevertTurnCounts={availableRevertTurnCounts}
            onRevertToTurnCount={handleRevertToTurnCount}
            isRevertingCheckpoint={isRevertingCheckpoint}
            onImageExpand={setExpandedImage}
            activeThreadEnvironmentId={GOAT2_ENVIRONMENT_ID}
            markdownCwd={cwd}
            resolvedTheme={resolvedTheme}
            timestampFormat={timestampFormat}
            workspaceRoot={cwd}
            anchorMessageId={null}
            onAnchorReady={noop}
            onAnchorSizeChanged={noop}
            contentInsetEndAdjustment={0}
            emptyPlaceholderInset={0}
            hideEmptyPlaceholder
            liveFollowEnabled={liveFollowEnabled}
            onViewportAttach={attachTimelineViewport}
            onIsAtEndChange={handleIsAtEndChange}
            onToolOutputCollapsedAtEnd={handleToolOutputCollapsedAtEnd}
            onContentOverflowChange={setContentOverflows}
            historyControls={historyControls}
            {...(renderCuaOrHtmlRow ? { renderHtmlRender: renderCuaOrHtmlRow } : {})}
            {...(rowsFilter ? { rowsFilter } : {})}
            footer={
              footer || undecodable > 0 || visibleUndoState !== null || checkpointLoadError !== null ? (
                <>
                  {checkpointLoadError !== null ? (
                    <div
                      role="alert"
                      data-checkpoint-load-error=""
                      className="mx-auto mb-2 flex w-full max-w-3xl items-center justify-between gap-2 rounded-lg border border-border bg-muted/40 px-3 py-1.5 text-xs text-destructive"
                    >
                      <span>{`Checkpoint rollback unavailable: ${checkpointLoadError}`}</span>
                    </div>
                  ) : null}
                  {visibleUndoState !== null ? (
                    <div
                      role="status"
                      data-checkpoint-undo-banner=""
                      className="mx-auto mb-2 flex w-full max-w-3xl items-center justify-between gap-2 rounded-lg border border-border bg-muted/40 px-3 py-1.5 text-xs text-foreground"
                    >
                      <span>
                        {visibleUndoState.label
                          ? tr("rollback.strip.restored", { target: visibleUndoState.label })
                          : tr("rollback.strip.restoredFallback")}
                      </span>
                      <div className="flex shrink-0 items-center gap-2">
                        <button
                          type="button"
                          data-checkpoint-undo-action=""
                          disabled={isRevertingCheckpoint || isWorking}
                          onClick={handleUndoRollback}
                          className="cursor-pointer rounded-md border border-border bg-background px-2 py-0.5 font-medium text-foreground hover:bg-muted/70 disabled:cursor-not-allowed disabled:opacity-50"
                        >
                          {isRevertingCheckpoint
                            ? tr("rollback.strip.undoing")
                            : tr("rollback.strip.undo")}
                        </button>
                        <button
                          type="button"
                          data-checkpoint-undo-dismiss=""
                          onClick={() =>
                            useCheckpointRollbackStore
                              .getState()
                              .clearUndoAvailable(threadId, { dismissed: true })
                          }
                          className="cursor-pointer text-muted-foreground hover:text-foreground"
                        >
                          {tr("rollback.strip.dismiss")}
                        </button>
                      </div>
                    </div>
                  ) : null}
                  {footer}
                  {undecodable > 0 ? (
                    <div role="alert" data-v1-undecodable={undecodable} className="px-1 pb-2 text-destructive text-xs">
                      {undecodable === 1 ? "1 item in this thread could not be shown." : `${undecodable} items in this thread could not be shown.`}
                    </div>
                  ) : null}
                </>
              ) : null
            }
          />
          </ThreadFind>
          {showScrollToEnd && contentOverflows ? (
            <ScrollToEndButton bottom={12} onScrollToEnd={handleScrollToEnd} />
          ) : null}
          {expandedImage ? (
            <ExpandedImageDialog preview={expandedImage} onClose={() => setExpandedImage(null)} />
          ) : null}
          {forkMenu ? (
            <TurnForkMenu
              state={forkMenu}
              busy={forking}
              onForkCurrent={() => void executeFork(forkMenu.sourceThreadId, forkMenu.runId)}
              onForkNewWorktree={() =>
                void executeFork(forkMenu.sourceThreadId, forkMenu.runId, { includeUncommitted: true })
              }
              onClose={() => {
                if (!forking) setForkMenu(null);
              }}
            />
          ) : null}
          {editFromHereMenu ? (
            <EditFromHereMenu
              state={editFromHereMenu}
              busy={forking}
              onForkAndEdit={handleEditFromHereFork}
              onRestoreFiles={handleEditFromHereRestore}
              onClose={() => {
                if (!forking) setEditFromHereMenu(null);
              }}
            />
          ) : null}
          <CheckpointRollbackDialog
            request={rollbackDialog}
            isWorking={isWorking}
            busy={isRevertingCheckpoint}
            onClose={() => setRollbackDialog(null)}
            onConfirmRestore={handleConfirmRollbackRestore}
            onCopyToComposerOnly={
              rollbackDialog?.source === "user-message" ? handleCopyToComposerOnly : undefined
            }
            onInspectDiff={
              effectiveOpenTurnDiff !== undefined ? handleInspectRollbackDiff : undefined
            }
          />
        </div>
        </ComposerHandleContext.Provider>
        </ToolRowDecorationsContext>
        </ScreenCellImagesContext>
        </TimelineConversationLinkContext.Provider>
        </TimelineProjectedItemsContext.Provider>
        </TimelineCopyToComposerContext.Provider>
        </TimelineIsGitRepoContext.Provider>
      </TimelineWorkspaceContext.Provider>
    </TimelineThreadContext.Provider>
  );
}

// GOAT 2 seam (lane F, wp7 / Wave 2C / Wave B-2; owner 2026-11-29 decision: the thread view renders from v1 components):
// a GOAT 2 thread drawn by v1's own MessagesTimeline (lifted unchanged, with its LegendList, rows, ChatMarkdown
// and folds). Wires local/tool-output image expansion (ExpandedImageDialog), inline file-change & turn diffs
// (deriveTurnDiffSummaries + onOpenTurnDiff -> DiffPanel), Turn Fork (onForkFromRun + TurnForkMenu),
// Checkpoint Rollback (onRevertToTurnCount + onRollbackCheckpoint + CheckpointRollbackDialog + Undo safety),
// scroll-to-bottom pill (ScrollToEndButton), and optional calm bot presentation (`variant="bot"` for BotChat).
import { cloudRefOfRow } from "../ui-state/rowPlace.ts";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { linkedCloudCard } from "../cloud-agents/cloudRunCard.ts";
import { useCloudThreadLink } from "../cloud-agents/cloudThreadLinks.ts";
import { memo, use, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { cacheLast } from "../lib/cacheLast.ts";
import { useRenderPhase } from "../lib/renderPhase.ts";import { createPortal } from "react-dom";
import type { LegendListRef } from "@legendapp/list/react";
import { RunId, ThreadId, type AssistantCitation, type MessageId } from "@goat2/contracts";
import type { HandoffTimelineRun } from "../components/chat/V2LifecycleRow.tsx";
import { deriveHandoffTimelineRuns, useThreadStatusLineNode } from "./ThreadStatusLineBanner.tsx";
import type { ForkWorktreeOptions, ThreadCard } from "@goat2/contracts-rs";
import type { InlineSkill } from "@goat2/client/inline-skills";
import { scopedThreadKey, scopeThreadRef } from "@goat2/client/scoped-refs";
import { useIncrementalTimelineEntries } from "../hooks/useIncrementalTimelineEntries.ts";
import { useStableCallback } from "../hooks/useStableCallback.ts";
import { HtmlRenderFrame } from "./deferredTimelineParts.tsx";
import { MessagesTimeline, type MessagesTimelineHistoryControls } from "../components/chat/MessagesTimeline.tsx";
import { TimelineSystemDivider } from "../components/chat/TimelineSystemDivider.tsx";
import { GitForkIcon } from "../components/solar/index.tsx";
import type { MessagesTimelineRow } from "../components/chat/MessagesTimeline.logic.ts";
import { TimelineRowCtx } from "../components/chat/timelineRowContext.ts";
import { useComposerReplyTarget } from "../components/chat/composerReplyTarget.ts";
import { quoteMessage } from "../quote/quotedMessage.ts";
import { quotedRow } from "../quote/revealMessage.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { useDiffPanelStore } from "../diffPanelStore.ts";
import { openDiffTab, openPanelTab } from "../rightPanel/openPanelTab.ts"; import { PanelThreadContext } from "../rightPanel/panelThreadContext.ts";
import type { OpenTurnDiff } from "../components/chat/diffPanelTypes.ts";
import type { ChatFileAttachment } from "../types.ts";
import { ComposerHandleContext, useThreadComposerHandleRef } from "../composerHandleContext.ts";
import { useChangesScopeStore } from "../state/review.ts"; import { TurnThreadContextNode } from "../state/turnThreadCardPlace.ts";
import { useClientSettings } from "../hooks/useSettings.ts";
import { useRenderedAppearance } from "../hooks/useTheme.ts";
import { ExpandedImageDialog } from "../deferredExpandedImageDialog.ts";
import type { ExpandedImagePreview } from "../components/chat/ExpandedImagePreview.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { forkOperation } from "../forkOperation.ts";
import { ScreenCellImagesContext } from "./screenCellThumbnails.tsx";
import { ToolRowDecorationsContext, cachedToolRowDecorations } from "./toolRowDecorations.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT, useWebLocale } from "../i18n/index.ts";
import { useMainComposer } from "../threads/mainComposer.ts";
import { useProviderEntries } from "../providers/context.tsx";
import { collapseCapabilityContextForDraft } from "../composer/composerCapabilityContext.ts";
import {
  insertOutboxStatusRows,
  OUTBOX_STATUS_PREFIX,
  OutboxBubbleStatus,
  resolvePendingMessageId,
  type PendingOutboxMeta,
  type PendingTimelineMessage,
} from "./outboxTimeline.tsx";
import { replyCaptionFor, withReplyCaptionRows, type ReplyCaptionProps } from "./replyCaptionRows.tsx";
import { composerDraftKeyForThread, setComposerDraftText } from "../composer/composerDraftStore.ts";
import { runProjectScriptInDrawer, setProjectScriptRunError } from "../terminal/projectScriptRun.ts";
import { pasteCodeBlockBesideChat } from "../terminal/terminalCodeBlockPaste.ts";
import { useChildCardsForThread, type ThreadMachineProviders } from "./childSubagentRows.ts";
import { installTimelineHost, installTimelineThreadScope } from "./hostItems.ts";
import { type ConversationSubagentCandidate } from "./conversationLinks.ts";
import { timelineBodyPropsEqual, useStableTimelineProps, type V1ThreadTimelineBodyProps } from "./stableTimelineProps.ts";
import {
  TimelineBranchContext, TimelineConversationLinkContext, TimelineCheckpointPendingContext, TimelineMessageForkContext,
  TimelineIsGitRepoContext, TimelineProjectedItemsContext, TimelineThreadContext, TimelineWorkspaceContext, TurnMemoryHiddenContext,
} from "./threadContext.ts";
import { hostFoldedTurnsByRunId, threadFindHistory, qualifyHistoryId, type Goat2RunSummary, type Goat2ThreadInput } from "./projectThread.ts";
import { timelineDecodeCache } from "./decodeCacheRegistry.ts";
import { botChatRhythmFilter } from "./botChatRhythm.ts";
import { createTimelineProjection } from "./timelineProjection.ts";
import { createForkHistoryProjection, qualifyForkDiffSummaries, resolveForkRun, useHistoryAddresses, useInheritedHistory } from "./forkHistoryProjection.ts";
import { deriveTurnDiffSummaries, toTimelineTurnDiffSummaries } from "./turnDiffSummaries.ts";
import { ScrollToEndButton } from "./TimelineOverlays.tsx";
import { CHAT_LANE_PADDING } from "./chatLanePadding.ts";
import { LazyThreadFind } from "./LazyThreadFind.tsx";
import { findableItems } from "./findableItems.ts";
import { useOlderLinesReader } from "./olderLinesReader.ts";
import { useTimelineFollow } from "./useTimelineFollow.ts";
import { SCROLL_TO_END_GAP_PX, useScrollToEndClearance } from "./useScrollToEndClearance.ts";
import { useThreadFindStore } from "../components/chat/threadFindStore.ts";
import { V1Boundary } from "../V1Boundary.tsx";
import type { TurnForkMenuState } from "./TurnForkMenu.tsx";
import type { CheckpointRollbackDialogRequest } from "./CheckpointRollbackDialog.tsx";
import { RewoundBranchBanner } from "./BranchSwitcher.tsx";
import { DeferredCheckpointRollbackDialog, DeferredTurnForkMenu } from "./deferredRewindBranchDialog.ts";
import { useMessageForkContext } from "./userMessageFork.ts";
import { resolveLocalBranchRunId, useTimelineBranchController } from "./branchActions.ts";
import { isThreadCardForkable } from "../state/v2ItemSupport.ts";
import { applyCheckpointPlan, redoCheckpointRestore } from "../state/checkpointPlanRestore.ts";
import { checkpointLoadErrorBanner, currentThreadUndoMarker, executeCheckpointRollback, isUndoStateValidForThread, resolveCheckpointItemRollbackTarget, useCheckpointRollbackStore, useCheckpointPending, useThreadCheckpoints } from "../state/checkpointRollback.ts";
import type { CuaLocale } from "../cua/cuaCopy.ts";
import type { ComputerUseHistoryEntry } from "./cuaReceipts.ts";
import { findThreadCard, threadKey as machineThreadKey, threadKeyParts } from "../host/threadIdentity.ts";
import { SetupRefusalContext, setupRefusalActions } from "../worktree/setupRefusalContext.tsx";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { DefaultHtmlRenderRow, NO_SUBSCRIBE, READ_FALSE, READ_NULL_CARD, remotePanelsSubscriber, cachedScreenCellImagesByToolItem, cardActiveRun, forkFromTimeline, latestRunOf, noop, renderComputerUseHistoryEntry, reportUndecodableItems, useRemoteCheckpointControls } from "./timelineHelpers.tsx";
import { itemsMayNameSkills, useThreadMessageSkills } from "./messageSkills.ts";
import { LiveVisualFollowUpContext, type LiveVisualFollowUpHandler } from "../components/chat/liveVisualFollowUp.ts";
import { WebWorkShimmerArbiterProvider } from "../motion/index.ts";

export interface V1ThreadTimelineProps extends Goat2ThreadInput, ReplyCaptionProps {
  readonly onOpenThread: (threadId: string) => void;
  /** Thread owning the mounted right panel (parent thread for Side Chats); defaults to PanelThreadContext, card.sideChatOf, then threadId. */
  readonly panelThreadId?: string | undefined;
  readonly parentThreadLink?: { readonly threadId: string; readonly title: string } | null;
  readonly forkedFromLink?: { readonly threadId: string; readonly title: string } | null;
  /** Visual variant: "thread" (full coding timeline) or "bot" (calm bot prose presentation). */
  readonly variant?: "thread" | "bot" | undefined;
  /** Rows after the last entry (GOAT 2's outbox: messages not yet confirmed by the host). */
  readonly footer?: ReactNode;
  /** Older log pages the host can still send (v1 TimelineHistoryControl). */
  readonly history?: { readonly hasOlder: boolean; readonly loading: boolean; readonly error?: string | null; readonly progressKey?: string | null; readonly onLoadOlder: () => void; readonly onFindOlder?: (() => void) | undefined } | undefined;
  /** The thread's working directory, for markdown file links and workspace assets. */
  readonly cwd?: string | undefined;
  /** The thread waits on the person (the needs-you dock is open): v1 stops the Working line. */
  readonly awaitingUser?: "approval" | "input" | null;
  /** The person's messages the host has not logged yet (GOAT 2's outbox), drawn as v1 optimistic user messages. */
  readonly pending?: ReadonlyArray<PendingTimelineMessage>;
  /** Rows another GOAT 2 surface already shows (P3-A agents section), hidden after v1 derives them; keep it a stable reference. */
  readonly rowsFilter?: (rows: MessagesTimelineRow[]) => MessagesTimelineRow[];
  /** Bot variant: assistant message ids that start a new bubble group (the unread divider); keep it a stable reference. */ readonly botGroupBreakIds?: ReadonlySet<string>;
  /** A live-html visual's follow-up (goat-viz `followUp`): sent as the next message (liveVisualFollowUp.ts). */ readonly onVisualFollowUp?: LiveVisualFollowUpHandler | undefined;
  /** The host admitted an input to start the next run that no run carries yet: working, as v1's connecting phase
   * (ChatView.tsx isWorking counts phase "connecting"). */
  readonly starting?: boolean;
  /** The host stopped writing this thread (card.fenced, lane C C5-3): no run is live, whatever the log says. */
  readonly stopped?: boolean;
  readonly isCompacting?: boolean;
  readonly awaitingRequestId?: string | null;
  readonly runs?: ReadonlyArray<HandoffTimelineRun>;
  readonly onUnsnooze?: (() => void) | undefined;
  readonly onUnsettle?: (() => void) | undefined;
  /** P5-W: retry a failed workspace preparation (retry_thread; v1 retryWorkspacePreparation, useWorktreeSetup.ts:141-148). */
  readonly onRetryWorkspacePreparation?: ((runId: string) => void) | undefined;
  readonly onSkipSetup?: ((runId: string) => Promise<void>) | null | undefined; readonly onApproveSetup?: ((runId: string, digest: string) => Promise<void>) | null | undefined;
  readonly onCancelSetup?: ((runId: string) => Promise<void>) | null | undefined;
  readonly setupWorkspace?: { readonly worktreePath: string | null; readonly branch: string | null } | undefined;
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
  /** The composer area below the timeline (for ScrollToEndButton clearance and centering parity with GOAT 1). */
  readonly composerArea?: HTMLElement | null | undefined;
  /** A strip between the timeline and its composer where the Scroll to end pill sits, off the text (agent detail). */
  readonly scrollToEndDock?: HTMLElement | null | undefined;
  /** The provider list of the machine a remote thread runs on (useMachineProviders): drivers for its child rows. */
  readonly threadMachineProviders?: ThreadMachineProviders | undefined;
}
export { renderComputerUseHistoryEntry };

/** Part 3 #4: the body is memoized on stable callbacks; subagents reach rows through the link context (stableTimelineProps.ts). */
export function V1ThreadTimeline(props: V1ThreadTimelineProps) {
  const { body, conversationLinkContext } = useStableTimelineProps(props);
  return <TimelineConversationLinkContext.Provider value={conversationLinkContext}><LiveVisualFollowUpContext value={body.onVisualFollowUp}><V1ThreadTimelineMemo {...body} /></LiveVisualFollowUpContext></TimelineConversationLinkContext.Provider>;
}


const V1ThreadTimelineMemo = memo(function V1ThreadTimelineBody(props: V1ThreadTimelineBodyProps) {
  const {
    threadId, lines, streaming, streamKinds, running, childCards: childCardsProp, onOpenThread,
    parentThreadLink, forkedFromLink, variant = "thread", footer, history, foldedTurns, foldPages, onExpandFoldedTurn, cwd, awaitingUser = null,
    awaitingRequestId = null, isCompacting = false, runs: runsProp, onUnsnooze, onUnsettle, pending,
    starting = false, stopped = false, onRetryWorkspacePreparation,
    onSkipSetup, onApproveSetup, onCancelSetup, setupWorkspace, onRunShellCommand, onOpenTurnDiff: onOpenTurnDiffProp,
    onShowTurnDiff, onForkFromRun: onForkFromRunProp, enableTurnFork, enableCheckpointRollback,
    isGitRepo: isGitRepoProp, onSetComposerDraft, rowsFilter, botGroupBreakIds, botResultSeed, firstSeen,
    enableFind = false, skills,
    botName,
    locale,
    onResumeComputerUse,
    composerArea = null, scrollToEndDock = null, threadMachineProviders = null, replyCaptions, panelThreadId,
  } = props;
  const webT = useWebT();
  const webLocale = useWebLocale();
  const listRef = useRef<LegendListRef | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const scrollToEndButtonRef = useRef<HTMLButtonElement | null>(null);
  const composerFormRef = useRef<HTMLFormElement | null>(null);
  const composerHandleRef = useThreadComposerHandleRef(threadId);
  const mainComposer = useMainComposer(threadId);
  const attachComposerReplyTarget = useComposerReplyTarget(composerFormRef, composerHandleRef);
  // Whether a composer handle is mounted is read on every render, as before this component compiled.
  // The handle ref is built from this subscribed composer, so whether one is active follows the same store.
  const hasActiveComposer = mainComposer !== null;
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

  const handleCiteAssistantText = (citation: AssistantCitation): boolean =>
    composerHandleRef.current?.replyToResponse(quoteMessage({ markdown: citation.text, selected: citation.text, ...quotedRow(entries, citation.messageId, threadId), authorKind: "agent" })) ?? false;

  // Close the fork popover and rollback dialog when switching threads (in the render that sees
  // the new thread, so the old thread's popover never paints over it).
  const [menusThreadId, setMenusThreadId] = useState(threadId);
  if (menusThreadId !== threadId) {
    setMenusThreadId(threadId);
    setForkMenu(null);
    setRollbackDialog(null);
  }

  // The expanded inspector & workspace file actions read/write through this host (get_turn_item, workspace_write_file).
  // Optional: a timeline rendered without a host (browser tests) has none, and its inspector says not connected.
  const client = useOptionalHostClient();
  const providers = useProviderEntries();
  const hostChildCards = useChildCardsForThread(client, threadId, providers, threadMachineProviders);
  const childCards = childCardsProp ?? hostChildCards;
  useLayoutEffect(() => {
    const uninstallHost = client ? installTimelineHost(client) : undefined;
    const uninstallScope = installTimelineThreadScope(threadId, cwd ?? null);
    return () => {
      uninstallScope();
      uninstallHost?.();
    };
  }, [client, threadId, cwd]);

  const card = useSyncExternalStore(
    client ? cardsSubscribeOf(client) : NO_SUBSCRIBE,
    client ? () => findThreadCard(client.getSnapshot().state.cards, threadId) : READ_NULL_CARD,
    READ_NULL_CARD,
  );
  const inherited = useInheritedHistory(client, threadId);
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

  const isRemoteThread = threadKeyParts(threadId) !== null || card?.machine != null;
  // All of its lines are here, and no host can search it.
  const isCloudSession = cloudRefOfRow(threadId) !== null;
  const remotePanelsSupported = useSyncExternalStore(
    isRemoteThread ? remotePanelsSubscriber(client) : NO_SUBSCRIBE,
    isRemoteThread && client ? () => client.hasRemotePanelsCapability() : READ_FALSE,
    READ_FALSE,
  );
  const canWriteWorkspace = !isRemoteThread || (remotePanelsSupported && card?.machine != null);
  const remoteCheckpoints = useRemoteCheckpointControls(client, isRemoteThread, card?.machine != null);
  // v1 ChatView.tsx:3481 / useChatTerminalActions.ts:308-315: run fenced shell blocks in a drawer terminal.
  const canRunShell = onRunShellCommand !== undefined || (client !== null && Boolean(cwd) && !stopped);
  const runShellCommand = (command: string) => {
      if (onRunShellCommand) return onRunShellCommand(command);
      if (pasteCodeBlockBesideChat(threadId, command) !== "no_terminal") return; // MUX-3: a shown terminal takes a paste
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
          toastManager.add({ type: "error", title: webT("timeline.toast.runCommandFailed"), description: error });
        }
      });
  };

  // Lines project once per new line, decoding only the items it changed (DecodeCache, kept across mounts by decodeCacheRegistry.ts).
  const decodeCache = timelineDecodeCache(client, threadId);
  const [projection] = useState(createTimelineProjection);
  const projectedLines = projection.lines(webLocale, threadId, lines, childCards, decodeCache, variant === "bot" || card?.kind === "bot", botResultSeed);
  // Caches keyed on their arguments: React Compiler may cache these calls on the same arguments.
  const screenCellImages = cachedScreenCellImagesByToolItem(lines);
  const toolRowDecorations = cachedToolRowDecorations(lines, running);
  let latestEscStopAttachmentId: string | null = null;
  for (const [attachmentId, entry] of projectedLines.computerUseHistoryByAttachmentId) {
    if (entry.kind === "esc_stop") {
      latestEscStopAttachmentId = attachmentId;
    }
  }
  const stableResumeComputerUse = useStableCallback(handleResumeComputerUse);
  const canResumeEscStopGlobal = onResumeComputerUse !== undefined || (client !== null && connected && computerUseStopped);
  const [cachedOutboxById] = useState(() =>
    cacheLast((entries: ReadonlyArray<PendingTimelineMessage> | undefined) => {
      const map = new Map<string, PendingOutboxMeta>();
      if (entries) {
        for (const entry of entries) {
          if (entry.outbox) map.set(resolvePendingMessageId(entry), entry.outbox);
        }
      }
      return map;
    }),
  );
  const [cachedOutboxRowsFilter] = useState(() =>
    cacheLast((base: ((rows: MessagesTimelineRow[]) => MessagesTimelineRow[]) | undefined, map: ReadonlyMap<string, PendingOutboxMeta>) =>
      map.size > 0
        ? (rows: MessagesTimelineRow[]) => insertOutboxStatusRows(base ? base(rows) : rows, map)
        : base,
    ),
  );
  const [cachedRenderHtmlRow] = useState(() =>
    cacheLast(
      (
        cuaById: ReadonlyMap<string, ComputerUseHistoryEntry>,
        outbox: ReadonlyMap<string, PendingOutboxMeta>,
        captions: ReadonlyMap<string, ReactNode> | undefined,
        latestEscId: string | null,
        botDisplayName: string | null,
        cuaLocale: CuaLocale | undefined,
        canResume: boolean,
        resuming: boolean,
        onResume: () => void,
      ) =>
        cuaById.size > 0 || outbox.size > 0 || (captions?.size ?? 0) > 0
          ? (row: Extract<MessagesTimelineRow, { kind: "html-render" }>) => {
              const caption = replyCaptionFor(row.htmlRender.attachmentId, captions);
              if (caption !== undefined) return caption;
              if (row.htmlRender.attachmentId.startsWith(OUTBOX_STATUS_PREFIX)) {
                const outboxId = row.htmlRender.attachmentId.slice(OUTBOX_STATUS_PREFIX.length);
                const meta = outbox.get(outboxId);
                return meta ? <OutboxBubbleStatus id={outboxId} meta={meta} locale={cuaLocale} /> : null;
              }
              const cuaEntry = cuaById.get(row.htmlRender.attachmentId);
              if (cuaEntry) {
                const canResumeEscStop =
                  cuaEntry.kind === "esc_stop" &&
                  row.htmlRender.attachmentId === latestEscId &&
                  canResume;
                return renderComputerUseHistoryEntry(cuaEntry, {
                  botName: botDisplayName,
                  ...(cuaLocale !== undefined ? { locale: cuaLocale } : {}),
                  ...(canResumeEscStop ? { onResume, resuming } : {}),
                });
              }
              return <DefaultHtmlRenderRow row={row} />;
            }
          : undefined,
    ),
  );
  const outboxById = cachedOutboxById(pending);
  const surfaceRowsFilter = withReplyCaptionRows(cachedOutboxRowsFilter(rowsFilter, outboxById), replyCaptions);
  const effectiveRowsFilter = variant === "bot" ? botChatRhythmFilter(surfaceRowsFilter, botGroupBreakIds) : surfaceRowsFilter; // bot chat gaps and groups (botChatRhythm.ts)
  const renderCuaOrHtmlRow = cachedRenderHtmlRow(
    projectedLines.computerUseHistoryByAttachmentId,
    outboxById,
    replyCaptions,
    latestEscStopAttachmentId,
    botName ?? null,
    locale,
    canResumeEscStopGlobal,
    resumingComputerUse,
    stableResumeComputerUse,
  );
  const childProjected = projection.live(projectedLines, threadId, streaming, streamKinds, running);
  const [historyProjection] = useState(createForkHistoryProjection);
  const { childProjection, composed, projected, historyScreenCellImages, historyToolDecorations } = useRenderPhase(() => {
    const inheritedProjection = historyProjection.inheritedProjection(inherited?.segments, card?.forkedFrom != null);
    const childProjection = historyProjection.childProjection(inheritedProjection !== null, threadId, lines, childProjected, streaming, running);
    const composed = historyProjection.combine(inheritedProjection, childProjection);
    const decorationKeys = composed?.decorationKeys ?? null;
    return {
      childProjection,
      composed,
      projected: historyProjection.project(childProjected, composed, threadId),
      historyScreenCellImages: historyProjection.images(decorationKeys, inherited, screenCellImages, threadId, lines),
      historyToolDecorations: historyProjection.decorations(decorationKeys, inherited, toolRowDecorations, threadId),
    };
  });
  useHistoryAddresses(client, threadId, composed);
  // Installed skills a message names draw as chips (GOAT 1 ChatView gave MessagesTimeline its skills; messageSkills.ts).
  const messageSkills = useThreadMessageSkills({ threadId, cwd: cwd ?? null, enabled: itemsMayNameSkills(projected.visibleTurnItems) });
  const setupRefusal = (() => {
    for (let i = lines.length - 1; i >= 0; i--) {
      const line = lines[i];
      if (line?.type !== "item.completed" || !isKnownTurnItem(line.item) || line.item.type !== "workspace_preparation") continue;
      const runId = line.item.runId ?? line.runId;
      const details = line.item.setupScriptApproval, kind = line.item.reason;
      const projectedRunId = runId && composed ? qualifyHistoryId(threadId, runId) : runId;
      if ((kind !== "setup_script" && kind !== "worktree_hook") || !runId || !projectedRunId || !projected.retryablePreparationRunIds.has(projectedRunId) || !details || onSkipSetup === undefined) return null;
      if (typeof details.name !== "string" || typeof details.command !== "string" || typeof details.digest !== "string") return null;
      return setupRefusalActions({ ...details, kind: kind === "worktree_hook" ? "worktree_hook" : "setup_script" }, runId, projectedRunId, { approve: onApproveSetup, skip: onSkipSetup, cancel: onCancelSetup }, setupWorkspace);
    }
    return null;
  })();
  // Logs each undecodable item once; new items only arrive with a new projection.
  reportUndecodableItems(threadId, projected.undecodable);
  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(card?.machine && threadKeyParts(threadId) === null ? machineThreadKey(threadId, card.machine) : threadId)); // A remote bot's panel, file links and Finder actions use its machine-keyed id.
  const threadKey = scopedThreadKey(threadRef);
  const cloudRun = linkedCloudCard(useCloudThreadLink(threadId));
  const mountedPanelId = use(PanelThreadContext);
  const panelRawId = panelThreadId ?? mountedPanelId ?? (card?.sideChatOf ? (card.machine ? machineThreadKey(card.sideChatOf, card.machine) : card.sideChatOf) : null);
  const panelThreadRef = panelRawId ? scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(card?.machine && threadKeyParts(panelRawId) === null ? machineThreadKey(panelRawId, card.machine) : panelRawId)) : threadRef;
  const panelThreadKey = scopedThreadKey(panelThreadRef);

  // A context value: the same map while text streams, so the rows that read it do not render on every delta.
  const projectedItemsById = projection.itemsById(projectedLines.visibleTurnItems);

  const cardRun = stopped ? null : cardActiveRun(card, lines);
  // Background work an ended turn left running parks it at idle: banner only, no Working/Thinking row (GOAT 1
  // shellRuntime parkAtIdle, models.ts:252-266; ChatView.tsx:1458-1464 isWorking from that phase @ 916b5ccc1b2).
  const isWorking = !stopped && (projected.activeRunId !== null || starting || cardRun !== null);
  const completedRunCount = projectedLines.runs.filter((run) => run.finishedAt !== null).length;
  // Checkpoint rollback store & host turn discovery (git repos; a remote thread's when this host forwards it).
  const rollbackEpoch = useCheckpointRollbackStore((state) => state.diffEpochByThread[threadId] ?? 0);
  const isRevertingCheckpoint = useCheckpointRollbackStore((state) => state.revertingByThread[threadId] === true);
  const undoState = useCheckpointRollbackStore((state) => state.undoByThread[threadId] ?? null);
  const currentUndoMarker = currentThreadUndoMarker(card);
  const visibleUndoState =
    !isWorking && isUndoStateValidForThread(undoState, currentUndoMarker, completedRunCount)
      ? undoState
      : null;

  // A thread with no card here is not one this host can read checkpoints for (no list, so no load banner).
  const cardAllowsRollback = card !== null && card.kind !== "bot" && card.kind !== "worker" && !card.sideChatOf && !card.fenced;
  const rollbackSurfaceEligible =
    (enableCheckpointRollback ?? (variant === "thread" && !stopped && Boolean(cwd))) &&
    cardAllowsRollback && remoteCheckpoints.rollback &&
    client !== null;

  const hostCheckpoints = useThreadCheckpoints({
    client,
    threadId,
    cwd,
    enabled: rollbackSurfaceEligible && connected && isGitRepoProp !== false,
    completedRunCount,
    rollbackEpoch,
    isGitRepoHint: isGitRepoProp, running: isWorking,
  });

  const effectiveIsGitRepo = isGitRepoProp === false ? false : hostCheckpoints.isGitRepo;
  const checkpointLoadError = rollbackSurfaceEligible && isGitRepoProp !== false ? hostCheckpoints.error : null;
  const checkpointBanner = checkpointLoadError !== null ? checkpointLoadErrorBanner(checkpointLoadError, isWorking, tr) : null;
  const visibleCheckpointLoadError = checkpointBanner !== null ? checkpointLoadError : null;
  const { pending: checkpointPending, retry: retryCheckpoints } = useCheckpointPending(threadId, rollbackSurfaceEligible && isGitRepoProp !== false, hostCheckpoints.loaded, visibleCheckpointLoadError);
  const supportsConversationRollback =
    rollbackSurfaceEligible && effectiveIsGitRepo && checkpointLoadError === null;
  const isConfirmedNonGit =
    rollbackSurfaceEligible &&
    !effectiveIsGitRepo &&
    (isGitRepoProp === false || (hostCheckpoints.loaded && checkpointLoadError === null));

  // Wire turn diff summaries (aligned strictly with authoritative host turn numbers) and click-to-open Diff surface.
  const turnDiffSummaries = deriveTurnDiffSummaries(projectedLines.visibleTurnItems, projectedLines.runs, cwd, hostCheckpoints.turns);
  const timelineTurnDiffSummaries = qualifyForkDiffSummaries(toTimelineTurnDiffSummaries(turnDiffSummaries), composed, childProjection, threadId);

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

  const childRuns = childProjected.runs;
  // Tool completions replace the run projection. Keep the shared row action stable and
  // resolve its destination against the latest committed fork history on click.
  const openAttachment = useStableCallback((file: ChatFileAttachment) => openPanelTab(panelThreadRef, (store) => store.openAttachment(panelThreadRef, file, threadRef.threadId)));
  const showDiffTab = (turn: { readonly runId: RunId; readonly filePath?: string | undefined } | null) => openDiffTab(panelThreadRef, panelThreadKey === threadKey ? undefined : threadRef.threadId, turn);
  const openTurnDiff: OpenTurnDiff = useStableCallback((runId, filePath, sourceItem) => {
    const address = composed?.runs.get(runId);
    if (composed && (address ? address.sourceThreadId !== threadId : !childRuns.some((run) => run.runId === runId))) return;
    const hostRunId = address ? RunId.make(address.originalRunId) : runId;
    if (onOpenTurnDiffProp) {
      onOpenTurnDiffProp(hostRunId, filePath);
      return;
    }
    // The run is this thread's, so its Changes tab reads this thread even in another thread's panel (a Side Chat's).
    useChangesScopeStore.getState().setThreadScope(threadKey, false);
    if (sourceItem) {
      useDiffPanelStore.getState().selectToolCall(threadRef, sourceItem, filePath);
    } else {
      useDiffPanelStore.getState().selectTurn(threadRef, hostRunId, filePath);
    }
    // Another window does not know which edit was picked, so there the turn's diff opens at that file.
    showDiffTab({ runId: hostRunId, filePath });
    onShowTurnDiff?.();
  });
  const effectiveOpenTurnDiff = onOpenTurnDiffProp !== undefined || ((variant === "thread" || onShowTurnDiff !== undefined) && Boolean(cwd))
    ? openTurnDiff
    : undefined;

  const isThreadFindActive = useThreadFindStore((state) => enableFind && state.threadKey === threadKey);
  const {
    liveFollowEnabled,
    isAtEnd,
    showScrollToEnd,
    attachTimelineViewport,
    handleIsAtEndChange,
    handleToolOutputCollapsedAtEnd,
    scrollToEnd: handleScrollToEnd,
    isPostSendGuarded,
  } = useTimelineFollow({ threadKey, listRef, pending, suspended: isThreadFindActive });
  useOlderLinesReader(client, threadId, threadKey);
  const scrollToEndVisible = showScrollToEnd && contentOverflows && !isThreadFindActive;
  // The bottom fade (lift-entry.css) hints at more conversation below; at the end, or while live follow pins the end,
  // it would only fade the last message (#6317).
  const moreBelow = contentOverflows && !isAtEnd && !liveFollowEnabled;
  const scrollToEndPlacement = useScrollToEndClearance({
    composerArea,
    visible: scrollToEndVisible,
    buttonRef: scrollToEndButtonRef,
    fallbackBottom: variant === "bot" ? SCROLL_TO_END_GAP_PX : 12,
  });

  // Turn Fork (`onForkFromRun`): worktree fork needs a git repo (on the thread's machine when this host forwards it).
  const canForkIntoWorktree =
    remoteCheckpoints.worktreeFork &&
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
        title: webT("sidebar.toast.forkFailed"),
        description: webT("sidebar.toast.notConnected"),
      });
      return;
    }
    // A thread on another machine forks there: its raw ids (its own or an inherited parent's) take its machine key.
    const forkSource = card?.machine && threadKeyParts(sourceThreadId) === null ? machineThreadKey(sourceThreadId, card.machine) : sourceThreadId;
    await forkFromTimeline(forkInFlightRef, setForking, () => forkOperation({ client, threadId: forkSource, runId, ...(worktree ? { worktree } : {}), open: onOpenThread,
      onCreated: (forkedId) => {
        setForkMenu(null);
        if (initialDraft !== undefined) setComposerDraftText(composerDraftKeyForThread(forkedId), initialDraft);
      },
    }));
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
  // A new handler per render, as before (React Compiler flags the fork guard ref it reaches).
  const effectiveOnForkFromRun = useRenderPhase(() => forkHandler ? (input: { readonly sourceThreadId: ThreadId; readonly runId: RunId; readonly anchor?: { readonly x: number; readonly y: number } }) => resolveForkRun(composed, input, forkHandler) : undefined);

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

  // Fork on a user message: fork at the run before it with its prompt as the new thread's draft (TurnForkMenu offers a
  // new worktree where one is possible).
  const messageFork = useMessageForkContext({
    enabled: defaultForkEnabled,
    items: projected.visibleTurnItems,
    busy: forking,
    onFork: (target, anchor) => {
      const address = composed ? composed.runs.get(target.runId) : { sourceThreadId: threadId, originalRunId: target.runId };
      if (!address) return;
      if (canForkIntoWorktree) {
        setForkMenu({ sourceThreadId: address.sourceThreadId, runId: address.originalRunId, anchor, inWorktree, initialDraft: target.draft });
        return;
      }
      void executeFork(address.sourceThreadId, address.originalRunId, undefined, target.draft);
    },
  });

  // "Restore files only" in the inline editor with no previewed plan: the rollback dialog checks external edits and asks.
  const confirmRestoreFiles = (turn: number) => {
    if (!supportsConversationRollback || isWorking || isRevertingCheckpoint) return;
    const hostTurn = hostCheckpoints.turns.find((t) => t.turn === turn);
    setRollbackDialog({ threadId, turn, runId: hostTurn?.runId ?? null, source: "user-message", filesSummary: hostTurn?.files ?? null, restoreSafety: hostCheckpoints.restoreSafety });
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
        title: webT("rollback.error.revertTitle"),
        description: webT("timeline.toast.checkpointTurnUnknown"),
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

  const handleConfirmRollbackRestore = (planHash?: string): Promise<{ readonly stale?: boolean } | void> | void => {
    if (!rollbackDialog || rollbackDialog.threadId !== threadId || !client) return;
    const req = rollbackDialog;
    const applied = () => {
      setRollbackDialog(null);
      if (req.source === "user-message" && req.messageText !== undefined) applyMessageToComposer(req.messageText);
    };
    // Part 2-02 §3.1: the dialog previewed this plan with checkpoint_restore; apply exactly that plan.
    if (planHash !== undefined) {
      return applyCheckpointPlan({ client, threadId: req.threadId, turn: req.turn, planHash, completedRunCount }).then((outcome) => (outcome.ok ? applied() : { stale: outcome.stale }));
    }
    void executeCheckpointRollback({ client, threadId: req.threadId, turn: req.turn, restoreFiles: true, isWorking, completedRunCount }).then((outcome) => {
      if (outcome.ok) applied();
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
    showDiffTab(null);
  };

  const handleUndoRollback = () => {
    if (!client) return;
    // Part 2-02 §3.2: a checkpoint_restore record undoes (and redoes) through checkpoint_redo.
    if (visibleUndoState?.redoId) void redoCheckpointRestore({ client, threadId, undo: visibleUndoState });
    else void executeCheckpointRollback({ client, threadId, restoreFiles: true, undo: true, isWorking });
  };

  // v1 shows a message the server has not confirmed as an optimistic user message (session-logic optimisticMessages).
  const optimisticMessages = projection.optimisticMessages(pending);
  const derivedEntries = useIncrementalTimelineEntries(threadKey, { visibleTurnItems: projected.visibleTurnItems, optimisticMessages });
  // A steer sits below what showed before it and above what showed after it (steerOrder.ts), in a fork's ids too.
  const inheritedSegments = inherited?.segments;
  const steerFacts = projection.steerFacts(threadId, lines, projectedLines.itemOwners, projectedLines.activeRunId, running, firstSeen, composed ? inheritedSegments : null);
  const entries = projection.steerOrdered(derivedEntries, steerFacts, projected.activeRunId);
  const latestRun = latestRunOf(projected.runs);
  const inheritedCursorKey = inherited?.nextCursor
    ? `${inherited.nextCursor.segment}:${inherited.nextCursor.through}`
    : inherited?.status ?? "";
  const historyProgressKey = `${lines[0]?.seq ?? "none"}:${history?.hasOlder ? 1 : 0}:${inheritedCursorKey}`;
  const historyControls: MessagesTimelineHistoryControls | undefined = history
    ? { hasMoreHistory: history.hasOlder, loading: history.loading, error: history.error ?? null, progressKey: history.progressKey ?? historyProgressKey, onLoadEarlier: () => { if (!isPostSendGuarded()) history.onLoadOlder(); } }
    : undefined;
  const undecodable = projected.undecodable.length;

  const statusLine = useThreadStatusLineNode({ card, client, onUnsnooze, onUnsettle });
  const timelineRuns = runsProp ?? deriveHandoffTimelineRuns(projected.runs, lines, card?.engine);
  const branchCtrl = useTimelineBranchController({
    client, threadId, isRemoteThread, remoteMachineKnown: card?.machine != null && card.kind !== "bot", stopped: stopped || isCloudSession, isWorking, isRevertingCheckpoint, composedRuns: composed?.runs ?? null, branches: projectedLines.branches, runs: projectedLines.runs,
    readyHostTurns, supportsConversationRollback, threadStartCheckpointAvailable, completedRunCount, isLoadedInput: (id) => lines.some((line) => line.type === "input.accepted" && line.inputId === id), onConfirmRestoreFiles: confirmRestoreFiles,
  });

  return (
    // P3-R / Wave 2C / G25-5 / Wave B-2: rows that load a thread's kept files, workspace assets, item support, or conversation:// links read context here.
    <PanelThreadContext value={panelThreadRef.threadId}><TimelineThreadContext.Provider value={threadId}><TimelineBranchContext.Provider value={branchCtrl.contextValue}><TurnMemoryHiddenContext value={variant === "bot"}>
      <TimelineWorkspaceContext.Provider value={cwd ?? null}>
        <TimelineCheckpointPendingContext.Provider value={checkpointPending}>
        <TimelineIsGitRepoContext.Provider value={isGitRepoProp === false ? false : hostCheckpoints.loaded && !checkpointLoadError ? hostCheckpoints.isGitRepo : null}>
        <TimelineMessageForkContext.Provider value={messageFork}>
        <TimelineProjectedItemsContext.Provider value={projectedItemsById}>
        <SetupRefusalContext.Provider value={setupRefusal}>
        <ScreenCellImagesContext value={historyScreenCellImages}>
        <ToolRowDecorationsContext value={historyToolDecorations}>
        <ComposerHandleContext.Provider value={composerHandleRef}>
        <div
          ref={rootRef}
          data-goat2-timeline-root=""
          data-bot-calm-timeline={variant === "bot" ? "" : undefined}
          data-timeline-more-below={moreBelow ? "" : undefined}
          className={variant === "bot" ? "goat-bot-prose relative flex min-h-0 min-w-0 flex-1 flex-col" : "relative flex min-h-0 min-w-0 flex-1 flex-col"}
        >
          <LazyThreadFind enabled={enableFind} threadKey={threadKey} historyThreadId={isRemoteThread || isCloudSession ? null : threadId} items={findableItems(projected.visibleTurnItems, rowsFilter)} cwd={cwd} skills={skills ?? messageSkills} {...threadFindHistory(history, foldedTurns, foldPages)} onLoadOlderBatch={client ? () => client.readOlder(threadId, 500) : undefined} onExpandFoldedTurn={client ? (runId) => client.expandFoldedTurn(threadId, runId) : undefined} onFindInThread={client && !isCloudSession ? (q, signal) => client.findInThread(threadId, q, { includeInherited: true, signal }) : null} foldedTurns={foldedTurns} oldestLoadedSeq={lines[0]?.seq} inheritedCursorKey={inheritedCursorKey} composedThreadId={composed ? threadId : undefined} connected={connected}>
          {inherited?.status === "incomplete" ? <div style={CHAT_LANE_PADDING}><div role="status" className="chat-content-lane pt-1 text-sm text-muted-foreground">{webT("timeline.inheritedHistoryIncomplete")}</div></div> : null}
          {!parentThreadLink && forkedFromLink ? (
            <div style={CHAT_LANE_PADDING}><div data-forked-from-divider="" className="chat-content-lane pt-1 sm:pt-2">
              <TimelineSystemDivider
                label={webT("timeline.forkedFrom")} detail={forkedFromLink.title}
                icon={GitForkIcon}
                actionLabel={webT("timeline.openParentThread")}
                onAction={() => onOpenThread(forkedFromLink.threadId)}
              />
            </div></div>
          ) : null}
          <TurnThreadContextNode value={threadKeyParts(threadId)?.nodeId ?? card?.machine?.nodeId ?? null}><WebWorkShimmerArbiterProvider><MessagesTimeline
            isWorking={isWorking}
            activeTurnInProgress={isWorking}
            activeTurnStartedAt={stopped ? null : (projected.activeRunStartedAt ?? cardRun?.startedAt ?? null)}
            isCompacting={isCompacting}
            awaitingUser={awaitingUser}
            awaitingRequestId={awaitingRequestId}
            listRef={listRef}
            timelineEntries={entries}
            cloudRun={cloudRun}
            latestRun={latestRun}
            runningRunId={stopped || projected.activeRunId === null ? null : RunId.make(projected.activeRunId)}
            turnDiffSummaries={timelineTurnDiffSummaries}
            runs={timelineRuns}
            {...(projected.retryablePreparationRunIds.size > 0
              ? { retryableWorkspacePreparationRunIds: projected.retryablePreparationRunIds as ReadonlySet<RunId> }
              : {})}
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
            panelThreadKey={panelThreadKey}
            onOpenThread={onOpenThread}
            onRollbackCheckpoint={handleRollbackCheckpoint}
            supportsConversationRollback={supportsConversationRollback}
            threadStartCheckpointAvailable={threadStartCheckpointAvailable}
            availableRevertTurnCounts={availableRevertTurnCounts}
            // The user message rows edit, restore and fork through TimelineBranchContext and TimelineMessageForkContext.
            onRevertToTurnCount={noop}
            isRevertingCheckpoint={isRevertingCheckpoint}
            onImageExpand={setExpandedImage}
            onFileOpen={openAttachment}
            activeThreadEnvironmentId={GOAT2_ENVIRONMENT_ID}
            markdownCwd={!isRemoteThread || card?.machine != null ? cwd : undefined}
            skills={messageSkills}
            resolvedTheme={resolvedTheme}
            timestampFormat={timestampFormat}
            workspaceRoot={canWriteWorkspace ? cwd : undefined}
            anchorMessageId={null}
            onAnchorReady={noop}
            onAnchorSizeChanged={noop}
            contentInsetEndAdjustment={0}
            emptyPlaceholderInset={0}
            hideEmptyPlaceholder
            alignItemsAtEnd={variant === "bot"}
            liveFollowEnabled={liveFollowEnabled}
            isPostSendGuarded={isPostSendGuarded}
            onViewportAttach={attachTimelineViewport}
            onIsAtEndChange={handleIsAtEndChange}
            onToolOutputCollapsedAtEnd={handleToolOutputCollapsedAtEnd}
            onContentOverflowChange={setContentOverflows}
            historyControls={historyControls}
            hostFoldedTurns={hostFoldedTurnsByRunId(foldedTurns, foldPages, lines, projectedLines.branches.hasBranches ? projectedLines.branches.activeRunIds : undefined)} openRequestIds={projected.openRequestIds} answeredRequestIds={projected.answeredRequestIds} {...(onExpandFoldedTurn ? { onExpandHostFoldedTurn: onExpandFoldedTurn } : {})}
            {...(renderCuaOrHtmlRow ? { renderHtmlRender: renderCuaOrHtmlRow } : {})}
            {...(effectiveRowsFilter ? { rowsFilter: effectiveRowsFilter } : {})}
            footer={
              footer || statusLine || undecodable > 0 || visibleUndoState !== null || checkpointBanner !== null || (branchCtrl.enabled && projectedLines.branches.rejoinRunId !== null) ? (
                <>
                  {branchCtrl.enabled && projectedLines.branches.rejoinRunId !== null ? <RewoundBranchBanner rejoinRunId={projectedLines.branches.rejoinRunId} disabled={isWorking || branchCtrl.busy} onReturn={branchCtrl.switchBranch} /> : null}
                  {checkpointBanner !== null ? <div data-checkpoint-load-error={checkpointBanner.reason} role="status" className="text-xs text-muted-foreground">{checkpointBanner.label} · <button type="button" className="underline" onClick={retryCheckpoints}>{tr("rollback.dialog.retry")}</button></div> : null}
                  {visibleUndoState !== null ? (
                    <div role="status" data-checkpoint-undo-banner="" className="mx-auto mb-2 flex w-full max-w-(--chat-content-max-width) items-center justify-between gap-2 rounded-lg border border-border bg-muted/40 px-3 py-1.5 text-xs text-foreground">
                      <span>{visibleUndoState.redoPhase === "undone" ? tr("rollback.strip.undone") : visibleUndoState.label ? tr("rollback.strip.restored", { target: visibleUndoState.label }) : tr("rollback.strip.restoredFallback")}</span>
                      <div className="flex shrink-0 items-center gap-2">
                        <button type="button" data-checkpoint-undo-action="" data-checkpoint-redo-phase={visibleUndoState.redoPhase} disabled={isRevertingCheckpoint || isWorking} onClick={handleUndoRollback} className="cursor-pointer rounded-md border border-border bg-background px-2 py-0.5 font-medium text-foreground hover:bg-muted/70 disabled:cursor-not-allowed disabled:opacity-50">
                          {visibleUndoState.redoPhase === "undone" ? tr(isRevertingCheckpoint ? "rollback.strip.redoing" : "rollback.strip.redo") : tr(isRevertingCheckpoint ? "rollback.strip.undoing" : "rollback.strip.undo")}
                        </button>
                        <button type="button" data-checkpoint-undo-dismiss="" onClick={() => useCheckpointRollbackStore.getState().clearUndoAvailable(threadId, { dismissed: true })} className="cursor-pointer text-muted-foreground hover:text-foreground">
                          {tr("rollback.strip.dismiss")}
                        </button>
                      </div>
                    </div>
                  ) : null}
                  {footer}
                  {statusLine}
                  {undecodable > 0 ? (
                    <div role="alert" data-v1-undecodable={undecodable} className="px-1 pb-2 text-destructive text-xs">
                      {undecodable === 1 ? webT("timeline.undecodableOne") : webT("timeline.undecodableOther", { count: undecodable })}
                    </div>
                  ) : null}
                </>
              ) : null
            }
          /></WebWorkShimmerArbiterProvider></TurnThreadContextNode>
          </LazyThreadFind>
          {scrollToEndVisible ? (() => {
            const pillHost = scrollToEndDock ?? scrollToEndPlacement.overlayHost;
            const pill = (
              <ScrollToEndButton
                docked={scrollToEndDock !== null}
                bottom={scrollToEndPlacement.bottom}
                buttonRef={scrollToEndButtonRef}
                onScrollToEnd={handleScrollToEnd}
              />
            );
            if (!pillHost) return pill;
            return createPortal(
              pillHost.closest("[data-v1]") === null ? <V1Boundary style={{ display: "contents" }}>{pill}</V1Boundary> : pill,
              pillHost,
            );
          })() : null}
          {expandedImage ? (
            <ExpandedImageDialog preview={expandedImage} onClose={() => setExpandedImage(null)} />
          ) : null}
          {forkMenu ? (
            <DeferredTurnForkMenu
              state={forkMenu}
              busy={forking}
              onForkCurrent={() => void executeFork(forkMenu.sourceThreadId, forkMenu.runId, undefined, forkMenu.initialDraft)}
              onForkNewWorktree={() =>
                void executeFork(forkMenu.sourceThreadId, forkMenu.runId, { includeUncommitted: true }, forkMenu.initialDraft)
              }
              onClose={() => { if (!forking) setForkMenu(null); }}
            />
          ) : null}
          <DeferredCheckpointRollbackDialog
            request={rollbackDialog?.threadId === threadId ? rollbackDialog : null}
            isWorking={isWorking}
            busy={isRevertingCheckpoint}
            onClose={() => setRollbackDialog(null)}
            onConfirmRestore={handleConfirmRollbackRestore}
            onCopyToComposerOnly={rollbackDialog?.source === "user-message" ? handleCopyToComposerOnly : undefined}
            onInspectDiff={effectiveOpenTurnDiff !== undefined ? handleInspectRollbackDiff : undefined}
          />
        </div>
        </ComposerHandleContext.Provider>
        </ToolRowDecorationsContext>
        </ScreenCellImagesContext>
        </SetupRefusalContext.Provider>
        </TimelineProjectedItemsContext.Provider>
        </TimelineMessageForkContext.Provider>
        </TimelineIsGitRepoContext.Provider>
        </TimelineCheckpointPendingContext.Provider>
      </TimelineWorkspaceContext.Provider>
    </TurnMemoryHiddenContext></TimelineBranchContext.Provider></TimelineThreadContext.Provider></PanelThreadContext>
  );
}, timelineBodyPropsEqual);

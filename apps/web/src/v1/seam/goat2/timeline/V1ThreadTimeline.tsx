// GOAT 2 seam (lane F, wp7; owner 2026-11-29 decision: the thread view renders from v1 components): a GOAT 2 thread
// drawn by v1's own MessagesTimeline (lifted unchanged, with its LegendList, rows, ChatMarkdown and folds). The seam
// only turns GOAT 2 log lines into v1 projected turn items (projectThread.ts), feeds them through v1's
// useIncrementalTimelineEntries (lifted unchanged; a new line rebuilds only the changed entries), and gives
// MessagesTimeline the props v1's ChatView would (v1 MessagesTimeline.browserHarness.tsx baseProps for the defaults).
// Features GOAT 2 does not have yet (checkpoints, revert, attachments, images, turn diffs, find, citations, worktree
// setup, cloud runs) get v1's "absent" values, so v1 hides their controls. Items v1 cannot decode are logged once each
// and shown as a visible line in the list footer.
import { useCallback, useLayoutEffect, useMemo, useRef, type ReactNode } from "react";
import type { LegendListRef } from "@legendapp/list/react";
import { MessageId, RunId, ThreadId, type OrchestrationV2RunStatus } from "@goat/contracts";
import type { ChatMessage } from "../../../types.ts";
import { scopedThreadKey, scopeThreadRef } from "@goat/client-runtime/environment";
import { useIncrementalTimelineEntries } from "../../../hooks/useIncrementalTimelineEntries.ts";
import { MessagesTimeline, type MessagesTimelineHistoryControls } from "../../../components/chat/MessagesTimeline.tsx";
import type { MessagesTimelineRow, TimelineLatestRun } from "../../../components/chat/MessagesTimeline.logic.ts";
import { toastManager } from "../../../components/ui/toast.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { runProjectScriptInDrawer, setProjectScriptRunError } from "../terminal/projectScriptRun.ts";
import { installTimelineHost } from "./hostItems.ts";
import { TimelineThreadContext } from "./threadContext.ts";
import { projectGoat2Lines, withStreaming, type Goat2RunSummary, type Goat2ThreadInput } from "./projectThread.ts";

export interface V1ThreadTimelineProps extends Goat2ThreadInput {
  readonly onOpenThread: (threadId: string) => void;
  /** Rows after the last entry (GOAT 2's outbox: messages not yet confirmed by the host). */
  readonly footer?: ReactNode;
  /** Older log pages the host can still send (v1 TimelineHistoryControl). */
  readonly history?: { readonly hasOlder: boolean; readonly loading: boolean; readonly onLoadOlder: () => void } | undefined;
  /** The thread's working directory, for markdown file links. */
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
}

const RUN_STATUS: Record<string, OrchestrationV2RunStatus> = {
  completed: "completed",
  failed: "failed",
  interrupted: "interrupted",
  // The host lost track of the run (e.g. across a restart): v1 shows that as an interruption.
  unknown: "interrupted",
};

function latestRunOf(runs: ReadonlyArray<Goat2RunSummary>): TimelineLatestRun | null {
  const run = runs.at(-1);
  if (!run) return null;
  return {
    runId: RunId.make(run.runId),
    status: run.finishedAt === null ? "running" : (RUN_STATUS[run.outcome ?? "unknown"] ?? "interrupted"),
    startedAt: run.startedAt,
    completedAt: run.finishedAt,
  };
}

const noop = () => {};
const NO_OPTIMISTIC_MESSAGES: ReadonlyArray<ChatMessage> = [];
const reportedUndecodable = new Set<string>();

export function V1ThreadTimeline(props: V1ThreadTimelineProps) {
  const { threadId, lines, streaming, streamKinds, running, onOpenThread, footer, history, cwd, awaitingUser = null, pending, starting = false, stopped = false, onRetryWorkspacePreparation, onRunShellCommand, rowsFilter } = props;
  const listRef = useRef<LegendListRef | null>(null);
  // The expanded inspector reads items through this host (get_turn_item, P3-R 2b).
  // Optional: a timeline rendered without a host (browser tests) has none, and its inspector says not connected.
  const client = useOptionalHostClient();
  useLayoutEffect(() => (client ? installTimelineHost(client) : undefined), [client]);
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
  const projectedLines = useMemo(() => projectGoat2Lines(threadId, lines), [threadId, lines]);
  const projected = useMemo(
    () => withStreaming(projectedLines, { threadId, streaming, ...(streamKinds ? { streamKinds } : {}), ...(running ? { running } : {}) }),
    [projectedLines, threadId, streaming, streamKinds, running],
  );
  for (const bad of projected.undecodable) {
    const key = `${threadId}:${bad.itemId}`;
    if (reportedUndecodable.has(key)) continue;
    reportedUndecodable.add(key);
    console.error("v1 timeline: an item v1 cannot decode", bad);
  }
  const threadRef = useMemo(() => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)), [threadId]);
  const threadKey = scopedThreadKey(threadRef);
  // v1 shows a message the server has not confirmed as an optimistic user message (session-logic optimisticMessages).
  const optimisticMessages = useMemo<ReadonlyArray<ChatMessage>>(
    () =>
      pending && pending.length > 0
        ? pending.map((m) => ({ id: MessageId.make(m.id), role: "user", text: m.text, runId: null, streaming: false, createdAt: m.createdAt, updatedAt: m.createdAt }))
        : NO_OPTIMISTIC_MESSAGES,
    [pending],
  );
  const entries = useIncrementalTimelineEntries(threadKey, {
    visibleTurnItems: projected.visibleTurnItems,
    optimisticMessages,
  });
  const latestRun = latestRunOf(projected.runs);
  const isWorking = !stopped && (projected.activeRunId !== null || starting);
  const historyControls: MessagesTimelineHistoryControls | undefined = history
    ? { hasMoreHistory: history.hasOlder, loading: history.loading, error: null, onLoadEarlier: () => history.onLoadOlder() }
    : undefined;
  const undecodable = projected.undecodable.length;
  return (
    // P3-R: rows that load a thread's kept files (html-render pages) mint their URLs for this thread.
    <TimelineThreadContext.Provider value={threadId}>
    <MessagesTimeline
      isWorking={isWorking}
      activeTurnInProgress={isWorking}
      activeTurnStartedAt={stopped ? null : projected.activeRunStartedAt}
      awaitingUser={awaitingUser}
      listRef={listRef}
      timelineEntries={entries}
      latestRun={latestRun}
      runningRunId={stopped || projected.activeRunId === null ? null : RunId.make(projected.activeRunId)}
      turnDiffSummaries={[]}
      runs={[]}
      retryableWorkspacePreparationRunIds={projected.retryablePreparationRunIds as ReadonlySet<RunId>}
      {...(onRetryWorkspacePreparation ? { onRetryWorkspacePreparation: (runId: RunId) => onRetryWorkspacePreparation(runId) } : {})}
      {...(canRunShell ? { onRunShellCommand: runShellCommand } : {})}
      routeThreadKey={threadKey}
      onOpenThread={(id) => onOpenThread(id)}
      onRollbackCheckpoint={noop}
      supportsConversationRollback={false}
      onRevertToTurnCount={noop}
      isRevertingCheckpoint={false}
      onImageExpand={noop}
      activeThreadEnvironmentId={GOAT2_ENVIRONMENT_ID}
      markdownCwd={cwd}
      resolvedTheme="light"
      timestampFormat="locale"
      workspaceRoot={cwd}
      anchorMessageId={null}
      onAnchorReady={noop}
      onAnchorSizeChanged={noop}
      contentInsetEndAdjustment={0}
      emptyPlaceholderInset={0}
      hideEmptyPlaceholder
      liveFollowEnabled
      onIsAtEndChange={noop}
      historyControls={historyControls}
      {...(rowsFilter ? { rowsFilter } : {})}
      footer={
        footer || undecodable > 0 ? (
          <>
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
    </TimelineThreadContext.Provider>
  );
}

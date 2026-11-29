// GOAT 2 seam (lane F, devlog 070 wp6): a GOAT 2 thread drawn with v1's own timeline. GOAT 2 log lines become v1 turn
// items (projectThread.ts); v1's session-logic and MessagesTimeline.logic turn them into rows; the lifted row
// components (WorkLogBlock, WorkGroupSection, WorkingTimelineRow, ThinkingTimelineRow, LiveWorkEntryTimelineRow,
// WorkGroupToggleTimelineRow, TurnFoldLabel) draw them inside v1's row contexts.
//
// Until v1 MessagesTimeline.tsx is lifted (wp7), this file carries its row switch for the work-log rows
// (TimelineRowContent and TurnFoldTimelineRow, copied from v1 MessagesTimeline.tsx @916b5cc with the same markup and
// classes; the deferred-work skeleton is left out because GOAT 2 replays every item), plus ProposedPlanTimelineRow
// from v1 TimelineAssistantRows.tsx (drawing the lifted ProposedPlanCard) and the lifted ContextCompactionTimelineRow,
// since GOAT 2 engines emit proposed_plan and compaction items. Message rows go back to GOAT 2 through renderMessage.
// Callbacks for features GOAT 2 rows never produce (checkpoints, artifacts, attachments, pull requests, worktrees,
// cloud runs) are no-ops; optional ones (diff, fork, shell, app messages) stay undefined so v1 hides their actions.
// Event rows for run ends (run_interrupt_result, error) and system notices use v1's own branches (EventTimelineRow
// below); other row kinds not drawn until wp7 (subagent / handoff / secret event rows, attempt folds, html renders,
// MCP apps, thread cards) are logged once per kind and marked in the DOM. Items v1 cannot decode are logged once each and shown as a
// visible error line at the end of the timeline.
import { use, useMemo, useRef, useState, type ReactNode } from "react";
import type { LegendListRef } from "@legendapp/list/react";
import { RunId, ThreadId, type OrchestrationV2RunStatus } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../../../session-logic.ts";
import { deriveMessagesTimelineRows, type TimelineLatestRun } from "../../../components/chat/MessagesTimeline.logic.ts";
import {
  TimelineRowActivityCtx,
  TimelineRowCtx,
  type TimelineRow,
  type TimelineRowActivityState,
  type TimelineRowSharedState,
  type WorkGroupViewState,
} from "../../../components/chat/timelineRowContext.ts";
import { WorkLogBlock } from "../../../components/chat/WorkLog.tsx";
import { TurnFoldLabel } from "../../../components/chat/TurnFoldLabel.tsx";
import {
  LiveWorkEntryTimelineRow,
  ThinkingTimelineRow,
  WorkGroupSection,
  WorkGroupToggleTimelineRow,
  WorkingTimelineRow,
} from "../../../components/chat/TimelineWorkGroupRows.tsx";
import { TimelineRowTimestamp } from "../../../components/chat/TimelineRowParts.tsx";
import { ContextCompactionTimelineRow } from "../../../components/chat/ContextCompactionTimelineRow.tsx";
import { ProposedPlanCard } from "../../../components/chat/ProposedPlanCard.tsx";
import { TimelineSystemDivider } from "../../../components/chat/TimelineSystemDivider.tsx";
import { v2EventPresentation } from "../../../components/chat/TimelineV2EventRow.logic.ts";
import { V2ItemInspector } from "../../../components/chat/V2ItemInspector.tsx";
import ChatMarkdown from "../../../components/ChatMarkdown.tsx";
import { ChevronDownIcon as EventChevronIcon, SquareIcon } from "../../../components/solar/index.tsx";
import { ChevronDownIcon, ChevronRightIcon } from "../../../components/solar/index.tsx";
import { cn } from "../../../lib/utils.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { projectGoat2Thread, type Goat2RunSummary, type Goat2ThreadInput } from "./projectThread.ts";

export interface V1TimelineMessage {
  readonly id: string;
  readonly role: "user" | "assistant" | "system";
  readonly text: string;
  readonly streaming: boolean;
  readonly createdAt: string;
}

export interface V1ThreadTimelineProps extends Goat2ThreadInput {
  readonly renderMessage: (message: V1TimelineMessage) => ReactNode;
  readonly onOpenThread: (threadId: string) => void;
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
const reportedKinds = new Set<string>();
const reportedUndecodable = new Set<string>();

export function V1ThreadTimeline(props: V1ThreadTimelineProps) {
  const { threadId, lines, streaming, streamKinds, renderMessage, onOpenThread } = props;
  const listRef = useRef<LegendListRef | null>(null);
  const [expandedRunIds, setExpandedRunIds] = useState<ReadonlySet<RunId>>(() => new Set());
  const [expandedWorkGroupIds, setExpandedWorkGroupIds] = useState<ReadonlySet<string>>(() => new Set());
  const [workGroupViewState] = useState<WorkGroupViewState>(() => ({ scrollPositions: new Map(), expandedEntries: new Set() }));
  const projected = useMemo(
    () => projectGoat2Thread({ threadId, lines, streaming, ...(streamKinds ? { streamKinds } : {}) }),
    [threadId, lines, streaming, streamKinds],
  );
  for (const bad of projected.undecodable) {
    const key = `${threadId}:${bad.itemId}`;
    if (reportedUndecodable.has(key)) continue;
    reportedUndecodable.add(key);
    console.error("v1 timeline: an item v1 cannot decode", bad);
  }
  const latestRun = latestRunOf(projected.runs);
  const isWorking = projected.activeRunId !== null;
  const rows = useMemo(() => {
    const entries = deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: projected.visibleTurnItems, optimisticMessages: [] });
    return deriveMessagesTimelineRows({
      timelineEntries: entries,
      latestRun,
      runningRunId: projected.activeRunId === null ? null : RunId.make(projected.activeRunId),
      expandedRunIds: expandedRunIds as Set<RunId>,
      expandedWorkGroupIds: expandedWorkGroupIds as Set<string>,
      isWorking,
      activeTurnStartedAt: projected.activeRunStartedAt,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
    });
  }, [projected, latestRun?.runId, latestRun?.status, isWorking, expandedRunIds, expandedWorkGroupIds]);

  const toggle = <T,>(set: (f: (s: ReadonlySet<T>) => ReadonlySet<T>) => void, id: T) =>
    set((s) => { const n = new Set(s); if (n.has(id)) n.delete(id); else n.add(id); return n; });
  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
  const shared: TimelineRowSharedState = {
    citationRequest: null,
    listRef,
    timestampFormat: "locale",
    routeThreadKey: threadId,
    threadRef,
    markdownCwd: undefined,
    resolvedTheme: "light",
    workspaceRoot: undefined,
    skills: [],
    runs: [],
    activeThreadEnvironmentId: GOAT2_ENVIRONMENT_ID,
    onRevertToTurnCount: noop, // no checkpoints in GOAT 2 (supportsConversationRollback: false)
    onUseArtifactTemplate: noop, // no artifact templates
    onSendAppMessage: undefined,
    onAppFullscreenChange: noop, // no MCP apps
    onRunShellCommand: undefined,
    findActive: false,
    onImageExpand: noop, // no GOAT 2 asset route, so no images to expand
    onOpenTurnDiff: undefined,
    renderHtmlRender: undefined,
    turnItemSource: undefined,
    onOpenThread: (id) => onOpenThread(id),
    workflowOpening: null,
    onForkFromRun: undefined,
    onRollbackCheckpoint: noop, // no checkpoints
    onToggleTurnFold: (runId) => toggle(setExpandedRunIds, runId),
    onToggleAttemptFold: noop, // GOAT 2 runs have one attempt
    onFileOpen: noop, // no attachments yet
    onFileDownload: noop,
    openPullRequest: noop, // no pull request links
    onToggleWorkGroup: (groupId) => toggle(setExpandedWorkGroupIds, groupId),
    onToggleWorkEntry: noop, // v1 keeps the scroll position here; GOAT 2's column scrolls natively
    onCancelWorktreeSetup: null,
    onRetryCloudRun: null,
    retryableWorkspacePreparationRunIds: new Set(),
    onRetryWorkspacePreparation: null,
    onWorktreeSetupWorkLocally: null,
    onOpenWorktreeSetupTerminal: null,
    workGroupViewState,
  };
  const activity: TimelineRowActivityState = {
    isWorking,
    isCompacting: false,
    isRevertingCheckpoint: false,
    activeTurnInProgress: isWorking,
    awaitingUser: false,
    isPreparingWorktree: false,
    providerStartingLabel: null,
    latestRunId: latestRun?.runId ?? null,
    liveAnswerPreview: null,
    backgroundWorktreeSetup: null,
  };
  return (
    <TimelineRowCtx value={shared}>
      <TimelineRowActivityCtx value={activity}>
        {rows.map((row) => <TimelineRowContent key={row.id} row={row} renderMessage={renderMessage} />)}
        {projected.undecodable.length > 0 ? (
          <div role="alert" data-v1-undecodable={projected.undecodable.length} className="px-1 pb-2 text-destructive text-xs">
            {projected.undecodable.length === 1 ? "1 item in this thread could not be shown." : `${projected.undecodable.length} items in this thread could not be shown.`}
          </div>
        ) : null}
      </TimelineRowActivityCtx>
    </TimelineRowCtx>
  );
}

const WORK_LOG_KINDS = new Set(["work", "work-live", "work-toggle", "thinking"]);

// v1 MessagesTimeline.tsx TimelineRowContent @916b5cc, the work-log and fold branches (wp7 lifts the whole file).
function TimelineRowContent({ row, renderMessage }: { row: TimelineRow; renderMessage: V1ThreadTimelineProps["renderMessage"] }) {
  const isExpandedToolGroup = row.kind === "work" && row.isExpandedToolGroup;
  const isWorkLogRow = WORK_LOG_KINDS.has(row.kind);
  const isExpandedToolGroupHeader =
    (row.kind === "work-toggle" || row.kind === "work-live" || row.kind === "thinking") && row.expanded === true;
  if (row.kind === "message") {
    return (
      <div data-timeline-row-id={row.id} data-timeline-row-kind={row.kind} data-message-role={row.message.role}>
        {renderMessage({ id: row.message.id, role: row.message.role, text: row.message.text, streaming: row.message.streaming, createdAt: row.message.createdAt })}
      </div>
    );
  }
  if (row.kind === "event" && EVENT_ITEM_TYPES.has(row.projectedItem.item.type)) {
    return (
      <div className="pb-2" data-timeline-row-id={row.id} data-timeline-row-kind={row.kind}>
        <EventTimelineRow row={row} />
      </div>
    );
  }
  if (row.kind === "proposed-plan" || row.kind === "context-compaction") {
    return (
      <div className={row.kind === "proposed-plan" ? "pb-4" : "pb-2"} data-timeline-row-id={row.id} data-timeline-row-kind={row.kind}>
        {row.kind === "proposed-plan" ? <ProposedPlanTimelineRow row={row} /> : <ContextCompactionTimelineRow row={row} />}
      </div>
    );
  }
  if (!isWorkLogRow && row.kind !== "turn-fold" && row.kind !== "working") {
    if (!reportedKinds.has(row.kind)) {
      reportedKinds.add(row.kind);
      console.error(`v1 timeline: row kind "${row.kind}" is not drawn in GOAT 2 yet (wp7)`);
    }
    return <div data-timeline-row-id={row.id} data-timeline-row-kind={row.kind} data-v1-row-not-drawn="" />;
  }
  return (
    <div
      className={cn(isWorkLogRow ? undefined : "pb-1.5")}
      data-timeline-row-id={row.id}
      data-timeline-row-kind={row.kind}
    >
      {isWorkLogRow ? (
        <WorkLogBlock
          continues={"continuesWorkLog" in row ? row.continuesWorkLog : undefined}
          layout={isExpandedToolGroup ? "group-content" : isExpandedToolGroupHeader ? "group-header" : "standalone"}
        >
          {row.kind === "work" ? (
            <WorkGroupSection
              anchorKey={row.id}
              groupedEntries={row.groupedEntries}
              isExpandedToolGroup={row.isExpandedToolGroup}
              displayLabel={row.displayLabel}
            />
          ) : null}
          {row.kind === "work-live" ? <LiveWorkEntryTimelineRow row={row} /> : null}
          {row.kind === "work-toggle" ? <WorkGroupToggleTimelineRow row={row} /> : null}
          {row.kind === "thinking" ? <ThinkingTimelineRow row={row} /> : null}
        </WorkLogBlock>
      ) : null}
      {row.kind === "turn-fold" ? <TurnFoldTimelineRow row={row} /> : null}
      {row.kind === "working" ? <WorkingTimelineRow row={row} /> : null}
    </div>
  );
}

// v1 MessagesTimeline.tsx TurnFoldTimelineRow @916b5cc, without the deferred-work loading state.
function TurnFoldTimelineRow({ row }: { row: Extract<TimelineRow, { kind: "turn-fold" }> }) {
  const Chevron = row.expanded ? ChevronDownIcon : ChevronRightIcon;
  const ctx = use(TimelineRowCtx);
  return (
    <div className="group/timeline-row border-b border-border/60 pb-2 pe-0.5 pt-1">
      <div className="relative flex items-center gap-1">
        <button
          type="button"
          aria-expanded={row.expanded}
          data-scroll-anchor-ignore
          onClick={() => ctx.onToggleTurnFold(row.runId)}
          className="flex cursor-pointer select-none items-center gap-1 rounded-md px-1 text-work-log text-secondary-label/85 tabular-nums transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
        >
          <span>
            <TurnFoldLabel status={row.status} duration={row.duration} />
          </span>
          <Chevron className="size-3.5" />
        </button>
        <TimelineRowTimestamp createdAt={row.createdAt} timestampFormat={ctx.timestampFormat} className="ms-auto" />
      </div>
    </div>
  );
}

// v1 TimelineAssistantRows.tsx ProposedPlanTimelineRow @916b5cc (wp7 lifts the whole file).
function ProposedPlanTimelineRow({ row }: { row: Extract<TimelineRow, { kind: "proposed-plan" }> }) {
  const ctx = use(TimelineRowCtx);
  return (
    <div className="min-w-0 px-1 py-0.5">
      <ProposedPlanCard
        planMarkdown={row.proposedPlan.planMarkdown}
        environmentId={ctx.activeThreadEnvironmentId}
        threadRef={ctx.threadRef ?? undefined}
        cwd={ctx.markdownCwd}
        workspaceRoot={ctx.workspaceRoot}
        findActive={ctx.findActive}
      />
    </div>
  );
}

const EVENT_ITEM_TYPES = new Set(["run_interrupt_result", "error", "system_notice"]);

// v1 event rows @916b5cc for the event items GOAT 2 produces (wp7 lifts TimelineV2EventRow.tsx and V2LifecycleRow.tsx):
// run_interrupt_result is V2LifecycleRow's branch; error and the rest are V2EventTimelineRow's two branches.
function EventTimelineRow({ row }: { row: Extract<TimelineRow, { kind: "event" }> }) {
  const ctx = use(TimelineRowCtx);
  const { item, visibility, sourceThreadId } = row.projectedItem;
  if (item.type === "run_interrupt_result") {
    return <TimelineSystemDivider label="Run interrupted" detail={item.message} icon={SquareIcon} wrapDetail />;
  }
  const presentation = v2EventPresentation(item);
  const Icon = presentation.icon;
  if (item.type === "error") {
    return (
      <details
        className={cn(
          "group rounded-md border",
          presentation.tone === "warning" && "border-warning/25 bg-warning/5",
          presentation.tone === "danger" && "border-destructive/25 bg-destructive/5",
          presentation.tone === "success" && "border-success/20 bg-success/5",
        )}
        data-v2-item-type={item.type}
        data-v2-item-visibility={visibility}
        data-v2-event-disclosure="true"
      >
        <summary className="flex min-w-0 cursor-pointer list-none items-center gap-2 px-2.5 py-1.5 text-xs [&::-webkit-details-marker]:hidden">
          <Icon
            className={cn(
              "size-3.5 shrink-0",
              presentation.tone === "warning" && "text-warning",
              presentation.tone === "danger" && "text-destructive",
              presentation.tone === "success" && "text-success",
            )}
          />
          <span className="shrink-0 font-medium text-foreground/90">{presentation.label}</span>
          {item.status !== "completed" ? (
            <span
              className={cn(
                "shrink-0 rounded-full border px-1.5 py-0.5 font-mono text-3xs",
                item.status === "failed" ? "border-destructive/40 text-destructive" : "border-border/70 text-muted-foreground",
              )}
            >
              {item.status}
            </span>
          ) : null}
          {presentation.detail ? (
            <span className="min-w-0 flex-1 truncate text-muted-foreground/65">{presentation.detail}</span>
          ) : null}
          {visibility !== "local" ? (
            <span className="shrink-0 rounded-full bg-muted px-1.5 py-0.5 text-3xs text-muted-foreground">
              {visibility === "inherited" ? "Inherited" : "Synthetic"}
            </span>
          ) : null}
          <EventChevronIcon className="size-3 shrink-0 text-muted-foreground/60 transition-transform group-open:rotate-180" />
        </summary>
        <div className="border-t border-border/45 px-3 py-2 ps-8">
          {presentation.detail ? (
            <div className="text-xs leading-relaxed text-muted-foreground">
              <ChatMarkdown text={presentation.detail} cwd={ctx.markdownCwd} threadRef={ctx.threadRef ?? undefined} skills={ctx.skills} lineBreaks />
            </div>
          ) : null}
          {visibility === "inherited" ? (
            <p className="mt-1 font-mono text-3xs text-muted-foreground/65">From {sourceThreadId}</p>
          ) : null}
          <div className={presentation.detail ? "mt-2" : undefined}>
            <V2ItemInspector
              projectedItem={row.projectedItem}
              environmentId={ctx.activeThreadEnvironmentId}
              cwd={ctx.markdownCwd}
              workspaceRoot={ctx.workspaceRoot}
              onOpenThread={ctx.onOpenThread}
              onOpenTurnDiff={ctx.onOpenTurnDiff}
              onRollbackCheckpoint={ctx.onRollbackCheckpoint}
              onImageExpand={ctx.onImageExpand}
              source={ctx.turnItemSource}
            />
          </div>
        </div>
      </details>
    );
  }
  return (
    <section
      className={cn(
        "rounded-lg border px-3 py-2",
        presentation.tone === "warning" && "border-warning/25 bg-warning/5",
        presentation.tone === "danger" && "border-destructive/25 bg-destructive/5",
        presentation.tone === "success" && "border-success/20 bg-success/5",
        presentation.tone === "muted" && "border-border/60 bg-card/30",
      )}
      data-v2-item-type={item.type}
      data-v2-item-visibility={visibility}
    >
      <div className="flex items-start gap-2.5">
        <Icon
          className={cn(
            "mt-0.5 size-3.5 shrink-0",
            presentation.tone === "warning" && "text-warning",
            presentation.tone === "danger" && "text-destructive",
            presentation.tone === "success" && "text-success",
            presentation.tone === "muted" && "text-muted-foreground",
          )}
        />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
            <span className="text-xs font-medium text-foreground/90">{presentation.label}</span>
            {item.status !== "completed" ? (
              <span
                className={cn(
                  "rounded-full border px-1.5 py-0.5 font-mono text-3xs",
                  item.status === "failed" ? "border-destructive/40 text-destructive" : "border-border/70 text-muted-foreground",
                )}
              >
                {item.status}
              </span>
            ) : null}
            {visibility !== "local" ? (
              <span className="rounded-full bg-muted px-1.5 py-0.5 text-3xs text-muted-foreground">
                {visibility === "inherited" ? "Inherited" : "Synthetic"}
              </span>
            ) : null}
          </div>
          {presentation.detail ? (
            <div className="mt-1 text-xs leading-relaxed text-muted-foreground">
              <ChatMarkdown text={presentation.detail} cwd={ctx.markdownCwd} threadRef={ctx.threadRef ?? undefined} skills={ctx.skills} lineBreaks />
            </div>
          ) : null}
          {visibility === "inherited" ? (
            <p className="mt-1 font-mono text-3xs text-muted-foreground/65">From {sourceThreadId}</p>
          ) : null}
          <div className="mt-2">
            <V2ItemInspector
              projectedItem={row.projectedItem}
              environmentId={ctx.activeThreadEnvironmentId}
              cwd={ctx.markdownCwd}
              workspaceRoot={ctx.workspaceRoot}
              onOpenThread={ctx.onOpenThread}
              onOpenTurnDiff={ctx.onOpenTurnDiff}
              onRollbackCheckpoint={ctx.onRollbackCheckpoint}
              onImageExpand={ctx.onImageExpand}
              source={ctx.turnItemSource}
            />
          </div>
        </div>
      </div>
    </section>
  );
}

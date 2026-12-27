import { CardPreview } from "../../CardPreview.tsx";
import "./TimelineWorkLog.css";
import { workEntryCommandDisplayParts } from "../../timeline/messages-timeline/workEntryLabels";
import { useWebLocale, useWebT, type WebLocale } from "../../i18n/index";
import { localizeWorkLabel } from "../../i18n/workLabels.ts";
import { computerUseSummaryLabel } from "../../timeline/computerUseText.ts";
import { ToolRowDecorationsContext } from "../../timeline/toolRowDecorations";
import { screenRunPresentation } from "../../timeline/screenCellRow";
import { ScreenRunInlineSummary, ScreenRunRowIcon } from "./ScreenRunInline";
import { SetupRefusalContext, SetupRefusalPrompt } from "../../worktree/setupRefusalContext";
import { DisclosureFold } from "../../motion/index";
import { WorkLogDetails, WorkLogRow } from "./WorkLog";
import { ScreenCellThumbnails } from "./ScreenCellThumbnails";
import { ViewedToolImages } from "./ViewedToolImages";
import {
  getQuestionAnswerPreview,
  getQuestionAnswerText,
  getQuestionAnswerAttribution,
  getQuestionTextPreview,
  hasQuestionAnswer,
} from "~/timeline/workLogUserInput.ts";
import {
  ORCHESTRATION_V2_WORKSPACE_PREPARATION_FAILURE_CODE,
  type EnvironmentId,
  ThreadId,
} from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { Link } from "~/npm-shims/tanstack-react-router.tsx";
import { notificationChildThreadId } from "@goat2/client/runtime/state/threadExecution";
import {
  resolveViewedImageAsset,
  workEntryViewedImagePath,
} from "@goat2/client/runtime/work-log/presentation";
import {
  turnItemHasDetail,
  turnItemNeedsDetailFetch,
} from "@goat2/client/runtime/work-log/itemDetail";
import {
  computerUseAppName,
  computerUseAppToolIcon,
  computerUseObservedApp,
  computerUseRunStatus,
} from "@goat2/client/work-log";
import { computerUseRun, hasComputerUseHistory } from "@goat2/client/runtime/work-log/computerUse";
import { claudeSkillInvocation } from "@goat2/client/runtime/shared/toolActivity";
import { memo, use, useState, type KeyboardEvent } from "react";
import { useNoticeCutOff } from "./useNoticeCutOff";

import {
  workEntryDisplayIndicatesToolFailure,
  workEntrySignalsSevereFailure,
  workLogEntryIsToolLike,
} from "../../session-logic";
import ChatMarkdown from "../ChatMarkdown";
import { ChatMarkdownAssetImage } from "./ChatMarkdownMedia";
import type { ExpandedImagePreview } from "./ExpandedImagePreview";
import { workGroupImageGallery } from "./markdownImageGallery";
import { ChevronRightIcon, CircleAlertIcon, XIcon, RotateCcwIcon } from "~/components/solar";
import { Button, InlineButton } from "../ui/button";
import { useAssetUrls } from "../../assets/assetUrls";
import { useThreadShell } from "../../state/entities";
import {
  threadReadLabelPrefix,
  threadReadTargetId,
  threadReadTargetTitle,
  toolGroupAction,
  workEntryDisplayLabel,
  workEntryReadOutput,
} from "./MessagesTimeline.logic";
import { cn } from "~/lib/utils";
import { isImeComposingEvent } from "~/ui-state/ime";
import { SessionClearedDivider } from "../../timeline/SessionClearedDivider";
import { formatUpcomingTimestamp } from "../../timestampFormat";
import { FetchedToolOutput, FileChangeInlineDiff, V2ItemInspector, fileChangeDiffTarget } from "../../timeline/deferredTimelineParts";
import { ComputerUseRunCard } from "./ComputerUseRunCard";
import { ComputerUseHistorySection } from "./ComputerUseHistorySection";
import { fileChangeTargetPaths } from "@goat2/client/work-log";
import { fileChangeRowLabel } from "./fileChangeInlineDiff.logic";
import { fileChangeLineCounts } from "@goat2/client/line-counts";
import { workEntryToolSummary } from "@goat2/client/runtime/work-log/toolPresentation";
import { formatWorkspaceRelativePath } from "../../filePathDisplay";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { DiffStatLabel } from "./DiffStatLabel";
import type { WorkLogLineCounts } from "@goat2/client/line-counts";
import { SubagentNotificationLink } from "./V2LifecycleRow";
import {
  TimelineRowCtx,
  TimelineRowActivityCtx,
  WorkGroupViewCtx,
  type TimelineRow,
  type TimelineWorkEntry,
} from "./timelineRowContext";
import { MESSAGE_HEADING_LEVEL, TimelineRowTimestamp } from "./TimelineRowParts";
import {
  WORK_LOG_GLYPH_CLASS,
  WorkLogMidDot,
  failedToolIconClassName,
  toolIconAcceptsTint,
  ToolActivityIconView,
} from "./TimelineToolActivityIcon";
import {
  formatWorkLogDuration,
  workEntryDurationMs,
  workToneIcon,
  workEntryRawCommand,
  buildToolCallExpandedBody,
  workEntryIconName,
  thoughtPreviewPluginsFor,
  sliceThoughtPreviewSource,
} from "./TimelineWorkEntryRow.logic";
import { backgroundWakeOf } from "../../timeline/workflowItems.ts";
import { WorkflowWakeDivider } from "../../timeline/workflow/WorkflowWakeDivider.tsx";
import "../../i18n/groups/threadView.ts";

export function useThreadReadTarget(entry: TimelineWorkEntry, environmentId: EnvironmentId) {
  const rawThreadId = threadReadTargetId(entry);
  const threadId = rawThreadId === null ? null : ThreadId.make(rawThreadId);
  const shell = useThreadShell(threadId ? scopeThreadRef(environmentId, threadId) : null);
  const title = threadReadTargetTitle(shell);
  return threadId && title ? { threadId, title } : null;
}

/** label is the shared English label: threadReadLabelPrefix reads it before it is translated. */
export function threadReadLabel(
  label: string,
  target: ReturnType<typeof useThreadReadTarget>,
  locale: WebLocale,
) {
  const english = target && threadReadLabelPrefix(label);
  if (!english) return null;
  const prefix = localizeWorkLabel(english, locale);
  return { ...target, prefix, text: `${prefix} “${target.title}”` };
}

export function ThreadReadLabel({
  label,
  environmentId,
  linked,
}: {
  label: NonNullable<ReturnType<typeof threadReadLabel>>;
  environmentId: EnvironmentId;
  linked: boolean;
}) {
  return (
    <span className="flex min-w-0">
      <span className="shrink-0">{label.prefix} “</span>
      {linked ? (
        <Link
          to="/$environmentId/$threadId"
          params={{ environmentId, threadId: label.threadId }}
          className="min-w-0 truncate rounded-sm text-foreground underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-ring"
          onClick={stopRowToggle}
          onKeyDown={stopRowToggle}
        >
          {label.title}
        </Link>
      ) : (
        <span className="min-w-0 truncate">{label.title}</span>
      )}
      <span className="shrink-0">”</span>
    </span>
  );
}

const toolCallExpandedBodyClassName =
  "max-h-64 cursor-text overflow-auto whitespace-pre-wrap break-words font-mono text-secondary-label text-(length:--font-size-code,var(--text-2xs)) leading-relaxed select-text";

const stopRowToggle = (e: { stopPropagation: () => void }) => e.stopPropagation();

export function ReasoningTraceContent({ entries }: { entries: ReadonlyArray<TimelineWorkEntry> }) {
  const ctx = use(TimelineRowCtx);
  const { isWorking, latestRunId } = use(TimelineRowActivityCtx);
  const isStreaming = (entry: TimelineWorkEntry) =>
    isWorking && entry.runId === latestRunId && entry.toolLifecycleStatus === "inProgress";
  return (
    <WorkLogDetails followLive={entries.some(isStreaming)}>
      {entries.map((entry) => (
        <ChatMarkdown
          key={entry.id}
          className="text-work-log text-secondary-label"
          text={entry.detail ?? ""}
          cwd={ctx.markdownCwd}
          threadRef={ctx.threadRef ?? undefined}
          panelThreadRef={ctx.panelThreadRef ?? undefined}
          skills={ctx.skills}
          isStreaming={isStreaming(entry)}
          streamingId={entry.id}
          headingLevelOffset={MESSAGE_HEADING_LEVEL}
          onUseArtifactTemplate={ctx.onUseArtifactTemplate}
          onImageExpand={ctx.onImageExpand}
          lineBreaks
        />
      ))}
    </WorkLogDetails>
  );
}

type WorkEntryRowProps = {
  workEntry: TimelineWorkEntry;
  workspaceRoot: string | undefined;
  displayLabel?: string | undefined;
  repeatCount?: number | undefined;
  deduplicatedGlyph?: boolean | undefined;
  onToggleEntry?: ((collapsed: boolean) => void) | undefined;
  onContentReady?: (() => void) | undefined;
};

export const SimpleWorkEntryRow = memo(function SimpleWorkEntryRow(props: WorkEntryRowProps) {
  const ctx = use(TimelineRowCtx);
  const item = props.workEntry.projectedItem?.item;
  const wake = backgroundWakeOf(item);
  if (wake) return <WorkflowWakeDivider trigger={wake.trigger} />;
  const childThreadId =
    item?.type === "notification" ? notificationChildThreadId(item.source) : undefined;
  if (item?.type !== "notification" || childThreadId === undefined) {
    return <WorkEntryLogRow {...props} />;
  }
  return (
    <SubagentNotificationLink
      parentRef={scopeThreadRef(ctx.activeThreadEnvironmentId, item.threadId)}
      childThreadId={childThreadId}
      taskIds={item.source.kind === "delegated_task" ? item.source.taskIds : undefined}
      outcome={item.outcome}
      createdAt={props.workEntry.createdAt}
      timestampFormat={ctx.timestampFormat}
      onOpenThread={ctx.onOpenThread}
      fallback={<WorkEntryLogRow {...props} />}
    />
  );
});

export function ViewedImagesTimelineRow({
  row,
}: {
  row: Extract<TimelineRow, { kind: "viewed-images" }>;
}) {
  const { threadRef, workspaceRoot, onImageExpand } = use(TimelineRowCtx);
  if (!threadRef) return null;
  return (
    <div className="flex flex-wrap items-start gap-2 px-0.5" data-image-gallery>
      {row.paths.map((path) => {
        const image = resolveViewedImageAsset(path, {
          threadId: threadRef.threadId,
          workspaceRoot,
        });
        return image ? (
          <ChatMarkdownAssetImage
            key={path}
            environmentId={threadRef.environmentId}
            resource={image.resource}
            alt={image.alt}
            srcFragment={image.srcFragment}
            workspaceRoot={workspaceRoot}
            maxHeightRem={10}
            onImageExpand={onImageExpand}
          />
        ) : null;
      })}
      <ViewedToolImages toolImages={row.toolImages} />
    </div>
  );
}

function WorkEntryLogRow(props: WorkEntryRowProps) {
  const { workEntry, workspaceRoot, displayLabel } = props;
  const ctx = use(TimelineRowCtx);
  const setupRefusal = use(SetupRefusalContext);
  const decoration = use(ToolRowDecorationsContext).get(workEntry.projectedItem?.item.id ?? "");
  const screenMeta = decoration?.screenRun;
  const tr = useWebT();
  const locale = useWebLocale();
  const audit = decoration?.autoReview;
  const auditLabel = audit ? tr(`timeline.autoReview.${audit}`) : null;
  const screenPresentation = screenMeta ? screenRunPresentation(screenMeta, locale) : undefined;
  const { threadRef, onImageExpand, timestampFormat } = ctx;
  const { retryableWorkspacePreparationRunIds, onRetryWorkspacePreparation } = ctx;
  const threadTarget = useThreadReadTarget(workEntry, ctx.activeThreadEnvironmentId);
  const createdThread =
    workEntry.projectedItem?.item.type === "thread_created"
      ? workEntry.projectedItem.item
      : undefined;
  const notifiedSubagentThreadId =
    workEntry.projectedItem?.item.type === "notification"
      ? notificationChildThreadId(workEntry.projectedItem.item.source)
      : undefined;
  const groupView = use(WorkGroupViewCtx);
  const [expanded, setExpanded] = useState(
    () => groupView?.state.expandedEntries.has(workEntry.id) ?? false,
  );
  const noticeMessage =
    workEntry.structuredPayload?.type === "system_notice"
      ? workEntry.structuredPayload.message
      : null;
  const { labelRef, noticeCutOff } = useNoticeCutOff(noticeMessage);
  const onInitialOutputReady = () => {
    if (groupView) groupView.onContentReady?.(workEntry.id);
    else props.onContentReady?.();
  };
  const toggleExpanded = () => {
    const next = !expanded;
    if (groupView) {
      groupView.onToggleEntry(!next, workEntry.id);
      if (next) groupView.state.expandedEntries.add(workEntry.id);
      else groupView.state.expandedEntries.delete(workEntry.id);
    } else {
      props.onToggleEntry?.(!next);
    }
    setExpanded(next);
  };
  const failureItem = workEntry.projectedItem?.item;
  if (failureItem?.type === "error" && failureItem.status === "failed") {
    const warning = failureItem.failure.class === "usage_limit";
    const resetAt = failureItem.failure.resetAt;
    // The reset time is the viewer's local time; naming the zone keeps it
    // unambiguous. Both read the zone now, since the device's can change.
    const timeZone = new Intl.DateTimeFormat().resolvedOptions().timeZone;
    const resetTime = resetAt
      ? `${formatUpcomingTimestamp(resetAt, timestampFormat, undefined, timeZone)} (${timeZone})`
      : null;
    const label = warning
      ? resetTime
        ? tr("threadView.usageLimitRetry", { time: resetTime })
        : tr("threadView.usageLimit")
      : localizeWorkLabel(workEntry.label, locale);
    const retryRunId =
      failureItem.runId !== null &&
      retryableWorkspacePreparationRunIds.has(failureItem.runId) &&
      failureItem.failure.code === ORCHESTRATION_V2_WORKSPACE_PREPARATION_FAILURE_CODE
        ? failureItem.runId
        : null;
    const approval = retryRunId !== null && setupRefusal?.runId === retryRunId ? setupRefusal : null;
    return (
      <WorkLogRow
        data-v2-item-type="error"
        data-v2-item-visibility={workEntry.projectedItem?.visibility}
        wrapLabel
        icon={
          <CircleAlertIcon
            className={cn("size-4", warning ? "text-warning" : "text-destructive")}
          />
        }
        label={
          <span
            className={cn("text-sm font-medium", warning ? "text-warning" : "text-destructive")}
          >
            {label}
            {props.repeatCount !== undefined && props.repeatCount > 1 ? (
              <span
                data-work-repeat-count={props.repeatCount}
                className={cn(
                  "ms-1.5 inline-flex shrink-0 items-center rounded-md px-1.5 text-xs font-medium tabular-nums",
                  warning ? "bg-warning/10 text-warning" : "bg-destructive/10 text-destructive",
                )}
              >
                {`×${props.repeatCount}`}
              </span>
            ) : null}
          </span>
        }
        trailing={
          <TimelineRowTimestamp
            createdAt={workEntry.createdAt}
            timestampFormat={timestampFormat}
            alwaysVisible
          />
        }
      >
        {!warning ? (
          <p className="ms-7 whitespace-pre-wrap break-words py-1 text-sm leading-relaxed text-foreground/80">
            <CardPreview text={localizeWorkLabel(failureItem.failure.message, locale)} />
          </p>
        ) : null}
        {failureItem.failure.log ? (
          <details className="ms-7 pb-1 text-xs text-muted-foreground">
            <summary className="w-fit cursor-pointer rounded-sm -outline-offset-2 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring">
              {tr("threadPr.showLog")}
            </summary>
            <pre className="mt-1 max-h-60 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-border bg-muted/40 p-2 font-mono text-xs">
              {failureItem.failure.log}
            </pre>
          </details>
        ) : null}
        {approval ? <SetupRefusalPrompt key={`${approval.runId}:${approval.refusal.digest}`} actions={approval} /> : null}
        {retryRunId !== null && !approval && onRetryWorkspacePreparation ? (
          <div className="ms-7 pb-1">
            <Button
              type="button"
              size="xs"
              variant="outline"
              onClick={() => onRetryWorkspacePreparation(retryRunId)}
            >
              <RotateCcwIcon aria-hidden />
              {tr("status.action.retry")}
            </Button>
          </div>
        ) : null}
      </WorkLogRow>
    );
  }
  const iconConfig = workToneIcon(workEntry.tone);
  const showWarningIndicator = workEntry.sourceActivityKind === "runtime.warning";
  const showFailedIndicator =
    !showWarningIndicator && workEntryDisplayIndicatesToolFailure(workEntry);
  const showDestructiveRowStyle =
    !showWarningIndicator &&
    showFailedIndicator &&
    (workEntrySignalsSevereFailure(workEntry) || !workLogEntryIsToolLike(workEntry));
  const entryIconName =
    showWarningIndicator || showDestructiveRowStyle ? "circle-alert" : workEntryIconName(workEntry);
  const isReasoning = workEntry.itemType === "reasoning";
  const computerUse = computerUseRun(workEntry.projectedItem?.item);
  // A pid-only call names its app in its observation's output, which the wire item carries.
  const wireItem = workEntry.projectedItem?.item;
  const observedApp =
    computerUse && wireItem?.type === "dynamic_tool"
      ? computerUseObservedApp(wireItem.output)
      : null;
  const computerUseApp = computerUse ? computerUseAppName(computerUse.app, observedApp) : null;
  const entryToolIcon =
    showWarningIndicator || showDestructiveRowStyle
      ? undefined
      : (workEntry.toolIcon ??
        workEntry.toolSource?.icon ??
        (computerUse ? computerUseAppToolIcon(computerUse.app, observedApp) : undefined));
  const questionHeading = workEntry.questionAnswer
    ? getQuestionTextPreview(workEntry.questionAnswer)
    : "";
  const commandParts =
    !isReasoning &&
    !questionHeading &&
    !screenPresentation?.title &&
    !computerUse?.summary &&
    displayLabel === undefined &&
    workEntry.projectedItem?.item.type !== "file_change"
      ? workEntryCommandDisplayParts(workEntry, workspaceRoot)
      : null;
  const commandDirectory = commandParts?.directory ?? null;
  const sharedLabel =
    displayLabel ??
    // Like Codex: verb and file name; the tooltip keeps every full path.
    (workEntry.projectedItem?.item.type === "file_change"
      ? fileChangeRowLabel(workEntry.projectedItem.item)
      : workEntryDisplayLabel(workEntry, workspaceRoot));
  const previewText =
    isReasoning && expanded
      ? workEntry.toolLifecycleStatus === "inProgress"
        ? tr("botHome.liveThinking")
        : tr("ux.runtime.summary.thought.one")
      : questionHeading ||
        (screenPresentation?.title ??
          (computerUse?.summary ? computerUseSummaryLabel(computerUse, locale) : null) ??
          commandParts?.text ??
          localizeWorkLabel(sharedLabel, locale));
  const answerPreview =
    workEntry.questionAnswer && hasQuestionAnswer(workEntry.questionAnswer)
      ? getQuestionAnswerPreview(workEntry.questionAnswer)
      : null;
  const toolSummary = screenPresentation?.summary || workEntryToolSummary(workEntry.structuredPayload) || null;
  const lineCounts = fileChangeLineCounts(workEntry.structuredPayload);
  const projectedFileChange =
    workEntry.projectedItem?.item.type === "file_change" ? workEntry.projectedItem.item : null;
  // A failed edit keeps the inspector: its diffStr holds the provider's error.
  const inlineDiffRunId =
    projectedFileChange !== null &&
    projectedFileChange.status !== "failed" &&
    threadRef &&
    ctx.onOpenTurnDiff
      ? projectedFileChange.runId
      : null;
  // Expanded edit rows carry Open diff themselves, so the inspector below skips its summary.
  const fileChangeDiff =
    expanded && workEntry.projectedItem ? fileChangeDiffTarget(workEntry.projectedItem) : null;
  // The label truncates and "+N more" hides the rest; the tooltip names every edited file.
  const tooltipPaths =
    workEntry.changedFiles !== undefined && workEntry.changedFiles.length > 0
      ? workEntry.changedFiles
      : projectedFileChange !== null
        ? fileChangeTargetPaths(projectedFileChange)
        : [];
  const changedFilesTooltip =
    tooltipPaths.length > 0
      ? tooltipPaths.map((path) => formatWorkspaceRelativePath(path, workspaceRoot)).join("\n")
      : null;
  const viewedImagePath = workEntryViewedImagePath(workEntry);
  const payload = workEntry.structuredPayload;
  const skill =
    payload?.type === "dynamic_tool"
      ? claudeSkillInvocation(payload.toolName, payload.input)
      : undefined;
  // Commands that read files keep the inspector so their command and output stay visible.
  const plainOutput =
    toolGroupAction(workEntry) === "read" && workEntry.itemType !== "command_execution"
      ? workEntryReadOutput(workEntry, workspaceRoot)
      : skill
        ? (skill.args ?? null)
        : undefined;
  const viewedImage =
    viewedImagePath && threadRef
      ? resolveViewedImageAsset(viewedImagePath, {
          threadId: threadRef.threadId,
          workspaceRoot,
        })
      : null;
  const groupViewedImages = groupView?.viewedImages;
  // Images in this entry's expanded body page through the group's viewed images, like its strip.
  const expandImage =
    viewedImage && groupViewedImages
      ? (preview: ExpandedImagePreview) =>
          onImageExpand(workGroupImageGallery(groupViewedImages, viewedImagePath, preview))
      : onImageExpand;
  const canExpand =
    previewText.trim().length > 0 ||
    (workEntry.itemType === "dynamic_tool" && workEntry.toolData !== undefined) ||
    Boolean(
      workEntryRawCommand(workEntry) ||
      workEntry.command?.trim() ||
      workEntry.detail?.trim() ||
      workEntry.changedFiles?.length ||
      viewedImage,
    );
  const resolveExpandedBody = () =>
    !isReasoning
      ? plainOutput !== undefined
        ? plainOutput
        : buildToolCallExpandedBody(
            workEntry,
            workspaceRoot,
            previewText,
            viewedImage ? viewedImagePath : null,
          )
      : null;
  const plainOutputFetches =
    plainOutput !== undefined &&
    workEntry.projectedItem !== undefined &&
    turnItemNeedsDetailFetch(workEntry.projectedItem.item);
  const hasHistory = hasComputerUseHistory(workEntry.projectedItem?.item);

  const canExpandProjectedItem =
    Boolean(screenMeta?.calls?.length || screenMeta?.steps?.length || screenMeta?.errorCode) || hasHistory ||
    ((noticeMessage === null || noticeCutOff) &&
      (plainOutput !== undefined
        ? Boolean(plainOutput || viewedImage || workEntry.questionAnswer || plainOutputFetches)
        : workEntry.projectedItem === undefined
          ? canExpand
          : isReasoning
            ? Boolean(workEntry.detail?.trim())
            : Boolean(
                viewedImage ||
                workEntry.questionAnswer ||
                turnItemHasDetail(workEntry.projectedItem.item),
              )));
  const iconWrapperClass = cn(
    "flex size-4 items-center justify-center",
    showWarningIndicator
      ? "text-warning"
      : showDestructiveRowStyle
        ? "text-destructive"
        : showFailedIndicator
          ? failedToolIconClassName
          : workEntry.tone === "tool"
            ? "text-icon-muted"
            : iconConfig.className,
  );
  const headingClass = showWarningIndicator
    ? "font-medium text-warning"
    : showDestructiveRowStyle
      ? "font-medium text-destructive"
      : isReasoning || workLogEntryIsToolLike(workEntry)
        ? "text-secondary-label"
        : "text-foreground/80";
  const threadLabel = isReasoning ? null : threadReadLabel(sharedLabel, threadTarget, locale);
  const rowDuration = screenMeta ? null : formatWorkLogDuration(workEntryDurationMs(workEntry), locale);
  const hasRepeatCount = props.repeatCount !== undefined && props.repeatCount > 1;
  const labelClassName = cn(
    commandDirectory || hasRepeatCount || auditLabel || answerPreview || lineCounts || toolSummary ? "min-w-0" : "min-w-0 flex-1",
    "truncate",
    headingClass,
  );
  const accessiblePreview =
    [
      threadLabel?.text ??
        (commandDirectory
          ? `${previewText} ${tr("timeline.workCommandDirectory", { directory: commandDirectory })}`
          : previewText),
      answerPreview,
      toolSummary,
      auditLabel,
      lineCounts ? lineCountsAccessibleText(lineCounts) : null,
    ]
      .filter(Boolean)
      .join(": ") + (hasRepeatCount ? ` ×${props.repeatCount}` : "");
  const accessibleDisplayText = showFailedIndicator
    ? tr("threadView.toolCallFailedAfter", { label: accessiblePreview })
    : accessiblePreview;
  const rowToggleProps = canExpandProjectedItem
    ? {
        role: "button" as const,
        tabIndex: 0 as const,
        "aria-label": accessibleDisplayText,
        "aria-expanded": expanded,
        onKeyDown: (e: KeyboardEvent<HTMLDivElement>) => {
          if (!e.repeat && e.target === e.currentTarget && !isImeComposingEvent(e) && (e.key === "Enter" || e.key === " ")) {
            e.preventDefault();
            toggleExpanded();
          }
        },
      }
    : undefined;

  if (workEntry.id.startsWith("session_cleared:")) return <SessionClearedDivider entryId={workEntry.id} />;

  return (
    <WorkLogRow
      data-work-entry-id={workEntry.id}
      data-v2-item-type={workEntry.projectedItem?.item.type}
      data-v2-item-visibility={workEntry.projectedItem?.visibility}
      onClick={canExpandProjectedItem ? toggleExpanded : undefined}
      toggle={rowToggleProps}
      icon={
        <span
          className={iconWrapperClass}
          role={showFailedIndicator || computerUseApp !== null ? "img" : undefined}
          aria-label={
            showFailedIndicator
              ? computerUseApp === null
                ? tr("threadView.toolCallFailed")
                : tr("threadView.toolCallFailedIn", { app: computerUseApp })
              : (computerUseApp ?? undefined)
          }
        >
          {screenMeta && !showWarningIndicator && !showDestructiveRowStyle ? (
            <ScreenRunRowIcon screenRun={screenMeta} />
          ) : props.deduplicatedGlyph && !showWarningIndicator && !showDestructiveRowStyle ? (
            <WorkLogMidDot />
          ) : (
            <ToolActivityIconView
              icon={entryToolIcon}
              fallbackName={entryIconName}
              className={WORK_LOG_GLYPH_CLASS}
              muted
            />
          )}
        </span>
      }
      label={
        <div className="min-w-0 flex-1 overflow-hidden">
          <p className="flex min-w-0 w-full items-baseline gap-1.5 text-work-log">
            {screenMeta ? (
              <ScreenRunInlineSummary
                screenRun={screenMeta}
                outcome={screenPresentation?.outcome}
                fallbackTitle={previewText}
              />
            ) : (
              <>
            {changedFilesTooltip !== null && !isReasoning && threadLabel === null ? (
              <Tooltip>
                <TooltipTrigger render={<span ref={labelRef} className={labelClassName} />}>
                  {previewText}
                </TooltipTrigger>
                <TooltipPopup className="whitespace-pre-line">{changedFilesTooltip}</TooltipPopup>
              </Tooltip>
            ) : (
              <span ref={labelRef} className={labelClassName}>
                {isReasoning && !expanded ? (
                  <ChatMarkdown
                    inline
                    text={sliceThoughtPreviewSource(workEntry.detail ?? previewText)}
                    cwd={ctx.markdownCwd}
                    parseRawHtml={false}
                    extraRemarkPlugins={
                      workEntry.toolLifecycleStatus === "inProgress"
                        ? thoughtPreviewPluginsFor(tr("botHome.liveThinking"))
                        : thoughtPreviewPluginsFor(tr("ux.runtime.summary.thought.one"))
                    }
                  />
                ) : threadLabel ? (
                  <ThreadReadLabel
                    label={threadLabel}
                    environmentId={ctx.activeThreadEnvironmentId}
                    linked
                  />
                ) : (
                  previewText
                )}
              </span>
            )}

            {commandDirectory ? (
              <span data-work-command-dir className="work-log-dir-suffix min-w-0 shrink truncate">
                {tr("timeline.workCommandDirectory", { directory: commandDirectory })}
              </span>
            ) : null}

            {answerPreview ? (
              <span
                className={cn(
                  "min-w-0 truncate",
                  !expanded &&
                    workEntry.questionAnswer &&
                    hasQuestionAnswer(workEntry.questionAnswer)
                    ? "text-foreground"
                    : "text-muted-foreground",
                )}
              >
                {answerPreview}
              </span>
            ) : null}
            {toolSummary ? (
              <span className="min-w-0 truncate text-muted-foreground">{toolSummary}</span>
            ) : null}
            {lineCounts ? <WorkLogLineCountsLabel counts={lineCounts} /> : null}
              </>
            )}
            {auditLabel ? (
              <span data-auto-review={audit} className="shrink-0 rounded-md bg-muted px-1.5 text-xs font-medium text-secondary-label">
                {auditLabel}
              </span>
            ) : null}
            {hasRepeatCount ? (
              <span
                data-work-repeat-count={props.repeatCount}
                className={cn(
                  "shrink-0 rounded-md px-1.5 text-xs font-medium tabular-nums",
                  showDestructiveRowStyle
                    ? "bg-destructive/10 text-destructive"
                    : "bg-muted text-secondary-label",
                )}
              >
                {`×${props.repeatCount}`}
              </span>
            ) : null}
          </p>
        </div>
      }
      trailing={
        <span className="work-log-trailing">
          {rowDuration ? (
            <span data-work-duration className="work-log-duration">
              {rowDuration}
            </span>
          ) : null}
          {noticeMessage === null ? (
            <TimelineRowTimestamp
              createdAt={workEntry.createdAt}
              timestampFormat={timestampFormat}
              className="me-0"
            />
          ) : null}
          {createdThread ? (
            <button
              type="button"
              className="shrink-0 rounded-sm text-sm text-primary hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
              aria-label={tr("chat.openNamed", { title: createdThread.title ?? tr("threadView.createdThread") })}
              onClick={(event) => {
                event.stopPropagation();
                ctx.onOpenThread(createdThread.targetThreadId);
              }}
              onKeyDown={stopRowToggle}
            >
              {tr("chat.openChat")}
            </button>
          ) : null}
          {notifiedSubagentThreadId ? (
            <InlineButton
              aria-label={tr("threadView.openSubagentThread")}
              onClick={(event) => {
                event.stopPropagation();
                ctx.onOpenThread(notifiedSubagentThreadId);
              }}
              onKeyDown={stopRowToggle}
            >
              {tr("threadView.openSubagent")}
            </InlineButton>
          ) : null}
          {fileChangeDiff !== null && ctx.onOpenTurnDiff ? (
            <InlineButton
              onClick={(event) => {
                event.stopPropagation();
                ctx.onOpenTurnDiff?.(
                  fileChangeDiff.runId,
                  fileChangeDiff.filePath,
                  fileChangeDiff.sourceItem,
                );
              }}
              onKeyDown={stopRowToggle}
            >
              {tr("changedFiles.openDiff")}
            </InlineButton>
          ) : null}
          {showFailedIndicator &&
          !showDestructiveRowStyle &&
          !toolIconAcceptsTint(entryToolIcon) ? (
            <XIcon aria-hidden className={cn("size-3 shrink-0", failedToolIconClassName)} />
          ) : null}
          {canExpandProjectedItem ? (
            <span data-work-chevron className="work-log-chevron" aria-hidden>
              <ChevronRightIcon
                className={cn(
                  "size-3 shrink-0 text-icon-muted transition-transform duration-200",
                  // Like Codex: the chevron appears on hover or focus and stays while open.
                  expanded
                    ? "rotate-90 opacity-70"
                    : "opacity-0 group-hover/timeline-row:opacity-70 group-focus-within/timeline-row:opacity-70 pointer-coarse:opacity-70",
                )}
              />
            </span>
          ) : null}
        </span>
      }
    >
      <DisclosureFold open={expanded} resetKey={workEntry.id} instant={groupView !== null}>
        {() => {
          const detailBody = resolveExpandedBody();
          return (
            <>
              {computerUse && workEntry.projectedItem ? (
                // The inspector below shows the screenshots at full size with the rest of the output.
                <ComputerUseRunCard
                  run={computerUse}
                  status={computerUseRunStatus(workEntry.toolLifecycleStatus)}
                  projectedItem={workEntry.projectedItem}
                  environmentId={ctx.activeThreadEnvironmentId}
                />
              ) : null}
              {hasHistory && !computerUse && workEntry.projectedItem ? (
                <div className="ms-7 mt-1 mb-1.5">
                  <ComputerUseHistorySection
                    key={`${ctx.activeThreadEnvironmentId}:${workEntry.projectedItem.sourceThreadId}`}
                    environmentId={ctx.activeThreadEnvironmentId}
                    threadId={workEntry.projectedItem.sourceThreadId}
                  />
                </div>
              ) : null}
              {viewedImage && threadRef ? (
                <WorkLogDetails kind="media">
                  <ChatMarkdownAssetImage
                    environmentId={threadRef.environmentId}
                    resource={viewedImage.resource}
                    alt={viewedImage.alt}
                    srcFragment={viewedImage.srcFragment}
                    workspaceRoot={workspaceRoot}
                    maxHeightRem={16}
                    onImageExpand={expandImage}
                  />
                </WorkLogDetails>
              ) : null}
              {workEntry.questionAnswer ? (
                <QuestionAnswerHistory answer={workEntry.questionAnswer} />
              ) : null}
              {isReasoning ? <ReasoningTraceContent entries={[workEntry]} /> : null}
              {inlineDiffRunId !== null &&
              projectedFileChange !== null &&
              workEntry.projectedItem &&
              threadRef &&
              ctx.onOpenTurnDiff ? (
                <WorkLogDetails kind="panel">
                  <FileChangeInlineDiff
                    threadRef={threadRef}
                    projectedItem={workEntry.projectedItem}
                    runId={inlineDiffRunId}
                    workspaceRoot={workspaceRoot}
                    resolvedTheme={ctx.resolvedTheme}
                    onOpenTurnDiff={ctx.onOpenTurnDiff}
                  />
                </WorkLogDetails>
              ) : null}
              {!isReasoning &&
              !workEntry.questionAnswer &&
              inlineDiffRunId === null &&
              canExpandProjectedItem &&
              (detailBody ||
                plainOutputFetches ||
                (workEntry.projectedItem && plainOutput === undefined)) ? (
                <WorkLogDetails kind="panel">
                  {workEntry.projectedItem && plainOutput === undefined ? (
                    <V2ItemInspector
                      onInitialOutputReady={onInitialOutputReady}
                      projectedItem={workEntry.projectedItem}
                      environmentId={ctx.activeThreadEnvironmentId}
                      cwd={ctx.markdownCwd}
                      workspaceRoot={workspaceRoot}
                      onOpenThread={ctx.onOpenThread}
                      onOpenTurnDiff={ctx.onOpenTurnDiff}
                      onRollbackCheckpoint={ctx.onRollbackCheckpoint}
                      onImageExpand={expandImage}
                      hideFileChangeSummary
                      source={ctx.turnItemSource}
                    />
                  ) : (
                    <>
                      {detailBody ? (
                        <pre className={toolCallExpandedBodyClassName}>{detailBody}</pre>
                      ) : null}
                      {plainOutputFetches && workEntry.projectedItem ? (
                        <FetchedToolOutput
                          onInitialOutputReady={onInitialOutputReady}
                          projectedItem={workEntry.projectedItem}
                          environmentId={ctx.activeThreadEnvironmentId}
                          onImageExpand={expandImage}
                          source={ctx.turnItemSource}
                        />
                      ) : null}
                    </>
                  )}
                </WorkLogDetails>
              ) : null}
            </>
          );
        }}
      </DisclosureFold>
      <ScreenCellThumbnails itemId={workEntry.projectedItem?.item.id} expanded={expanded} />
    </WorkLogRow>
  );
}

function QuestionAnswerHistory({
  answer,
}: {
  answer: import("@goat2/contracts").UserInputAttachmentAnswerPayload;
}) {
  const { activeThreadEnvironmentId } = use(TimelineRowCtx);
  const attachments = Object.values(answer.attachmentsByQuestionId).flat();
  const resources = attachments.map((attachment) => ({
    _tag: "attachment" as const,
    attachmentId: attachment.id,
  }));
  const urls = useAssetUrls(activeThreadEnvironmentId, resources);
  const attribution = getQuestionAnswerAttribution(answer);
  return (
    <div className="ms-7 mt-2 space-y-2" onClick={stopRowToggle}>
      {attribution === null ? null : (
        <p className="whitespace-pre-wrap break-words text-sm text-muted-foreground">
          {attribution}
        </p>
      )}
      {[
        ...new Set([
          ...Object.keys(answer.questionTextById ?? {}),
          ...Object.keys(answer.answers),
          ...Object.keys(answer.attachmentsByQuestionId),
        ]),
      ].map((questionId) => (
        <div key={questionId} className="space-y-1">
          {answer.questionTextById?.[questionId] ? (
            <p className="whitespace-pre-wrap text-sm text-muted-foreground">
              {answer.questionTextById[questionId]}
            </p>
          ) : null}
          {getQuestionAnswerText(answer.answers[questionId]) ? (
            <p className="ms-3 whitespace-pre-wrap text-sm text-muted-foreground">
              {getQuestionAnswerText(answer.answers[questionId])}
            </p>
          ) : null}
          <div className="flex flex-wrap gap-2">
            {(answer.attachmentsByQuestionId[questionId] ?? []).map((attachment) => {
              const url = urls[attachments.indexOf(attachment)];
              return (
                <a
                  key={attachment.id}
                  href={url ?? undefined}
                  target="_blank"
                  rel="noreferrer"
                  className="text-sm underline"
                >
                  {attachment.type === "image" && url ? (
                    <img
                      src={url}
                      alt={attachment.name}
                      className="h-20 max-w-32 rounded-sm object-contain"
                    />
                  ) : (
                    attachment.name
                  )}
                </a>
              );
            })}
          </div>
        </div>
      ))}
    </div>
  );
}

export function lineCountsAccessibleText(counts: WorkLogLineCounts): string {
  return `${counts.additions} ${counts.additions === 1 ? "line" : "lines"} added, ${counts.deletions} removed`;
}

/** Added and removed line counts beside an edit's file name. */
export function WorkLogLineCountsLabel({ counts }: { counts: WorkLogLineCounts }) {
  return (
    <DiffStatLabel
      additions={counts.additions}
      deletions={counts.deletions}
      layout="inline"
      className="shrink-0 text-xs"
    />
  );
}

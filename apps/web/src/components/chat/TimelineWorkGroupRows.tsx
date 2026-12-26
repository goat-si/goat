import { WorkLogButton, WorkLogList, WorkLogRow } from "./WorkLog";
import { isSelectionClick } from "./selectionClick";
import type { WorktreeSetupSnapshot } from "@goat2/contracts";
import {
  getQuestionAnswerPreview,
  getQuestionTextPreview,
  hasQuestionAnswer,
} from "~/timeline/workLogUserInput.ts";
import { type ToolActivityIcon } from "@goat2/contracts";
import { liveThoughtLine } from "@goat2/client/work-log";
import {
  resolveViewedImageAsset,
  workEntriesViewedImagePaths,
} from "@goat2/client/runtime/work-log/presentation";
import { resolveWorkGroupScrollAnchor } from "@goat2/client/work-log";
import { useAssetUrls } from "~/assets/assetUrls";
import { observeResize } from "~/lib/observeResize";
import { tickTextContent } from "~/lib/tickTextContent";
import { useWebT, useWebLocale } from "~/timeline/webI18n";
import { StreamingWordReveal, useWebWorkShimmerTurn } from "~/motion/index";
import { observeVisibleAnimation } from "../../lib/visibleAnimation";
import { memo, use, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { LegendList, type LegendListRef } from "@legendapp/list/react";
import { workEntryDisplayIndicatesToolFailure } from "../../session-logic";
import ChatMarkdown from "../ChatMarkdown";
import { assetMediaActionsSource } from "./ChatMarkdownMedia";
import { MinimizeIcon as Minimize2Icon, ChevronRightIcon, XIcon } from "~/components/solar";
import { ToolRowDecorationsContext } from "../../timeline/toolRowDecorations";
import "./TimelineWorkLog.css";
import { Button } from "../ui/button";
import { getVirtualizedScrollFadeClassName } from "../ui/scroll-area";
import {
  liveWorkEntryLabel,
  resolveWorkGroupScrollIndex,
  shouldFollowWorkGroupAppend,
  workEntryIsVisibleInGroup,
  type MessagesTimelineRow,
} from "./MessagesTimeline.logic";
import { Popover, PopoverPopup, PopoverTrigger } from "../ui/popover";
import { Spinner } from "../ui/spinner";
import { WorktreeSetupCard } from "./WorktreeSetupCard";
import { cn } from "~/lib/utils";
import { isImeComposingEvent } from "~/ui-state/ime";
import { type TimestampFormat } from "@goat2/contracts/settings";
import {
  TimelineRowCtx,
  TimelineRowActivityCtx,
  WorkGroupViewCtx,
  type WorkGroupViewedImage,
  type TimelineWorkEntry,
  type TimelineRow,
} from "./timelineRowContext";
import { TimelineRowTimestamp, ActivityShimmerOverlay } from "./TimelineRowParts";
import {
  WORK_LOG_GLYPH_CLASS,
  failedToolIconClassName,
  toolIconAcceptsTint,
  type WorkEntryIconName,
  ToolActivityIconView,
} from "./TimelineToolActivityIcon";
import {
  useThreadReadTarget,
  threadReadLabel,
  ThreadReadLabel,
  ReasoningTraceContent,
  SimpleWorkEntryRow,
  lineCountsAccessibleText,
  WorkLogLineCountsLabel,
} from "./TimelineWorkEntryRow";
import {
  thoughtPreviewPluginsFor,
  computeDeduplicatedWorkEntryIds,
  formatWorkLogDuration,
  sliceThoughtPreviewSource,
  toolGroupSummaryIconName,
  workEntryIconName,
} from "./TimelineWorkEntryRow.logic";
import { formatWorkingTimerNow } from "./TimelineWorkGroupRows.logic";
import type { WorkLogLineCounts } from "@goat2/client/line-counts";
import "../../i18n/groups/threadView.ts";
import { localizeWorkLabel } from "../../i18n/workLabels.ts";
import { localizeDurationText } from "../../durationText.ts";

export const WorkGroupSection = memo(function WorkGroupSection({
  anchorKey,
  disclosureAnchorKey = anchorKey,
  groupedEntries,
  isExpandedToolGroup,
  displayLabel,
  repeatCount,
}: {
  anchorKey: string;
  disclosureAnchorKey?: string;
  groupedEntries: Extract<MessagesTimelineRow, { kind: "work" }>["groupedEntries"];
  isExpandedToolGroup: boolean;
  displayLabel?: string | undefined;
  repeatCount?: number | undefined;
}) {
  const t = useWebT();
  const { workspaceRoot, routeThreadKey, onToggleWorkEntry, onWorkEntryContentReady } =
    use(TimelineRowCtx);
  const decorations = use(ToolRowDecorationsContext);
  const nonEmptyEntries = groupedEntries.filter((entry) =>
    workEntryIsVisibleInGroup(entry, isExpandedToolGroup),
  );

  if (nonEmptyEntries.length === 0) return null;
  if (isExpandedToolGroup && nonEmptyEntries.every((entry) => entry.itemType === "reasoning")) {
    return <ReasoningTraceContent entries={nonEmptyEntries} />;
  }
  if (isExpandedToolGroup) {
    return (
      <ExpandedWorkGroupEntries
        key={`${routeThreadKey}:${anchorKey}`}
        anchorKey={anchorKey}
        disclosureAnchorKey={disclosureAnchorKey}
        entries={nonEmptyEntries}
        groupedEntries={groupedEntries}
        workspaceRoot={workspaceRoot}
      />
    );
  }

  const deduplicatedIds = computeDeduplicatedWorkEntryIds(nonEmptyEntries, decorations);

  const coalescedStandalone =
    nonEmptyEntries.length === 1 && repeatCount !== undefined && repeatCount > 1;

  return (
    <section aria-label={t("botHome.peekActivity")}>
      {nonEmptyEntries.map((workEntry) => (
        <SimpleWorkEntryRow
          key={coalescedStandalone ? anchorKey : workEntry.id}
          workEntry={workEntry}
          workspaceRoot={workspaceRoot}
          displayLabel={displayLabel}
          repeatCount={coalescedStandalone ? repeatCount : undefined}
          deduplicatedGlyph={deduplicatedIds.has(workEntry.id)}
          onToggleEntry={(collapsed) =>
            onToggleWorkEntry(disclosureAnchorKey, collapsed, workEntry.id)
          }
          onContentReady={() => onWorkEntryContentReady?.(disclosureAnchorKey, workEntry.id)}
        />
      ))}
    </section>
  );
});

function WorkingTimer({ createdAt }: { createdAt: string }) {
  const { activeThreadEnvironmentId } = use(TimelineRowCtx);
  const locale = useWebLocale();
  return (
    <span
      ref={tickTextContent(() => localizeDurationText(formatWorkingTimerNow(createdAt, activeThreadEnvironmentId), locale), true)}
      className="tabular-nums"
    />
  );
}

const compactWorkEntryHeight = 24;

// The thumbnail strip below the group is its own virtualized row, so the gallery an expanded
// entry opens is built from the same entries rather than from the strip's mounted images.
function useWorkGroupViewedImages(
  groupedEntries: ReadonlyArray<TimelineWorkEntry>,
): ReadonlyArray<WorkGroupViewedImage> {
  const { threadRef, workspaceRoot, activeThreadEnvironmentId } = use(TimelineRowCtx);
  const viewed = threadRef
    ? workEntriesViewedImagePaths(groupedEntries).flatMap((path) => {
        const asset = resolveViewedImageAsset(path, {
          threadId: threadRef.threadId,
          workspaceRoot,
        });
        return asset ? [{ path, asset }] : [];
      })
    : [];
  const environmentId = threadRef?.environmentId ?? activeThreadEnvironmentId;
  const urls = useAssetUrls(
    environmentId,
    viewed.map(({ asset }) => asset.resource),
  );
  return viewed.map(({ path, asset }, index) => {
    const url = urls[index];
    if (!url) return { path, item: null };
    const src = url + asset.srcFragment;
    const name = asset.alt.trim() || "image";
    return {
      path,
      item: {
        src,
        name,
        actionsSource: assetMediaActionsSource({
          environmentId,
          resource: asset.resource,
          kind: "image",
          name: asset.alt || "image",
          src,
          workspaceRoot,
        }),
      },
    };
  });
}

function ExpandedWorkGroupEntries({
  anchorKey,
  disclosureAnchorKey,
  entries,
  groupedEntries,
  workspaceRoot,
}: {
  anchorKey: string;
  disclosureAnchorKey: string;
  entries: TimelineWorkEntry[];
  groupedEntries: ReadonlyArray<TimelineWorkEntry>;
  workspaceRoot: string | undefined;
}) {
  const t = useWebT();
  const {
    workGroupViewState: viewState,
    onToggleWorkEntry,
    onWorkEntryContentReady,
  } = use(TimelineRowCtx);
  const decorations = use(ToolRowDecorationsContext);
  const [expandedRevision, setExpandedRevision] = useState(0);
  const [initialScrollIndex] = useState(() =>
    resolveWorkGroupScrollIndex(entries, viewState.scrollPositions.get(anchorKey)),
  );
  const [restoringPosition, setRestoringPosition] = useState(initialScrollIndex !== undefined);
  const listRef = useRef<LegendListRef>(null);
  const [expandedContentHeight, setExpandedContentHeight] = useState(0);
  const [fades, setFades] = useState({ top: false, bottom: false, viewportHeight: 0 });
  const [appendState, setAppendState] = useState({ entries, follow: false });
  // Capture the pre-change edge once per incoming array, before new layout
  // metrics arrive. Edge/viewport changes never turn a status update into a follow.
  if (appendState.entries !== entries) {
    setAppendState({
      entries,
      follow:
        fades.viewportHeight > 0 &&
        shouldFollowWorkGroupAppend(appendState.entries, entries, fades.bottom ? Infinity : 0),
    });
  }

  const deduplicatedIds = computeDeduplicatedWorkEntryIds(
    entries,
    decorations,
    viewState.expandedEntries,
  );
  const listExtraData = `${workspaceRoot ?? ""}\0${expandedRevision}\0${[...deduplicatedIds].join("\0")}`;

  const viewedImages = useWorkGroupViewedImages(groupedEntries);
  const groupView = {
    state: viewState,
    viewedImages,
    onToggleEntry: (collapsed: boolean, entryId: string) => {
      setExpandedRevision((value) => value + 1);
      onToggleWorkEntry(disclosureAnchorKey, collapsed, entryId);
    },
    onContentReady: (entryId: string) => onWorkEntryContentReady?.(disclosureAnchorKey, entryId),
  };
  const updateScrollFades = () => {
    const element = listRef.current?.getScrollableNode();
    if (!element) return;
    const distanceFromEnd = element.scrollHeight - element.clientHeight - element.scrollTop;
    const viewportHeight = element.clientHeight;
    const top = element.scrollTop > 1;
    const bottom = distanceFromEnd > 1;
    setFades((previous) =>
      previous.top === top &&
      previous.bottom === bottom &&
      previous.viewportHeight === viewportHeight
        ? previous
        : { top, bottom, viewportHeight },
    );
  };

  const handleScroll = () => {
    const state = listRef.current?.getState();
    const position = state && resolveWorkGroupScrollAnchor(state);
    if (position) {
      viewState.scrollPositions.set(anchorKey, {
        entryId: position.rowId,
        offset: position.offsetWithinRow,
      });
    }
    updateScrollFades();
  };

  const handleLoad = () => {
    const list = listRef.current;
    const element = list?.getScrollableNode();
    if (initialScrollIndex && list && element) {
      // Bootstrap can report the restored target before the DOM has applied it.
      // Reconcile once at load, before releasing the measured anchor row.
      const offset = Math.max(
        0,
        Math.min(list.getState().scroll, element.scrollHeight - element.clientHeight),
      );
      if (Math.abs(element.scrollTop - offset) > 1) {
        void list.scrollToOffset({ offset, animated: false });
      }
    }
    setRestoringPosition(false);
  };

  useLayoutEffect(() => {
    const element = listRef.current?.getScrollableNode();
    if (!element) return;
    updateScrollFades();
    const content = element.firstElementChild;
    return observeResize(content ? [element, content] : element, updateScrollFades);
  }, [updateScrollFades]);

  const renderEntry = ({ item }: { item: TimelineWorkEntry }) => (
    <SimpleWorkEntryRow
      key={item.id}
      workEntry={item}
      workspaceRoot={workspaceRoot}
      deduplicatedGlyph={deduplicatedIds.has(item.id)}
    />
  );

  const updateExpandedContentHeight = () => {
    const state = listRef.current?.getState();
    let height = 0;
    for (const entryId of viewState.expandedEntries) {
      if (state?.indexByKey(entryId) === undefined) continue;
      height += Math.max(
        0,
        (state.sizes.get(entryId) ?? compactWorkEntryHeight) - compactWorkEntryHeight,
      );
    }
    setExpandedContentHeight(height);
  };

  useLayoutEffect(updateExpandedContentHeight, [entries, updateExpandedContentHeight]);

  return (
    <WorkGroupViewCtx value={groupView}>
      <WorkLogList>
        <LegendList
          ref={listRef}
          data={entries}
          extraData={listExtraData}
          keyExtractor={workEntryKey}
          renderItem={renderEntry}
          estimatedItemSize={compactWorkEntryHeight}
          drawDistance={240}
          recycleItems
          {...(initialScrollIndex ? { initialScrollIndex } : {})}
          maintainScrollAtEnd={
            appendState.follow ? { animated: false, on: { dataChange: true } } : false
          }
          maintainScrollAtEndThreshold={1 / Math.max(1, fades.viewportHeight)}
          // Measure the restored row even when an intra-row offset puts its
          // estimated bounds outside the list's small bootstrap render window.
          {...(restoringPosition && initialScrollIndex
            ? { alwaysRender: { indices: [initialScrollIndex.index] } }
            : {})}
          maintainVisibleContentPosition
          onLoad={handleLoad}
          onScroll={handleScroll}
          onLayout={updateScrollFades}
          onItemSizeChanged={updateExpandedContentHeight}
          tabIndex={0}
          role="region"
          aria-label={t("threadView.toolCalls")}
          data-tool-group-scroll
          style={{ maxHeight: `calc(min(18rem, 50dvh) + ${expandedContentHeight}px)` }}
          className={cn(
            "scrollbar-gutter-stable scroll-py-6 overflow-x-hidden rounded-md focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70",
            getVirtualizedScrollFadeClassName(fades),
          )}
        />
      </WorkLogList>
    </WorkGroupViewCtx>
  );
}

const workEntryKey = (entry: TimelineWorkEntry) => entry.id;

/** A catalog template with its {duration} filled by a live element, in the language's own word order. */
function withDuration(template: string, duration: ReactNode): ReactNode {
  const at = template.indexOf("{duration}");
  if (at < 0) return template;
  return (
    <>
      {template.slice(0, at)}
      {duration}
      {template.slice(at + "{duration}".length)}
    </>
  );
}

export function WorkingTimelineRow({ row }: { row: Extract<TimelineRow, { kind: "working" }> }) {
  const { isCompacting, isPreparingWorktree, backgroundWorktreeSetup } =
    use(TimelineRowActivityCtx);
  const webT = useWebT();
  const compacting = row.compacting === true || isCompacting;
  const shimmerEligible = isPreparingWorktree || compacting;
  const shimmer = useWebWorkShimmerTurn(shimmerEligible, 3);
  const label = isPreparingWorktree ? (
    webT("timeline.settingUpWorktree")
  ) : compacting ? (
    <CompactingLabel createdAt={row.createdAt} />
  ) : row.createdAt ? (
    withDuration(webT("timeline.workingFor"), <WorkingTimer createdAt={row.createdAt} />)
  ) : (
    webT("timeline.working")
  );
  return (
    <div className="border-b border-border/60 pb-2 pt-1">
      <div className="flex h-6 min-w-0 items-baseline gap-2 px-1 text-work-log text-secondary-label tabular-nums">
        <span
          ref={shimmer ? observeVisibleAnimation : undefined}
          className="relative shrink-0 overflow-hidden whitespace-nowrap"
        >
          {label}
          {shimmer ? <ActivityShimmerOverlay>{label}</ActivityShimmerOverlay> : null}
        </span>
        {backgroundWorktreeSetup ? (
          <BackgroundWorktreeSetupChip snapshot={backgroundWorktreeSetup} />
        ) : null}
      </div>
      {row.survivingRestartNotice ? (
        <div className="px-1 text-work-log text-secondary-label">{row.survivingRestartNotice}</div>
      ) : null}
    </div>
  );
}

function BackgroundWorktreeSetupChip({ snapshot }: { snapshot: WorktreeSetupSnapshot }) {
  const t = useWebT();
  const ctx = use(TimelineRowCtx);
  const terminalId = snapshot.setupScript?.terminalId ?? null;
  const openTerminal = ctx.onOpenWorktreeSetupTerminal;
  const onOpenTerminal = openTerminal && terminalId ? () => openTerminal(terminalId) : null;
  const scriptName = snapshot.setupScript?.name ?? t("threadView.setupScript");
  return (
    <Popover>
      <PopoverTrigger
        render={
          <Button
            variant="ghost-muted"
            size="micro"
            className="ml-auto min-w-0 shrink-0"
            aria-label={t("threadView.backgroundSetupRunning", { name: scriptName })}
          />
        }
      >
        <Spinner className="size-3 shrink-0" />
        <span className="truncate">{t("threadView.backgroundSetup")}</span>
      </PopoverTrigger>
      <PopoverPopup side="bottom" align="end" width="lg" padding="compact">
        <WorktreeSetupCard
          snapshot={snapshot}
          embedded
          onCancel={null}
          onWorkLocally={null}
          onOpenTerminal={onOpenTerminal}
        />
      </PopoverPopup>
    </Popover>
  );
}

function CompactingLabel({ createdAt }: { createdAt: string | null }) {
  const webT = useWebT();
  return (
    <span className="inline-flex items-center gap-1.5">
      <Minimize2Icon aria-hidden="true" className="size-3" />
      {createdAt ? (
        <span>{withDuration(webT("timeline.compactingFor"), <WorkingTimer createdAt={createdAt} />)}</span>
      ) : (
        webT("context.compacting")
      )}
    </span>
  );
}

export function ThinkingTimelineRow({ row }: { row: Extract<TimelineRow, { kind: "thinking" }> }) {
  const t = useWebT();
  const ctx = use(TimelineRowCtx);
  const { isCompacting, isPreparingWorktree, providerStartingLabel, liveAnswerPreview } =
    use(TimelineRowActivityCtx);
  if (isPreparingWorktree || isCompacting) {
    return (
      <div className="flex min-h-[28px] w-full max-w-full items-center">
        <WorkLogRow label="" />
      </div>
    );
  }
  const rawLabel = providerStartingLabel ?? row.label ?? liveAnswerPreview ?? t("botHome.liveThinking");
  const activity = (
    <LiveActivityRow
      label={rawLabel}
      iconName="brain"
      active
      shimmer
      shimmerRank={2}
    />
  );
  const { groupId } = row;
  if (groupId === undefined) {
    return <div className="flex min-h-[28px] w-full max-w-full items-center">{activity}</div>;
  }
  return (
    <button
      type="button"
      className="group/live-work flex min-h-[28px] w-full max-w-full cursor-pointer items-center rounded-md text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
      aria-expanded={row.expanded === true}
      onClick={() => ctx.onToggleWorkGroup(groupId, row.id)}
    >
      {activity}
    </button>
  );
}

function LiveActivityRow({
  label,
  iconName,
  toolIcon,
  failed = false,
  active = false,
  shimmer = false,
  shimmerRank = 1,
}: {
  label: ReactNode;
  iconName?: WorkEntryIconName;
  toolIcon?: ToolActivityIcon | undefined;
  failed?: boolean;
  active?: boolean;
  shimmer?: boolean;
  shimmerRank?: number;
}) {
  const animated = active && !failed;
  const granted = useWebWorkShimmerTurn(animated, shimmerRank);
  const showShimmer = animated && shimmer && granted;
  const shineActive = animated && !shimmer && granted;
  const baseLabel =
    !showShimmer && !shineActive && animated && typeof label === "string" ? (
      <StreamingWordReveal text={label} active />
    ) : (
      label
    );
  return (
    <div
      ref={animated && granted ? observeVisibleAnimation : undefined}
      className="relative min-h-6 w-fit max-w-full min-w-0 overflow-hidden rounded-md text-work-log"
    >
      <LiveActivityContent
        label={baseLabel}
        iconName={iconName}
        toolIcon={toolIcon}
        failed={failed}
        announceFailure={failed}
        active={animated && !shimmer && granted}
      />
      {showShimmer ? (
        <ActivityShimmerOverlay>
          <LiveActivityContent label={label} iconName={iconName} toolIcon={toolIcon} highlighted />
        </ActivityShimmerOverlay>
      ) : null}
    </div>
  );
}

function LiveActivityContent({
  label,
  iconName,
  toolIcon,
  failed = false,
  announceFailure = false,
  active = false,
  highlighted = false,
}: {
  label: ReactNode;
  iconName: WorkEntryIconName | undefined;
  toolIcon?: ToolActivityIcon | undefined;
  failed?: boolean;
  announceFailure?: boolean;
  active?: boolean;
  highlighted?: boolean;
}) {
  const t = useWebT();
  const showTrailingFailureMark =
    failed && iconName !== undefined && !toolIconAcceptsTint(toolIcon);

  return (
    <WorkLogRow
      icon={
        iconName ? (
          <span
            className={cn(
              "flex size-4 items-center justify-center",
              failed
                ? failedToolIconClassName
                : highlighted
                  ? "text-foreground"
                  : "text-icon-muted",
              active && !failed && "work-log-active-glyph",
            )}
            role={announceFailure ? "img" : undefined}
            aria-label={announceFailure ? t("threadView.toolCallFailed") : undefined}
          >
            <ToolActivityIconView
              icon={toolIcon}
              fallbackName={iconName}
              className={WORK_LOG_GLYPH_CLASS}
              muted={!highlighted}
            />
          </span>
        ) : null
      }
      label={
        <span
          className={cn(
            "block truncate",
            highlighted && "text-foreground",
          )}
        >
          {label}
        </span>
      }
      trailing={
        showTrailingFailureMark ? (
          <XIcon aria-hidden className={cn("size-3 shrink-0", failedToolIconClassName)} />
        ) : null
      }
    />
  );
}

export function LiveWorkEntryTimelineRow({
  row,
}: {
  row: Extract<TimelineRow, { kind: "work-live" }>;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const ctx = use(TimelineRowCtx);
  const threadTarget = useThreadReadTarget(row.entry, ctx.activeThreadEnvironmentId);
  const questionHeading = row.entry.questionAnswer
    ? getQuestionTextPreview(row.entry.questionAnswer)
    : "";
  const sharedLabel = liveWorkEntryLabel(row.entry, ctx.workspaceRoot, row.active, locale);
  const label = questionHeading || localizeWorkLabel(sharedLabel, locale);
  const threadLabel = questionHeading ? null : threadReadLabel(sharedLabel, threadTarget, locale);

  const failed = workEntryDisplayIndicatesToolFailure(row.entry);
  const thoughtLine =
    row.thought && !row.expanded
      ? liveThoughtLine(sliceThoughtPreviewSource(row.thought.detail ?? ""))
      : "";
  const thoughtIsStatus = thoughtLine !== "" && row.entry === row.thought;

  return (
    <div
      role="button"
      tabIndex={0}
      className={cn(
        "group/live-work flex w-full max-w-full cursor-pointer rounded-md text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70",
        thoughtLine ? "flex-col items-start" : "min-h-6 items-center",
      )}
      aria-label={
        failed
          ? t("threadView.toolCallFailedAfter", { label: `${thoughtLine ? `${thoughtLine} ` : ""}${threadLabel?.text ?? label}` })
          : undefined
      }
      aria-expanded={row.expanded}
      onClick={(event) => {
        if (!isSelectionClick(event)) ctx.onToggleWorkGroup(row.groupId, row.id);
      }}
      onKeyDown={(event) => {
        if (event.target !== event.currentTarget || event.repeat || isImeComposingEvent(event)) return;
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          ctx.onToggleWorkGroup(row.groupId, row.id);
        }
      }}
    >
      {thoughtLine ? (
        <WorkLogRow
          icon={
            <span className="flex size-4 items-center justify-center text-icon-muted">
              <ToolActivityIconView
                icon={undefined}
                fallbackName="brain"
                className={WORK_LOG_GLYPH_CLASS}
                muted
              />
            </span>
          }
          label={
            <span className="line-clamp-4">
              <ChatMarkdown
                inline
                text={thoughtLine}
                cwd={ctx.markdownCwd}
                parseRawHtml={false}
                extraRemarkPlugins={thoughtPreviewPluginsFor(t("ux.runtime.summary.thought.one"))}
              />
            </span>
          }
          wrapLabel
        />
      ) : null}
      <LiveActivityRow
        label={
          thoughtIsStatus ? (
            row.active ? (
              t("botHome.liveThinking")
            ) : (
              t("ux.runtime.summary.thought.one")
            )
          ) : row.entry.questionAnswer && hasQuestionAnswer(row.entry.questionAnswer) ? (
            <span className="flex min-w-0 gap-1.5">
              <span className="min-w-0 truncate">{label}</span>
              <span className="min-w-0 truncate text-foreground">
                {getQuestionAnswerPreview(row.entry.questionAnswer)}
              </span>
            </span>
          ) : row.entry.itemType === "reasoning" ? (
            <ChatMarkdown
              inline
              text={sliceThoughtPreviewSource(row.entry.detail ?? label)}
              cwd={ctx.markdownCwd}
              parseRawHtml={false}
              extraRemarkPlugins={row.active ? thoughtPreviewPluginsFor(t("botHome.liveThinking")) : thoughtPreviewPluginsFor(t("ux.runtime.summary.thought.one"))}
            />
          ) : threadLabel ? (
            <ThreadReadLabel
              label={threadLabel}
              environmentId={ctx.activeThreadEnvironmentId}
              linked={false}
            />
          ) : (
            label
          )
        }
        iconName={workEntryIconName(row.entry)}
        toolIcon={row.entry.toolIcon ?? row.entry.toolSource?.icon}
        failed={failed}
        active={row.active}
      />
    </div>
  );
}

export function WorkGroupToggleTimelineRow({
  row,
}: {
  row: Extract<TimelineRow, { kind: "work-toggle" }>;
}) {
  const ctx = use(TimelineRowCtx);
  const locale = useWebLocale();
  return (
    <WorkGroupHeader
      label={localizeWorkLabel(row.summary, locale)}
      iconName={row.summaryToolIcon ?? row.toolSurface ?? toolGroupSummaryIconName(row.summaryKind)}
      toolIcon={row.toolIcon}
      failed={row.hasFailure}
      lineCounts={row.lineCounts}
      durationMs={row.durationMs}
      expanded={row.expanded}
      createdAt={row.createdAt}
      timestampFormat={ctx.timestampFormat}
      onToggle={() => ctx.onToggleWorkGroup(row.groupId, row.id)}
    />
  );
}

function WorkGroupHeader(props: {
  label: string;
  iconName: WorkEntryIconName;
  toolIcon?: ToolActivityIcon | undefined;
  failed?: boolean | undefined;
  active?: boolean | undefined;
  lineCounts?: WorkLogLineCounts | undefined;
  durationMs?: number | undefined;
  expanded: boolean;
  createdAt: string;
  timestampFormat: TimestampFormat;
  onToggle: () => void;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const shimmerGranted = useWebWorkShimmerTurn(Boolean(props.active && !props.failed), 0);
  const durationLabel = formatWorkLogDuration(props.durationMs, locale);
  const accessibleLabel = props.lineCounts
    ? `${props.label}, ${lineCountsAccessibleText(props.lineCounts)}`
    : props.label;
  return (
    <WorkLogButton
      ref={shimmerGranted ? observeVisibleAnimation : undefined}
      aria-label={props.failed ? t("threadView.toolCallFailedAfter", { label: accessibleLabel }) : accessibleLabel}
      aria-expanded={props.expanded}
      onClick={props.onToggle}
      icon={
        <span
          className={cn(
            "flex size-4 items-center justify-center text-icon-muted",
            shimmerGranted && "work-log-active-glyph",
          )}
        >
          <ToolActivityIconView
            icon={props.toolIcon}
            fallbackName={props.iconName}
            className={WORK_LOG_GLYPH_CLASS}
            muted
          />
        </span>
      }
      label={
        props.lineCounts ? (
          <span className="flex min-w-0 items-baseline gap-1.5">
            <span className="min-w-0 truncate">{props.label}</span>
            <WorkLogLineCountsLabel counts={props.lineCounts} />
          </span>
        ) : (
          <span className="block truncate">{props.label}</span>
        )
      }
      trailing={
        <span className="work-log-trailing">
          {durationLabel ? (
            <span data-work-duration className="work-log-duration">
              {durationLabel}
            </span>
          ) : null}
          <TimelineRowTimestamp
            createdAt={props.createdAt}
            timestampFormat={props.timestampFormat}
            alwaysVisible
            className="me-0"
          />
          <span data-work-chevron className="work-log-chevron" aria-hidden>
            <ChevronRightIcon
              className={cn(
                "size-3 shrink-0 text-icon-muted transition-transform duration-200",
                props.expanded
                  ? "rotate-90 opacity-70"
                  : "opacity-55 group-hover/timeline-row:opacity-85 group-focus-within/timeline-row:opacity-85",
              )}
            />
          </span>
        </span>
      }
    />
  );
}

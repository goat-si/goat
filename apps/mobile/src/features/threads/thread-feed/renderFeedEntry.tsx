import { RunFoldWorking } from "../RunFoldWorking";
import { compactionLabel } from "../threadFeedPresentationHelpers";
import { HumanHandoffCard } from "../HumanHandoffCard";
import { AssistantMarkdownContent } from "../AssistantMarkdownContent";
import { ThreadContextDivider } from "../thread-context-divider";
import { ThreadHandoffRow } from "../thread-handoff-row";
import { ThreadGuestPendingMessage } from "../ThreadGuestShareBar";
import { SecretRequestCard } from "../SecretRequestCard";
import { WorktreeSetupFoldChip } from "../worktree-setup-card";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { TurnDiffStat } from "../TurnDiffStat";
import { View } from "react-native";
import {
  isContextCompactionActivityGroup,
  isContextHandoffActivityGroup,
  isSecretRequestActivityGroup,
} from "../../../lib/threadActivity";
import { ThreadWorkGroupToggle, ThreadThinkingRow, ThreadWorkLog } from "../thread-work-log";
import type { ThreadFeedRow } from "../pending-thread-feed";
import { ThreadHtmlRender } from "../HtmlRenderWebView";
import { ThreadMcpApp } from "../McpAppWebView";
import {
  MarkdownImageAvailableWidthContext,
  ThreadMarkdownImage,
  ThreadMarkdownImageView,
} from "../ThreadMarkdownImage";
import { MobileMediaGenCard } from "../../media-gen/MobileMediaGenCard";
import { TURN_FOLD_HEIGHT, VIEWED_IMAGE_GAP } from "./constants";
import { MessageAttachmentList } from "./MessageAttachments";
import { renderMessageEntry } from "./renderMessageEntry";
import { RunFoldButton } from "./RunFoldButton";
import type { FeedEntryRenderProps } from "./types";

export function renderFeedEntry(
  info: { item: ThreadFeedRow; index: number },
  props: FeedEntryRenderProps,
) {
  const entry = info.item;
  const { markdownStyles, iconSubtleColor, userBubbleColor } = props;

  if (entry.type === "guest-pending") {
    return (
      <ThreadGuestPendingMessage
        threadRef={scopeThreadRef(props.environmentId, props.threadId)}
        guestName={entry.guestName}
        message={entry.message}
        bubbleMaxWidth={props.duoColumns ? "85%" : props.userBubbleMaxWidth}
        renderAttachments={(attachments) => (
          <MessageAttachmentList
            attachments={attachments}
            environmentId={props.environmentId}
            onPressPreview={props.onPressPreview}
            onPlaybackStart={props.onPlaybackStart}
          />
        )}
      />
    );
  }

  if (entry.type === "pending-fold") {
    return (
      <View
        className="mb-1 border-b border-border-subtle px-2"
        style={{ height: TURN_FOLD_HEIGHT }}
      />
    );
  }

  if (entry.type === "run-fold") {
    return (
      <View className="mb-1 flex-row items-center border-b border-border-subtle px-2">
        {entry.workingSince ? (
          <RunFoldWorking
            startedAt={entry.workingSince}
            minHeight={Math.max(TURN_FOLD_HEIGHT - 3.5, props.workRowSizing.estimatedRowHeight)}
          />
        ) : (
          <RunFoldButton
            key={entry.id}
            entry={entry}
            environmentId={props.environmentId}
            threadId={props.threadId}
            onToggle={props.onToggleTurnFold}
            rowSizing={props.workRowSizing}
            iconColor={iconSubtleColor}
          />
        )}
        {props.worktreeSetup && entry.id === props.setupFoldRowId ? (
          <WorktreeSetupFoldChip
            {...props.worktreeSetup}
            detailsOpen={props.setupDetailsOpen}
            onOpenDetails={props.onOpenSetupDetails}
          />
        ) : null}
        {entry.checkpointSummary ? (
          <TurnDiffStat
            checkpoint={entry.checkpointSummary}
            onOpenTurnDiff={props.onOpenTurnDiff}
          />
        ) : null}
      </View>
    );
  }

  if (entry.type === "thinking") {
    return (
      <ThreadThinkingRow
        rowSizing={props.workRowSizing}
        iconSubtleColor={iconSubtleColor}
        providerStartingLabel={entry.providerStartingLabel}
      />
    );
  }

  if (entry.type === "html-render") {
    return (
      <ThreadHtmlRender
        slotId={entry.id}
        environmentId={props.environmentId}
        threadId={props.threadId}
        render={entry.render}
        frameWidth={props.contentWidth}
        iconColor={iconSubtleColor}
      />
    );
  }

  if (entry.type === "sent-message") {
    return (
      <View className="mb-1 px-1">
        <MarkdownImageAvailableWidthContext value={props.markdownContentWidth}>
          <AssistantMarkdownContent
            markdown={entry.text}
            environmentId={props.environmentId}
            markdownStyles={markdownStyles.assistant}
            linkHandlers={props.markdownLinkHandlers}
            onUseArtifactTemplate={props.onUseArtifactTemplate}
            renderImage={props.renderMarkdownImage}
            skills={props.skills}
          />
        </MarkdownImageAvailableWidthContext>
      </View>
    );
  }

  if (entry.type === "viewed-images") {
    const toolImages = entry.toolImages ?? [];
    const totalCount = entry.images.length + toolImages.length;
    const thumbnailWidth =
      totalCount === 1
        ? Math.min(props.contentWidth, 260)
        : Math.floor((props.contentWidth - VIEWED_IMAGE_GAP) / 2);
    return (
      <View className="flex-row flex-wrap pb-2" style={{ gap: VIEWED_IMAGE_GAP }}>
        {entry.images.map(({ path, pending }) => (
          <View key={path} style={{ width: thumbnailWidth }}>
            {pending ? (
              // The running Read may not have written the file yet, so hold its frame unrequested.
              <ThreadMarkdownImageView
                uri={null}
                sourceKey={path}
                unavailable={false}
                alt={null}
                onPressPreview={props.onPressPreview}
              />
            ) : (
              props.renderViewedImage({ href: path, alt: null, title: null })
            )}
          </View>
        ))}
        {toolImages.map((img) =>
          img.mediaGen ? (
            <View
              key={`tool-media-gen:${img.threadId}:${img.itemId}:${img.index}`}
              style={{ width: props.contentWidth }}
            >
              <MobileMediaGenCard
                environmentId={props.environmentId}
                threadId={img.threadId}
                itemId={img.itemId}
                index={img.index}
                label={img.label}
                data={img.mediaGen}
                onPressPreview={props.onPressPreview}
                onPlaybackStart={props.onPlaybackStart}
              />
            </View>
          ) : (
            <View
              key={`tool-image:${img.threadId}:${img.itemId}:${img.index}`}
              style={{ width: thumbnailWidth }}
            >
              <ThreadMarkdownImage
                environmentId={props.environmentId}
                resource={{
                  _tag: "tool-output-image",
                  threadId: img.threadId,
                  itemId: img.itemId,
                  index: img.index,
                }}
                alt={img.label}
                onPressPreview={props.onPressPreview}
              />
            </View>
          ),
        )}
      </View>
    );
  }

  if (entry.type === "mcp-app") {
    return (
      <ThreadMcpApp
        key={entry.app.attachmentId}
        environmentId={props.environmentId}
        threadId={entry.sourceThreadId}
        conversationThreadId={props.threadId}
        itemId={entry.itemId}
        revision={entry.revision}
        app={entry.app}
        width={props.contentWidth}
      />
    );
  }

  if (entry.type === "work-toggle") {
    return (
      <ThreadWorkGroupToggle
        environmentId={props.environmentId}
        rowSizing={props.workRowSizing}
        expanded={entry.expanded}
        hiddenCount={entry.hiddenCount}
        iconSubtleColor={iconSubtleColor}
        summary={entry.summary}
        summaryKind={entry.summaryKind}
        themeAppearance={props.themeAppearance}
        toolSurface={entry.toolSurface}
        toolIcon={entry.toolIcon}
        summaryToolIcon={entry.summaryToolIcon}
        hasFailure={entry.hasFailure}
        lineCounts={entry.checkpointSummary ? undefined : entry.lineCounts}
        shimmer={entry.shimmer}
        thought={entry.thought}
        detailRef={props.detailRef}
        liveThoughtItem={entry.liveThoughtItem}
        trailing={
          entry.checkpointSummary ? (
            <TurnDiffStat
              checkpoint={entry.checkpointSummary}
              onOpenTurnDiff={props.onOpenTurnDiff}
            />
          ) : null
        }
        onToggle={() => props.onToggleWorkGroup(entry.groupId, entry.id)}
      />
    );
  }

  if (entry.type === "activity-group" && isContextHandoffActivityGroup(entry)) {
    return (
      <ThreadHandoffRow
        environmentId={props.environmentId}
        projectedItem={entry.activities[0]!.projectedItem}
        iconColor={iconSubtleColor}
        surfaceColor={props.screenColor}
      />
    );
  }

  if (entry.type === "activity-group" && isSecretRequestActivityGroup(entry)) {
    const projected = entry.activities[0]!.projectedItem;
    if (projected.item.type === "human_handoff")
      return (
        <HumanHandoffCard
          environmentId={props.environmentId}
          handoff={projected.item.handoff}
          inherited={projected.visibility !== "local"}
          offline={props.offline}
        />
      );
    return (
      <SecretRequestCard
        environmentId={props.environmentId}
        projectedItem={entry.activities[0]!.projectedItem}
        iconColor={iconSubtleColor}
      />
    );
  }

  if (entry.type === "activity-group" && isContextCompactionActivityGroup(entry)) {
    const label = entry.activities[0]!.summary;
    const item = entry.activities[0]!.projectedItem.item;
    const active =
      props.unsettledTurnId !== null &&
      entry.runId === props.unsettledTurnId &&
      item.status === "running";
    const labels = props.compactionLabelsByEntryId.get(entry.id);
    const failure =
      item.type === "compaction" && item.status === "failed" ? item.summary?.trim() : undefined;
    return (
      <ThreadContextDivider
        label={
          failure
            ? `${label} · ${failure}`
            : active && labels
              ? labels.compacting
              : compactionLabel(label, labels?.title)
        }
        icon={
          item.status === "failed" ? "exclamationmark.circle" : "arrow.down.right.and.arrow.up.left"
        }
        iconColor={iconSubtleColor}
        active={active}
        failed={item.status === "failed"}
      />
    );
  }

  if (entry.type === "message") return renderMessageEntry(entry, props);

  return (
    <ThreadWorkLog
      key={`${entry.id}:${props.workRowSizing.textSizeKey}`}
      activities={entry.activities}
      continuesWorkLog={entry.continuesWorkLog}
      environmentId={props.environmentId}
      threadId={props.threadId}
      detailRef={props.detailRef}
      workspaceRoot={props.workspaceRoot}
      anchorKey={entry.id}
      copiedRowId={props.copiedRowId}
      expandedRows={props.expandedWorkRows}
      rowSizing={props.workRowSizing}
      scrollPositions={props.workGroupScrollPositions}
      iconSubtleColor={iconSubtleColor}
      edgeFadeColor={props.screenColor}
      themeAppearance={props.themeAppearance}
      onCopyRow={props.onCopyWorkRow}
      onToggleRow={props.onToggleWorkRow}
      renderImage={props.renderViewedImage}
      renderReasoning={props.renderReasoning}
      onPressPreview={props.onPressPreview}
    />
  );
}

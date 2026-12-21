import { CollapsibleUserMessageBody } from "../CollapsibleUserMessageBody";
import { UserMessageVideo } from "../UserMessageVideo";
import { MessageAttachmentUnknown } from "../MessageAttachmentUnknown";
import { rememberSentImage, sentImageHandoff } from "../../../lib/sentImageHandoff";
import {
  isFileAttachment,
  isFreshTimestamp,
  isImageAttachment,
} from "../threadFeedPresentationHelpers";
import { LiveAssistantMarkdownContent } from "../LiveAssistantMarkdownContent";
import { ThreadContextDivider } from "../thread-context-divider";
import { StandingInstructionsRow } from "../standing-instructions-row";
import { GuestBubbleTint, GuestMessageName } from "../guestMessageStyle";
import {
  IDLE_COMPACTING_LABELS,
  resolveUserMessagePresentation,
} from "@goat2/client-runtime/user-message";
import { assistantReplyStatusBadge } from "@goat2/client-runtime/state/thread-workflows";
import { idleCompactionOf } from "@goat2/contracts";
import { renderAssistantCitationsAsText } from "@goat2/shared/assistantCitations";
import {
  collectComposerContextReferences,
  replaceComposerContextReferences,
} from "@goat2/shared/composerContextReferences";
import { writeComposerContextClipboard } from "../../../lib/composerContextClipboard";
import { videoMimeType } from "@goat2/client/video-mime";
import { SymbolView } from "../../../components/ui/AppSymbol";
import { TurnDiffStat } from "../TurnDiffStat";
import { Image, Pressable, View, type ColorValue } from "react-native";
import { composerImageGallery } from "../../../lib/composerImageGallery";
import Animated, { FadeIn, FadeInUp } from "react-native-reanimated";
import { hasWideMarkdownBlock } from "../../../lib/wideMarkdownBlocks";
import { AppText as Text } from "../../../components/ui/AppText";
import { localizeThreadStatus } from "../../../components/ui/statusLabels";
import { useSafeGT } from "../../../i18n/safeGT";
import { CopyTextButton } from "../CopyTextButton";
import { UserMessageCopyButton } from "../UserMessageCopyButton";
import { PendingMessageWaitReason } from "../PendingMessageWaitReason";
import { cn } from "../../../lib/cn";
import { TurnThreadCards } from "../TurnThreadCards";
import { TurnArtifactCards } from "../turnArtifactCards";
import { isCompactionCommandFeedEntry, type ThreadFeedRow } from "../pending-thread-feed";
import { MessageAttachmentImage } from "../MessageAttachmentImage";
import { MessageImageCollage } from "../MessageImageCollage";
import { ThreadWorkflowOpening } from "../thread-workflow-opening";
import { ReadResponseButton } from "../AssistantReader";
import { canReadResponse } from "./assistantReader";
import { AssistantForkButton } from "../AssistantForkButton";
import { resolveUserMessageIntentBadge } from "../userMessageIntentBadge";
import { MarkdownImageAvailableWidthContext } from "../ThreadMarkdownImage";
import { USER_BUBBLE_HORIZONTAL_PADDING, WIDE_MARKDOWN_BLOCK_OPTIONS } from "./constants";
import { MessageAttachmentFile, MessageAttachmentList } from "./MessageAttachments";
import { ThreadAutomationMessageRow } from "./ThreadAutomationMessageRow";
import { PrWatchEventRow } from "./PrWatchEventRow";
import { BoardWakeEventRow } from "./BoardWakeEventRow";
import { InternalSystemMessageRow } from "./InternalSystemMessageRow";
import { isBoardWakeText } from "../../../lib/threadBoardEntry";
import {
  classifyMobileInternalTurn,
  isSuppressedMobileAssistantMessage,
  sanitizeMobileAssistantText,
  stripMobileInternalEnvelope,
} from "../../../lib/mobileInternalTurnNotice";
import { parsePrWatchWake } from "@goat2/client";
import type { FeedEntryRenderProps } from "./types";
import { UserMessageContent } from "./UserMessageContent";
import { parseRemoteReports } from "@goat2/client/remote-reports";
import { RemoteReportCard } from "../RemoteReportCard";

export function renderMessageEntry(
  entry: Extract<ThreadFeedRow, { type: "message" }>,
  props: FeedEntryRenderProps,
) {
  const { markdownStyles, iconSubtleColor, userBubbleColor } = props;
  const { message } = entry;
  const isUser = message.role === "user";
  const presentation = resolveUserMessagePresentation(message);
  const renderedText = renderAssistantCitationsAsText(presentation.text);
  const styles = isUser ? markdownStyles.user : markdownStyles.assistant;
  const timestampLabel = props.formatMessageTime(isUser ? message.createdAt : message.updatedAt);
  const attachments = message.attachments ?? [];
  const hasReviewCommentContext = presentation.text.includes("<review_comment");
  // Android does not reposition children after maxWidth clamps bubbles; definite width prevents wide-block overlap.
  const hasWideBlock = hasWideMarkdownBlock(renderedText, WIDE_MARKDOWN_BLOCK_OPTIONS);
  const assistantTurnStillInProgress =
    message.role === "assistant" &&
    props.unsettledTurnId !== null &&
    message.runId === props.unsettledTurnId;
  const showAssistantMeta =
    message.role === "assistant" &&
    props.terminalAssistantMessageIds.has(message.id) &&
    !assistantTurnStillInProgress &&
    !message.streaming;
  const statusBadge =
    message.role === "assistant" && !message.streaming
      ? assistantReplyStatusBadge(message.projectedItem, showAssistantMeta)
      : null;

  if (isUser && props.workflowOpening?.messageId === message.id) {
    return (
      <ThreadWorkflowOpening
        environmentId={props.environmentId}
        threadId={props.threadId}
        opening={props.workflowOpening}
      />
    );
  }
  if (isCompactionCommandFeedEntry(entry)) {
    // Stands in for the compaction item until the provider reports it.
    const active = props.unsettledTurnId !== null && message.runId === props.unsettledTurnId;
    const reason = idleCompactionOf(message);
    return (
      <ThreadContextDivider
        label={
          !active
            ? "Context compaction"
            : reason === undefined
              ? "Compacting context"
              : IDLE_COMPACTING_LABELS[reason]
        }
        icon="arrow.down.right.and.arrow.up.left"
        iconColor={iconSubtleColor}
        active={active}
      />
    );
  }
  // A pull request watch update is GOAT's own event, never a person's message (goat2-host-core core/pr_watch.rs). Only
  // a message GOAT created is read: a person's message that quotes the host's words stays theirs.
  const prWatchWake = isUser && message.createdBy === "system" ? parsePrWatchWake(message.text) : null;
  if (prWatchWake !== null) {
    const rowId = `pr-watch:${message.id}`;
    return (
      <PrWatchEventRow
        wake={prWatchWake}
        timestampLabel={timestampLabel}
        expanded={props.expandedWorkRows[rowId] ?? false}
        onToggle={() => props.onToggleWorkRow(rowId, entry.id)}
        onOpenLink={props.markdownLinkHandlers.onLinkPress}
        iconSubtleColor={iconSubtleColor}
      />
    );
  }
  // A board wake is GOAT's own input too (same rule as PR watch): a quiet row that opens the Board, never a bubble.
  if (isUser && message.createdBy === "system" && isBoardWakeText(message.text)) {
    return (
      <BoardWakeEventRow
        environmentId={props.environmentId}
        threadId={props.threadId}
        text={message.text}
        timestampLabel={timestampLabel}
        iconSubtleColor={iconSubtleColor}
      />
    );
  }
  if (isUser && presentation.attribution === "automation") {
    const rowId = `automation:${message.id}`;
    return (
      <ThreadAutomationMessageRow
        environmentId={props.environmentId}
        threadId={props.threadId}
        text={presentation.text}
        context={message.context}
        scheduledTaskId={presentation.scheduledTaskId}
        timestampLabel={timestampLabel}
        expanded={props.expandedWorkRows[rowId] ?? false}
        onToggle={() => props.onToggleWorkRow(rowId, entry.id)}
        bubbleColor={userBubbleColor}
        bubbleMaxWidth={props.duoColumns ? "85%" : props.userBubbleMaxWidth}
        contentMaxWidth={props.userBubbleMaxWidth - USER_BUBBLE_HORIZONTAL_PADDING * 2}
        iconSubtleColor={iconSubtleColor}
        markdownStyles={markdownStyles.user}
        reviewCommentColors={props.reviewCommentColors}
        skills={props.skills}
        linkHandlers={props.markdownLinkHandlers}
        renderImage={props.renderMarkdownImage}
      />
    );
  }
  // Classify internal/cross-thread/watchdog/remote_reports/runtime-note turns so none ever renders
  // as a right-aligned "sent by me" user bubble.
  const internalTurn = isUser
    ? classifyMobileInternalTurn({
        text: message.text,
        createdBy: message.createdBy,
        senderThreadId: message.senderThreadId,
        creationSource: message.creationSource,
        scheduledTaskId: presentation.scheduledTaskId,
        hasGuest: presentation.attribution === "guest",
      })
    : null;
  // A report from a thread this one launched arrives framed for the agent; the phone draws clean report cards.
  const remoteReports =
    isUser &&
    (internalTurn?.kind === "remote_reports" ||
      presentation.attribution === "agent" ||
      presentation.attribution === "t3code")
      ? parseRemoteReports(presentation.text)
      : null;
  if (remoteReports !== null) {
    return (
      <Animated.View
        className="mt-2 mb-5 gap-1.5"
        {...(isFreshTimestamp(message.createdAt) ? { entering: FadeInUp.duration(220) } : {})}
      >
        {remoteReports.reports.map((report, index) => {
          const rowId = `report:${message.id}:${index}`;
          return (
            <RemoteReportCard
              key={rowId}
              environmentId={props.environmentId}
              contextThreadId={props.threadId}
              report={report}
              expanded={props.expandedWorkRows[rowId] ?? false}
              onToggle={() => props.onToggleWorkRow(rowId, entry.id)}
              iconSubtleColor={iconSubtleColor}
              renderBody={(markdown) => (
                <UserMessageContent
                  text={markdown}
                  environmentId={props.environmentId}
                  threadId={props.threadId}
                  markdownStyles={markdownStyles.assistant}
                  reviewCommentColors={props.reviewCommentColors}
                  skills={props.skills}
                  linkHandlers={props.markdownLinkHandlers}
                  renderImage={props.renderMarkdownImage}
                />
              )}
            />
          );
        })}
        {remoteReports.outside ? (
          <Text className="px-1 text-sm text-foreground-secondary">{remoteReports.outside}</Text>
        ) : null}
      </Animated.View>
    );
  }
  if (
    isUser &&
    (internalTurn !== null ||
      presentation.attribution === "agent" ||
      presentation.attribution === "t3code")
  ) {
    const kind = internalTurn?.kind ?? "cross_thread";
    const rowId = `internal:${message.id}`;
    const expanded = props.expandedWorkRows[rowId] ?? false;
    const stripped = stripMobileInternalEnvelope(
      replaceComposerContextReferences(presentation.text, (ref) => ref.label),
    );
    const bodyText = renderAssistantCitationsAsText(stripped.body);
    return (
      <InternalSystemMessageRow
        kind={kind}
        watchdogCode={internalTurn?.watchdogCode}
        isGoatSystemAttribution={presentation.attribution === "t3code"}
        environmentId={props.environmentId}
        senderThreadId={message.senderThreadId}
        remoteSender={message.context?.remoteSender}
        summary={stripped.summary}
        copyText={stripped.body}
        timestampLabel={timestampLabel}
        expanded={expanded}
        onToggle={() => props.onToggleWorkRow(rowId, entry.id)}
        iconSubtleColor={iconSubtleColor}
        attachments={
          attachments.length > 0 ? (
            <MessageAttachmentList
              attachments={attachments}
              environmentId={props.environmentId}
              onPressPreview={props.onPressPreview}
              onPlaybackStart={props.onPlaybackStart}
            />
          ) : null
        }
        standingInstructions={
          presentation.standingInstructions ? (
            <StandingInstructionsRow block={presentation.standingInstructions} />
          ) : null
        }
        renderBody={() =>
          bodyText.trim().length > 0 ? (
            <UserMessageContent
              text={bodyText}
              environmentId={props.environmentId}
              threadId={props.threadId}
              context={message.context}
              markdownStyles={markdownStyles.assistant}
              reviewCommentColors={props.reviewCommentColors}
              skills={props.skills}
              linkHandlers={props.markdownLinkHandlers}
              renderImage={props.renderMarkdownImage}
            />
          ) : null
        }
      />
    );
  }
  if (isUser) {
    const enterAnimated = isFreshTimestamp(message.createdAt);
    const intentBadge = resolveUserMessageIntentBadge(
      message.inputIntent,
      message.projectedItem?.item.status === "pending",
    );
    const referenceIds = new Set(
      collectComposerContextReferences(message.text).map((reference) => reference.contextId),
    );
    const inlineAttachmentIds = new Set(
      message.context?.records.flatMap((record) =>
        "attachmentId" in record && referenceIds.has(record.contextId)
          ? [record.attachmentId]
          : [],
      ),
    );
    const visibleAttachments = attachments.filter(
      (attachment) => isImageAttachment(attachment) || !inlineAttachmentIds.has(attachment.id),
    );
    return (
      <Animated.View
        className="mb-5 mt-2 items-end"
        {...(enterAnimated ? { entering: FadeInUp.duration(220) } : {})}
      >
        {presentation.guestName !== undefined ? (
          <GuestMessageName name={presentation.guestName} />
        ) : null}
        <View
          className="min-w-0 rounded-[20px]"
          style={{
            backgroundColor: userBubbleColor,
            maxWidth: props.duoColumns ? "85%" : props.userBubbleMaxWidth,
            ...(hasReviewCommentContext
              ? { width: props.reviewCommentBubbleWidth }
              : hasWideBlock
                ? { width: props.duoColumns ? "85%" : props.userBubbleMaxWidth }
                : null),
          }}
        >
          {presentation.attribution === "guest" ? <GuestBubbleTint /> : null}
          <View className="gap-2 px-3.5 pb-2.5 pt-2.5">
              {entry.pendingMessage?.attachments.map((attachment, index) =>
                attachment.type === "image" && attachment.uploadedAttachmentId ? (
                  <MessageAttachmentImage
                    key={attachment.id}
                    environmentId={props.environmentId}
                    attachmentId={attachment.uploadedAttachmentId}
                    name={attachment.name}
                    mimeType={attachment.mimeType}
                    className="h-[140px] w-[180px] rounded-[14px]"
                    handoff={sentImageHandoff(
                      props.environmentId,
                      message.id,
                      index,
                      attachment.id,
                    )}
                    onImageLoad={(image) =>
                      rememberSentImage(props.environmentId, message.id, index, image)
                    }
                    onPressPreview={props.onPressPreview}
                  />
                ) : attachment.type === "image" ? (
                  <Pressable
                    key={attachment.id}
                    accessibilityRole="imagebutton"
                    accessibilityLabel={`Open ${attachment.name}`}
                    onPress={() =>
                      props.onPressPreview({
                        kind: "image",
                        name: attachment.name,
                        uri: attachment.dataUrl ?? attachment.previewUri,
                        gallery: composerImageGallery(entry.pendingMessage?.attachments ?? []),
                      })
                    }
                  >
                    <Image
                      source={{ uri: attachment.previewUri }}
                      onLoad={({ nativeEvent: { source } }) =>
                        rememberSentImage(props.environmentId, message.id, index, {
                          uri: attachment.previewUri,
                          aspectRatio: source.width / source.height,
                        })
                      }
                      style={{ width: 180, height: 140, borderRadius: 14 }}
                    />
                  </Pressable>
                ) : videoMimeType(attachment) !== null ? (
                  <UserMessageVideo
                    key={attachment.id}
                    environmentId={props.environmentId}
                    messageId={message.id}
                    index={index}
                    local={attachment}
                    uploaded={null}
                    onPlaybackStart={props.onPlaybackStart}
                  />
                ) : (
                  <MessageAttachmentUnknown key={attachment.id} name={attachment.name} />
                ),
              )}
              {/* An empty container still takes a gap, which pads every attachment-free bubble. */}
              {visibleAttachments.length > 0 ? (
                inlineAttachmentIds.size ? (
                  <View className="flex-row flex-wrap gap-2">
                    {visibleAttachments.map((attachment) => {
                      return isImageAttachment(attachment) ? (
                        <MessageAttachmentImage
                          key={attachment.id}
                          environmentId={props.environmentId}
                          attachmentId={attachment.id}
                          name={attachment.name}
                          mimeType={attachment.mimeType}
                          handoff={sentImageHandoff(
                            props.environmentId,
                            message.id,
                            attachments.indexOf(attachment),
                          )}
                          className="h-24 w-24 rounded-[14px] bg-user-bubble-foreground/15"
                          onPressPreview={props.onPressPreview}
                        />
                      ) : isFileAttachment(attachment) && videoMimeType(attachment) !== null ? (
                        <UserMessageVideo
                          key={attachment.id}
                          environmentId={props.environmentId}
                          messageId={message.id}
                          index={attachments.indexOf(attachment)}
                          local={null}
                          uploaded={attachment}
                          onPlaybackStart={props.onPlaybackStart}
                        />
                      ) : isFileAttachment(attachment) ? (
                        <MessageAttachmentFile
                          key={attachment.id}
                          environmentId={props.environmentId}
                          attachment={attachment}
                          onPressPreview={props.onPressPreview}
                          onPlaybackStart={props.onPlaybackStart}
                        />
                      ) : (
                        <MessageAttachmentUnknown key={attachment.id} name={attachment.name} />
                      );
                    })}
                  </View>
                ) : (
                  <View className="gap-2">
                    {(() => {
                      const imageItems = visibleAttachments.flatMap((attachment) =>
                        isImageAttachment(attachment)
                          ? [
                              {
                                attachment,
                                handoff: sentImageHandoff(
                                  props.environmentId,
                                  message.id,
                                  attachments.indexOf(attachment),
                                ),
                              },
                            ]
                          : [],
                      );
                      const otherAttachments = visibleAttachments.filter(
                        (attachment) => !isImageAttachment(attachment),
                      );
                      return (
                        <>
                          {imageItems.length > 0 ? (
                            <MessageImageCollage
                              environmentId={props.environmentId}
                              images={imageItems}
                              tileBackgroundClassName="bg-user-bubble-foreground/15"
                              onPressPreview={props.onPressPreview}
                            />
                          ) : null}
                          {otherAttachments.map((attachment) =>
                            isFileAttachment(attachment) && videoMimeType(attachment) !== null ? (
                              <UserMessageVideo
                                key={attachment.id}
                                environmentId={props.environmentId}
                                messageId={message.id}
                                index={attachments.indexOf(attachment)}
                                local={null}
                                uploaded={attachment}
                                onPlaybackStart={props.onPlaybackStart}
                              />
                            ) : isFileAttachment(attachment) ? (
                              <MessageAttachmentFile
                                key={attachment.id}
                                environmentId={props.environmentId}
                                attachment={attachment}
                                onPressPreview={props.onPressPreview}
                                onPlaybackStart={props.onPlaybackStart}
                              />
                            ) : (
                              <MessageAttachmentUnknown
                                key={attachment.id}
                                name={attachment.name}
                              />
                            ),
                          )}
                        </>
                      );
                    })()}
                  </View>
                )
              ) : null}
              {presentation.standingInstructions ? (
                <StandingInstructionsRow block={presentation.standingInstructions} />
              ) : null}
              {presentation.text.trim().length > 0 ? (
                <MarkdownImageAvailableWidthContext
                  value={props.userBubbleMaxWidth - USER_BUBBLE_HORIZONTAL_PADDING * 2}
                >
                  <CollapsibleUserMessageBody
                    collapsible
                    expanded={props.expandedWorkRows[`message:${message.id}`] ?? false}
                    onToggle={() => props.onToggleWorkRow(`message:${message.id}`, entry.id)}
                    bubbleColor={userBubbleColor}
                  >
                    <UserMessageContent
                      text={renderedText}
                      environmentId={props.environmentId}
                      threadId={props.threadId}
                      context={message.context}
                      markdownStyles={styles}
                      reviewCommentColors={props.reviewCommentColors}
                      skills={props.skills}
                      linkHandlers={props.markdownLinkHandlers}
                      renderImage={props.renderMarkdownImage}
                    />
                  </CollapsibleUserMessageBody>
                </MarkdownImageAvailableWidthContext>
              ) : null}
            </View>
        </View>
        <View className="mt-1 flex-row items-center justify-end gap-1 pr-0.5">
            {intentBadge ? (
              <View
                accessible
                accessibilityLabel={intentBadge.accessibilityLabel}
                className="flex-row items-center gap-1"
              >
                <SymbolView name="arrow.uturn.forward" size={12} tintColor={iconSubtleColor} />
                <Text className="font-goat-medium text-xs text-foreground-secondary">
                  {intentBadge.label}
                </Text>
              </View>
            ) : null}
            {intentBadge ? (
              <Text
                accessible={false}
                accessibilityElementsHidden
                importantForAccessibility="no"
                className="font-goat-medium text-xs text-foreground-secondary"
              >
                ·
              </Text>
            ) : null}
            <Text className="font-goat-medium text-xs tabular-nums text-foreground-secondary">
              {entry.pendingMessage && !entry.acknowledged ? <PendingLabel /> : timestampLabel}
            </Text>
            {props.onEditPendingMessage !== null &&
            entry.pendingMessage &&
            !entry.acknowledged &&
            !entry.pendingMessage.creation &&
            entry.pendingMessage.messageId !== props.dispatchingMessageId ? (
              <EditPendingMessageButton
                iconColor={iconSubtleColor}
                onPress={() => {
                  if (entry.pendingMessage && props.onEditPendingMessage) {
                    props.onEditPendingMessage(entry.pendingMessage);
                  }
                }}
              />
            ) : null}
            {presentation.text.trim().length > 0 ? (
              <UserMessageCopyButton
                text={presentation.text}
                onCopy={
                  message.context && presentation.attribution !== "guest"
                    ? () =>
                        writeComposerContextClipboard(message.text, {
                          version: 1,
                          source: { environmentId: props.environmentId, messageId: message.id },
                          records: message.context!.records,
                        })
                    : undefined
                }
                tintColor={iconSubtleColor}
              />
            ) : null}
          </View>
        {entry.pendingMessage && !entry.acknowledged ? (
          <PendingMessageWaitReason messageId={entry.pendingMessage.messageId} />
        ) : null}
      </Animated.View>
    );
  }

  if (!message.streaming && isSuppressedMobileAssistantMessage(message.text, false) && attachments.length === 0) {
    return null;
  }
  const sanitizedAssistantText = sanitizeMobileAssistantText(message.text);
  const assistantRenderedText =
    sanitizedAssistantText === message.text
      ? renderedText
      : renderAssistantCitationsAsText(sanitizedAssistantText);
  if (!message.streaming && assistantRenderedText.trim().length === 0 && attachments.length === 0) {
    return null;
  }

  const enterAnimated = isFreshTimestamp(message.createdAt);
  const responseText = showAssistantMeta
    ? sanitizeMobileAssistantText(props.turnCopyTextByTerminalId?.get(message.id) ?? assistantRenderedText)
    : null;
  return (
    <Animated.View
      className={cn(
        showAssistantMeta && !(message.runId && props.failedRunIds.has(message.runId))
          ? "mb-5 px-1"
          : "mb-1 px-1",
        hasWideBlock && "w-full",
      )}
      {...(enterAnimated ? { entering: FadeIn.duration(220) } : {})}
    >
      {message.streaming || assistantRenderedText.trim().length > 0 ? (
        <MarkdownImageAvailableWidthContext value={props.markdownContentWidth}>
          <LiveAssistantMarkdownContent
            detailRef={props.detailRef}
            projectedItem={message.projectedItem}
            fallbackText={sanitizedAssistantText}
            streaming={message.streaming}
            environmentId={props.environmentId}
            markdownStyles={styles}
            linkHandlers={props.markdownLinkHandlers}
            onUseArtifactTemplate={props.onUseArtifactTemplate}
            renderImage={props.renderMarkdownImage}
            skills={props.skills}
          />
        </MarkdownImageAvailableWidthContext>
      ) : null}
      <MessageAttachmentList
        attachments={attachments}
        environmentId={props.environmentId}
        onPressPreview={props.onPressPreview}
        onPlaybackStart={props.onPlaybackStart}
      />
      {showAssistantMeta && message.checkpointSummary ? (
        <TurnDiffStat
          checkpoint={message.checkpointSummary}
          onOpenTurnDiff={props.onOpenTurnDiff}
        />
      ) : null}
      {!showAssistantMeta && statusBadge ? (
        <View className="mt-1 flex-row">
          <AssistantStatusBadge status={statusBadge} />
        </View>
      ) : null}
      {responseText !== null ? (
        <View className="mt-1 flex-row items-center gap-1">
          {statusBadge ? <AssistantStatusBadge status={statusBadge} /> : null}
          <CopyAssistantMessageButton
            text={responseText}
            tintColor={iconSubtleColor}
            buttonSize={props.replyActionSize.button}
            iconSize={props.replyActionSize.icon}
          />
          {message.projectedItem ? (
            <AssistantForkButton
              environmentId={props.environmentId}
              iconColor={iconSubtleColor}
              buttonSize={props.replyActionSize.button}
              iconSize={props.replyActionSize.icon}
              projectedItem={message.projectedItem}
              sourceTitle={props.threadTitle}
            />
          ) : null}
          {canReadResponse(message, props.failedRunIds, responseText) ? (
            <ReadResponseButton
              key={JSON.stringify([props.environmentId, props.threadId, message.id])}
              environmentId={props.environmentId}
              text={responseText}
              tintColor={iconSubtleColor}
              buttonSize={props.replyActionSize.button}
              iconSize={props.replyActionSize.icon}
            />
          ) : null}
          <Text className="font-goat-medium text-xs tabular-nums text-foreground-secondary">
            {timestampLabel}
          </Text>
        </View>
      ) : null}
      {showAssistantMeta ? (
        <TurnThreadCards
          runId={message.runId}
          environmentId={props.environmentId}
          threadId={props.threadId}
        />
      ) : null}
      {showAssistantMeta ? <TurnArtifactCards runId={message.runId} environmentId={props.environmentId} threadId={props.threadId} /> : null}
    </Animated.View>
  );
}

function AssistantStatusBadge(props: { readonly status: string }) {
  const gt = useSafeGT();
  return (
    <View className="rounded-full border border-border px-1.5 py-0.5">
      <Text className="font-goat-medium text-2xs text-foreground-secondary">
        {localizeThreadStatus(props.status, gt)}
      </Text>
    </View>
  );
}

function PendingLabel() {
  const gt = useSafeGT();
  return <>{gt("Pending")}</>;
}

function EditPendingMessageButton(props: {
  readonly iconColor: string | ColorValue;
  readonly onPress: () => void;
}) {
  const gt = useSafeGT();
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={gt("Edit pending message")}
      hitSlop={8}
      className="size-7 items-center justify-center"
      onPress={props.onPress}
    >
      <SymbolView name="pencil" size={14} tintColor={props.iconColor} />
    </Pressable>
  );
}

function CopyAssistantMessageButton(props: {
  readonly text: string;
  readonly tintColor: string | ColorValue;
  readonly buttonSize: number;
  readonly iconSize: number;
}) {
  const gt = useSafeGT();
  return (
    <CopyTextButton
      accessibilityLabel={gt("Copy message")}
      text={props.text}
      tintColor={props.tintColor}
      buttonSize={props.buttonSize}
      iconSize={props.iconSize}
    />
  );
}

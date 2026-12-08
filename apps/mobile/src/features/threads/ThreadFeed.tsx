import { CollapsibleUserMessageBody } from "./CollapsibleUserMessageBody";
import { ThreadFeedMessageFrame } from "./ThreadFeedMessageFrame";
import { useSetupDetails } from "./use-setup-details";
import { ThreadStatusLine, type ThreadStatusLineModel } from "./thread-status-line";
import { useMarkdownStyles, type MarkdownStyleSets } from "./threadMarkdownStyles";
import { createPendingTurnAppender } from "./pending-turn-feed";
import { RunFoldWorking } from "./RunFoldWorking";
import { UserMessageVideo } from "./UserMessageVideo";
import { MessageAttachmentUnknown } from "./MessageAttachmentUnknown";
import { rememberSentImage, sentImageHandoff } from "../../lib/sentImageHandoff";
import {
  compactionLabel,
  isFileAttachment,
  isFreshTimestamp,
  isImageAttachment,
} from "./threadFeedPresentationHelpers";
import { feedHasLanded, feedHeaderHidden, resolveThreadFeedItemType } from "./thread-feed-landing";
import { useThreadFeedHistoryAndEndPin } from "./useThreadFeedHistoryAndEndPin";
import { threadFeedTailSignature, useThreadFeedReturnLanding } from "./useThreadFeedReturnLanding";
import { initialFeedViewportWidth } from "./thread-feed-initial-width";
import { worktreeSetupPresentation } from "./worktree-setup-state";
import { HumanHandoffCard } from "./HumanHandoffCard";
import type { MarkdownLinkHandlers, MarkdownStyleSet } from "./AssistantMarkdownBlocks";
import { AssistantMarkdownContent } from "./AssistantMarkdownContent";
import { LiveAssistantMarkdownContent } from "./LiveAssistantMarkdownContent";
import * as Dialog from "../../components/ui/Dialog";
import { useOpenPullRequest } from "../../native/useOpenPullRequest";
import { useWorkspaceSettledContentWidth } from "../layout/workspace-content-width";
import { ThreadMarkdownVideo, ThreadMediaVisibleContext } from "./ThreadMarkdownVideo";
import { useMarkdownImageSource } from "../../native/useMarkdownImageSource";
import {
  enrichedContextLinkCustomization,
  enrichedThreadLinkCustomization,
  withChipIcon,
} from "../../native/useEnrichedLinkVariants";
import {
  enrichedSkillDisplayName,
  enrichedSkillInstructionsPath,
  enrichedSkillReference,
} from "../../lib/enrichedLinkPresentation";
import { GOAT_CONTEXT_LINK_PROTOCOL } from "@goat/contracts/legacyT3Names";
import { ThreadContextDivider } from "./thread-context-divider";
import { StandingInstructionsRow } from "./standing-instructions-row";
import { EXPANDABLE_ROW_MIN_HEIGHT } from "./work-log-layout";
import { FeedEntryShimmerContext } from "./work-shimmer-arbiter";
import { ThreadHandoffDivider, ThreadHandoffRow } from "./thread-handoff-row";
import { GuestBubbleTint, GuestMessageName } from "./guestMessageStyle";
import { ThreadGuestPendingMessage, useThreadGuestShare } from "./ThreadGuestShareBar";
import { SecretRequestCard } from "./SecretRequestCard";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import {
  WorktreePreparingHeader,
  WorktreeSetupCard,
  WorktreeSetupDetails,
  WorktreeSetupDetailsLink,
  WorktreeSetupFoldChip,
  worktreeSetupHandedOff,
  type WorktreeSetupCardProps,
} from "./worktree-setup-card";
import * as Haptics from "expo-haptics";
import { KeyboardAwareLegendList } from "@legendapp/list/keyboard";
import { useViewabilityAmount, type LegendListRef } from "@legendapp/list/react-native";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import type { HandoffEndpoints } from "@goat/client-runtime/handoff";
import {
  IDLE_COMPACTING_LABELS,
  resolveUserMessagePresentation,
} from "@goat/client-runtime/user-message";
import type { ThreadCheckpointSummary } from "@goat/client-runtime/state/thread-checkpoints";
import { assistantReplyStatusBadge } from "@goat/client-runtime/state/thread-workflows";
import type { WorkflowOpening } from "@goat/client-runtime/state/subagentRuntime";
import {
  AuthFilesystemReadScope,
  idleCompactionOf,
  type OrchestrationMessageContext,
  ThreadId,
  type ChatAttachment,
  type ChatFileAttachment,
  type EnvironmentId,
  type MessageId,
  type RunId,
  type ScheduledTaskId,
  type ScopedThreadRef,
} from "@goat/contracts";
import type { ToolCallVisibility } from "@goat/contracts/settings";
import { renderAssistantCitationsAsText } from "@goat/shared/assistantCitations";
import { encodeComposerContextFragment } from "@goat/shared/composerContextClipboard";
import { parseThreadLinkHref } from "@goat/shared/threadLinks";
import { getMobileFleetSnapshots } from "@goat/client-runtime/goat2/fleet-interest";
import { decodeRemoteMachineThreadId } from "../../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";
import {
  resolveMobileThreadLink,
  THREAD_LINK_AMBIGUOUS,
  THREAD_LINK_UNPLACED,
} from "../../lib/mobileThreadLinks";
import {
  parseComposerContextHref,
  collectComposerContextReferences,
  replaceComposerContextReferences,
  formatComposerContextReference,
} from "@goat/shared/composerContextReferences";
import { ComposerContextSheet } from "../../components/ComposerContextSheet";
import { writeComposerContextClipboard } from "../../lib/composerContextClipboard";
import type { CodexArtifactTemplate } from "@goat/shared/codexArtifactTemplates";
import { resolveAssetUrl } from "@goat/client-runtime/state/assets";
import { formatAttachmentSize } from "@goat/client-runtime/state/attachments";
import {
  executeAtomQuery,
  settlePromise,
  squashAtomCommandFailure,
} from "@goat/client-runtime/state/runtime";
import { classifyMarkdownImageSource } from "@goat/client-runtime/markdown-images";
import {
  resolveViewedImageAsset,
  viewedImageMarkdownSource,
} from "@goat/client-runtime/work-log/presentation";
import { CHAT_LIST_ANCHOR_OFFSET, resolveChatListAnchoredEndSpace } from "@goat/shared/chatList";
import { videoMimeType } from "@goat/shared/video";
import { SymbolView } from "../../components/ui/AppSymbol";
import { TurnDiffStat } from "./TurnDiffStat";
import { HeaderHeightContext } from "@react-navigation/elements";
import { useFocusEffect, useNavigation } from "@react-navigation/native";
import { useNativeWorkspaceColumnsSupported } from "../../native/NativeWorkspaceColumns";
import { useDeviceType } from "../../native/native-layout-metrics";
import { isDuoDevice } from "../../lib/device-type";
import {
  memo,
  useCallback,
  useContext,
  useEffect,
  useEffectEvent,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  useId,
  type ComponentPropsWithRef,
  type ComponentRef,
  type ReactNode,
  type Ref,
  type RefObject,
} from "react";
import {
  Image,
  Platform,
  type LayoutChangeEvent,
  Pressable,
  StyleSheet,
  type ColorValue,
  useWindowDimensions,
  View,
} from "react-native";
import { useReduceMotionEnabled } from "../../lib/appState";
import { composerImageGallery } from "../../lib/composerImageGallery";
import { MessageImageGalleryScope } from "./MessageImageGalleryScope";
import { readMobileMediaConnection, routeMobileMediaUrl } from "../../lib/environmentMediaUri";
import { FilePreviewModal, type FilePreviewSource } from "../../components/FilePreviewModal";
import { inlineFilePreviewKind, isPdfFile } from "../../lib/filePreview";
import { ThreadInlineFilePreview } from "./ThreadInlineFilePreview";
import { PresentationSource } from "../../components/ui/NativePresentation";
import { NativeScrollViewMarker } from "../../native/NativeScrollViewMarker";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import Animated, { FadeIn, FadeInUp, type SharedValue } from "react-native-reanimated";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { IOS_NAV_BAR_HEIGHT } from "../../lib/layoutMetrics";
import { scopedThreadKey } from "../../lib/scopedEntities";
import { copyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { downloadAndShareAttachment } from "../../lib/attachmentDownload";
import { hasWideMarkdownBlock } from "../../lib/wideMarkdownBlocks";
import {
  SelectableMarkdownText,
  type MarkdownImageRenderer,
  type SelectableMarkdownSkill,
} from "../../native/SelectableMarkdownText";

import { AppText as Text } from "../../components/ui/AppText";
import {
  ThreadFeedLoadEarlierControl,
  type ThreadFeedHistoryControls,
} from "./ThreadFeedLoadEarlierControl";
export type { ThreadFeedHistoryControls } from "./ThreadFeedLoadEarlierControl";
import { ThreadFeedPlaceholder } from "./ThreadFeedPlaceholder";
import { VideoPreviewModal, type VideoPreviewSource } from "../../components/VideoPreviewModal";
import { markdownFileEmbedLabel, resolveMarkdownMediaPreview } from "../../lib/markdownMedia";
import { attachmentVideoPreviewSource } from "../../lib/videoPreviewSource";
import { CopyTextButton } from "./CopyTextButton";
import { UserMessageCopyButton } from "./UserMessageCopyButton";
import { PendingMessageWaitReason } from "./PendingMessageWaitReason";
import { getReviewSectionIdForCheckpoint } from "../review/reviewModel";
import { setReviewSelectedSectionId } from "../review/reviewState";
import { useAndroidControlSizing } from "../../components/ui/useAndroidControlSizing";
import { parseReviewCommentMessageSegments } from "../review/reviewCommentSelection";
import {
  ReviewCommentCard,
  useReviewCommentColors,
  type ReviewCommentColors,
} from "../review/ReviewCommentCard";
import { cn } from "../../lib/cn";
import {
  deriveCenteredContentHorizontalPadding,
  deriveThreadFeedInitialContentInset,
  deriveThreadWorkLogSizing,
  type LayoutVariant,
  THREAD_WORK_ROW_MIN_HEIGHT,
} from "../../lib/layout";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { PierreEntryIcon } from "../../components/PierreEntryIcon";
import { TurnThreadCards } from "./TurnThreadCards";
import {
  collectFeedTurnThreadTargets,
  createTurnThreadTargetsCache,
  knownMachinesOf,
  placeFeedTurnThread,
  TurnThreadTargetsContext,
} from "./turnThreadCards.logic";
import { resolveMarkdownLinkPresentation } from "../../lib/markdownLinks";
import {
  createThreadFeedCache,
  threadFeedCompactionLabels,
  failedFeedRunIds,
  deriveThreadFeedPresentation,
  threadFeedRunIsUnsettled,
  isContextCompactionActivityGroup,
  isContextHandoffActivityGroup,
  isSecretRequestActivityGroup,
  type ThreadFeedEntry,
  type ThreadFeedLatestRun,
  messageFoldRunId,
} from "../../lib/threadActivity";
import {
  canRetryThreadContentPresentation,
  type ThreadContentPresentation,
} from "./threadContentPresentation";
import {
  resolveThreadFeedLiveFollow,
  resolveThreadFeedReflowAnchor,
  resolveThreadFeedReflowOffset,
  resolveThreadFeedReflowScroll,
  type ThreadFeedLiveFollowEvent,
  type ThreadFeedReflowAnchor,
  type ThreadWorkGroupScrollPosition,
} from "./thread-feed-live-follow";
import {
  collapsedWorkLogHeight,
  ThreadDisclosureChevron,
  THREAD_DISCLOSURE_TRANSITION_MS,
  ThreadWorkGroupToggle,
  ThreadThinkingRow,
  ThreadWorkLog,
  WORK_GROUP_TOGGLE_HEIGHT,
} from "./thread-work-log";
import {
  appendGuestPendingMessages,
  appendPendingThreadMessages,
  isCompactionCommandFeedEntry,
  type ThreadFeedRow,
} from "./pending-thread-feed";
import type { QueuedThreadMessage } from "../../state/thread-outbox-model";
import { resolveThreadFeedFixedItemSize } from "./thread-feed-item-size";
import { nextSettleAnchorId } from "./turn-settle";
import { hasActiveStreamingFeedRow, useStreamingSettlingGuard } from "./threadStreamingPerf";
import { htmlRenderFrameHeight } from "@goat/shared/htmlRender";
import { htmlRenderRowHeight, ThreadHtmlRender } from "./HtmlRenderWebView";
import {
  getCachedWidgetHeight,
  quantizeMobileWidgetVisibilityBucket,
  ThreadWidgetVisibilityContext,
  type MobileWidgetVisibility,
} from "./widgetWebViewLru";
import { ThreadMcpApp } from "./McpAppWebView";
import { assetEnvironment } from "../../state/assets";
import { MessageAttachmentImage } from "./MessageAttachmentImage";
import { MessageImageCollage } from "./MessageImageCollage";
import { useAtomQueryRunner } from "../../state/use-atom-query-runner";
import { readEnvironmentScope, usePreparedConnection } from "../../state/session";
import { projectEnvironment } from "../../state/projects";
import { findFileLinkTarget } from "./fileLinkTarget";
import { useLiveThreadLinkLabels, useContextChipIcons } from "../../state/entities";
import { useThreadSelection } from "../../state/use-thread-selection";
import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { composerDocumentAttachmentRecord } from "../../lib/composerContext";
import * as Option from "effect/Option";
import { appAtomRegistry } from "../../state/atom-registry";
import { environmentThreadShells, threadEnvironment } from "../../state/threads";
import { ThreadWorkflowOpening, useWorkflowOpening } from "./thread-workflow-opening";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  fileRoutePathSegments,
  isAbsolutePath,
  resolveFileLinkPath,
  resolveWorkspaceFilePath,
  resolveWorkspaceRelativeFilePath,
} from "../files/filePath";
import { AssistantForkButton } from "./AssistantForkButton";
import { resolveUserMessageIntentBadge } from "./userMessageIntentBadge";
import { fileChipClipboardPath, fileChipMenu, resolveFileChipTarget } from "./fileChipMenu";
import { useFileChipShare } from "./useFileChipShare";
import { useOpenLinkedThread } from "./useOpenLinkedThread";
import {
  AgentMessageFoldHeader,
  AgentMessageSentByLabel,
  OpenSenderThreadButton,
} from "./AgentMessageFold";
import {
  MarkdownImageAvailableWidthContext,
  ThreadMarkdownImage,
  ThreadMarkdownImageUnavailable,
  ThreadMarkdownImageView,
  ThreadMarkdownDirectImage,
} from "./ThreadMarkdownImage";
import { openSettings } from "../settings/settings-navigation";
import { useMessageTimeFormatter } from "./useMessageTimeFormatter";

const WIDE_MARKDOWN_BLOCK_OPTIONS = {
  // iOS blockquotes and selectable text measure separately; definite bubble width matches UIKit's drawing width.
  includeBlockquotes: Platform.OS === "ios",
  includeOrderedLists: Platform.OS === "android",
} as const;

const TURN_FOLD_HEIGHT = EXPANDABLE_ROW_MIN_HEIGHT + 3.5;
const FEED_PADDING_TOP = 12;
const VIEWED_IMAGE_GAP = 8;
// Rows re-measure within a commit or two of a width change. LegendList also defers imperative
// scrolls for 100ms after it compensates a size change, and a deferred restore could land
// under a drag that starts meanwhile.
const FEED_REFLOW_SETTLE_MS = 200;
// A fold resizes the feed in steps about 200ms apart. Holding the place taken at the first step
// across all of them keeps a passing moment off the end from re-anchoring the rest to a row.
const FEED_REFLOW_HOLD_MS = 600;
// Rows a return landing brings into view re-measure for a few frames; follow the end until they settle.
const FEED_RETURN_HOLD_MS = 600;
const USER_BUBBLE_HORIZONTAL_PADDING = 3.5 * 3.5;
const ASSISTANT_ROW_HORIZONTAL_PADDING = 3.5;

export interface ThreadFeedHandle {
  /** A send re-arms following the end, whatever the reader had scrolled to. */
  readonly resetEndFollow: () => void;
}

export interface ThreadFeedProps {
  readonly toolCallVisibility?: ToolCallVisibility;
  readonly worktreeSetup?: WorktreeSetupCardProps | null;
  readonly worktreeSetupDetails?: WorktreeSetupCardProps | null;
  readonly preparingWorktree?: boolean;
  readonly queuedMessages: ReadonlyArray<QueuedThreadMessage>;
  readonly dispatchingMessageId: MessageId | null;
  readonly onEditPendingMessage: ((message: QueuedThreadMessage) => void) | null;
  readonly environmentId: EnvironmentId;
  /** The environment is not connected, so its handoff cards cannot be answered yet. */
  readonly offline?: boolean;
  readonly threadId: ThreadId;
  /** Null while the thread's creation is queued: reading detail then caches a not-found as deleted. */
  readonly detailRef: ScopedThreadRef | null;
  readonly threadTitle: string;
  readonly workspaceRoot?: string | null;
  readonly feed: ReadonlyArray<ThreadFeedEntry>;
  readonly pendingHandoff?: HandoffEndpoints | null;
  readonly statusLines?: ReadonlyArray<ThreadStatusLineModel>;
  readonly contentPresentation: ThreadContentPresentation;
  readonly agentLabel: string;
  readonly latestRun: ThreadFeedLatestRun | null;
  readonly activeWorkStartedAt: string | null;
  readonly runlessWorkActive?: boolean;
  readonly listRef: RefObject<LegendListRef | null>;
  readonly freeze: SharedValue<boolean>;
  readonly anchorMessageId: MessageId | null;
  /** A message to scroll to once it is in the feed; see `onJumpedToMessage`. */
  readonly jumpToMessageId?: MessageId | null;
  readonly onJumpedToMessage?: () => void;
  readonly contentInsetEndAdjustment: SharedValue<number>;
  readonly keyboardOffset: number;
  readonly sendingWithKeyboard?: boolean;
  readonly fitShortFeedToViewport?: boolean;
  readonly contentTopInset?: number;
  readonly contentBottomInset?: number;
  readonly placeholderKeyboardLift?: SharedValue<number>;
  readonly historyControls?: ThreadFeedHistoryControls;
  readonly onRetryLoad?: () => void;
  readonly contentMaxWidth?: number;
  readonly contentSideInsets?: { readonly left: number; readonly right: number };
  readonly layoutVariant?: LayoutVariant;
  readonly usesAutomaticContentInsets?: boolean;
  readonly onHeaderMaterialVisibilityChange?: (visible: boolean) => void;
  readonly onEndFollowEnabledChange?: (enabled: boolean) => void;
  /** The thread's messages are still catching up with the host (a resync after a return). */
  readonly catchingUp?: boolean;
  readonly skills?: ReadonlyArray<SelectableMarkdownSkill>;
  readonly onUseArtifactTemplate?: (template: CodexArtifactTemplate) => void;
}

function MessageAttachmentFile(props: {
  readonly environmentId: EnvironmentId;
  readonly attachment: ChatFileAttachment;
  readonly onPressPreview: (source: FilePreviewSource) => void;
  readonly onPlaybackStart: () => void;
}) {
  const sourceIdentifier = useId();
  const navigation = useNavigation();
  const { selectedThread } = useThreadSelection();
  const createAssetUrl = useAtomQueryRunner(assetEnvironment.createUrl, {
    refresh: true,
    reportFailure: false,
  });
  const preparedConnection = usePreparedConnection(props.environmentId);
  const { attachment } = props;
  const videoType = videoMimeType(attachment);
  const isPdf = isPdfFile(attachment);
  const fileTypeLabel = isPdf
    ? "PDF"
    : (attachment.name.match(/\.([a-z0-9]{1,8})$/i)?.[1]?.toUpperCase() ?? "File");
  const sizeLabel = formatAttachmentSize(attachment.sizeBytes);
  const httpBaseUrl = Option.isSome(preparedConnection)
    ? preparedConnection.value.httpBaseUrl
    : null;
  const openingRef = useRef<AbortController | null>(null);
  const [opening, setOpening] = useState(false);

  useFocusEffect(
    useCallback(() => {
      setOpening(false);
      return () => {
        openingRef.current?.abort();
        openingRef.current = null;
      };
      // oxlint-disable-next-line react/memo-dependencies -- Changing the attachment or connection cancels the previous file open even while this screen stays focused.
    }, [props.environmentId, attachment.id, httpBaseUrl]),
  );

  const shareFile = (sourceIdentifier?: string) => {
    if (httpBaseUrl === null || openingRef.current) return;
    const controller = new AbortController();
    openingRef.current = controller;
    setOpening(true);
    const finish = (message: string | null) => {
      if (message !== null && !controller.signal.aborted) {
        Dialog.alert("Could not open attachment", message);
      }
      if (openingRef.current === controller) {
        openingRef.current = null;
        setOpening(false);
      }
    };
    void (async () => {
      const result = await createAssetUrl({
        environmentId: props.environmentId,
        input: {
          resource: {
            _tag: "attachment",
            attachmentId: attachment.id,
            fileName: attachment.name,
            mimeType: attachment.mimeType,
          },
        },
      });
      if (controller.signal.aborted) return finish(null);
      if (result._tag === "Failure") {
        const error = squashAtomCommandFailure(result);
        return finish(error instanceof Error ? error.message : "The attachment is unavailable.");
      }
      const url = resolveAssetUrl(httpBaseUrl, result.value.relativeUrl);
      if (url === null) return finish("The attachment could not be opened.");
      const shared = await settlePromise(() =>
        downloadAndShareAttachment({
          url,
          attachment,
          signal: controller.signal,
          sourceIdentifier,
        }),
      );
      if (shared._tag === "Failure") {
        const error = squashAtomCommandFailure(shared);
        return finish(error instanceof Error ? error.message : "The attachment is unavailable.");
      }
      finish(null);
    })();
  };

  const openAttachment = () =>
    isPdf
      ? props.onPressPreview({
          kind: "pdf",
          name: attachment.name,
          environmentId: props.environmentId,
          resource: {
            _tag: "attachment",
            attachmentId: attachment.id,
            fileName: attachment.name,
            mimeType: "application/pdf",
          },
          sourceIdentifier,
        })
      : navigation.navigate("ThreadAttachment", {
          environmentId: String(props.environmentId),
          ...(selectedThread ? { threadId: String(selectedThread.id) } : {}),
          attachmentId: attachment.id,
          name: attachment.name,
          mimeType: attachment.mimeType,
          sizeBytes: String(attachment.sizeBytes),
        });
  const inlineKind = inlineFilePreviewKind(attachment);
  if (inlineKind) {
    return (
      <PresentationSource identifier={sourceIdentifier}>
        <ThreadInlineFilePreview
          key={attachment.id}
          source={{
            kind: "document",
            name: attachment.name,
            mimeType: attachment.mimeType,
            environmentId: props.environmentId,
            resource: {
              _tag: "attachment",
              attachmentId: attachment.id,
              fileName: attachment.name,
              mimeType: attachment.mimeType,
              disposition: "inline",
            },
          }}
          sizeBytes={attachment.sizeBytes}
          onOpen={openAttachment}
          onPlaybackStart={props.onPlaybackStart}
          onLongPress={() => shareFile(sourceIdentifier)}
        />
      </PresentationSource>
    );
  }

  if (videoType !== null) {
    return (
      <View className="my-1" style={{ width: 224, maxWidth: "100%" }}>
        <ThreadMarkdownVideo
          source={attachmentVideoPreviewSource(props.environmentId, attachment, sourceIdentifier)}
          onPlaybackStart={props.onPlaybackStart}
        />
      </View>
    );
  }

  return (
    <>
      <PresentationSource
        identifier={sourceIdentifier}
        className="my-1"
        style={{ width: 280, maxWidth: "100%" }}
      >
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`Open ${attachment.name}`}
          accessibilityValue={{ text: `${fileTypeLabel}, ${sizeLabel}` }}
          accessibilityState={{ disabled: opening || httpBaseUrl === null, busy: opening }}
          disabled={opening || httpBaseUrl === null}
          className="min-w-0 flex-row items-center gap-3 rounded-xl border border-border bg-card p-3 active:bg-subtle"
          onLongPress={() => shareFile(sourceIdentifier)}
          onPress={openAttachment}
        >
          <View className="h-12 w-10 shrink-0 items-center justify-center rounded-lg bg-subtle">
            {opening ? (
              <AppActivityIndicator size="small" />
            ) : (
              <PierreEntryIcon path={attachment.name} kind="file" size={26} />
            )}
          </View>
          <View className="min-w-0 flex-1 gap-1">
            <Text className="font-goat-medium text-sm text-foreground" numberOfLines={2}>
              {attachment.name}
            </Text>
            <Text className="text-xs text-foreground-muted" numberOfLines={1}>
              {fileTypeLabel} · {sizeLabel}
            </Text>
          </View>
          <SymbolView
            name="chevron.right"
            size={12}
            tintColorClassName="accent-foreground-muted"
            type="monochrome"
          />
        </Pressable>
      </PresentationSource>
    </>
  );
}

/** A message's files as its bubble shows them; a guest's waiting message uses it too. */
function MessageAttachmentList(props: {
  readonly attachments: ReadonlyArray<ChatAttachment>;
  readonly environmentId: EnvironmentId;
  readonly onPressPreview: (source: FilePreviewSource) => void;
  readonly onPlaybackStart: () => void;
}) {
  const imageItems = props.attachments.flatMap((attachment) =>
    isImageAttachment(attachment) ? [{ attachment }] : [],
  );
  const nonImageAttachments = props.attachments.filter(
    (attachment) => !isImageAttachment(attachment),
  );
  return (
    <>
      {imageItems.length > 0 ? (
        <View className="mt-1.5">
          <MessageImageCollage
            environmentId={props.environmentId}
            images={imageItems}
            tileBackgroundClassName="bg-subtle-strong"
            onPressPreview={props.onPressPreview}
          />
        </View>
      ) : null}
      {nonImageAttachments.map((attachment) =>
        isFileAttachment(attachment) ? (
          <MessageAttachmentFile
            key={attachment.id}
            environmentId={props.environmentId}
            attachment={attachment}
            onPressPreview={props.onPressPreview}
            onPlaybackStart={props.onPlaybackStart}
          />
        ) : (
          <MessageAttachmentUnknown key={attachment.id} name={attachment.name} />
        ),
      )}
    </>
  );
}

// LegendList only computes hook visibility when the list has a viewability config.
const THREAD_MEDIA_VIEWABILITY_CONFIG = { itemVisiblePercentThreshold: 0 };

// The composer and overlays beside the feed keep UIKit from finding it on its own, so
// register it with the screen controller. Header minimization observes this scroll view.
function ThreadFeedScrollView(props: ComponentPropsWithRef<typeof Animated.ScrollView>) {
  return (
    <NativeScrollViewMarker style={{ flex: 1 }}>
      <Animated.ScrollView {...props} />
    </NativeScrollViewMarker>
  );
}

const INITIAL_WIDGET_VISIBILITY: MobileWidgetVisibility = { visible: false, sizeVisible: 0 };
const PLAIN_VISIBLE_VISIBILITY: MobileWidgetVisibility = { visible: true, sizeVisible: 1 };

export { quantizeMobileWidgetVisibilityBucket };

function rowTracksWidgetSizeVisible(entry: ThreadFeedRow): boolean {
  if (entry.type === "html-render" || entry.type === "mcp-app") return true;
  if (entry.type === "message" && entry.message.role === "assistant") {
    // Streaming live-html widgets already win LRU priority via `streaming: true`, so plain
    // streaming prose avoids per-line `sizeVisible` re-renders; once complete, `quietThreadAtom`
    // delivers the final text and enables `sizeVisible` if the message contains `live-html`.
    return /live-html/i.test(entry.message.text);
  }
  return false;
}

function ThreadMediaVisibility(props: {
  readonly trackSizeVisible: boolean;
  readonly children: ReactNode;
}) {
  const { trackSizeVisible } = props;
  const [visibility, setVisibility] = useState<MobileWidgetVisibility>(INITIAL_WIDGET_VISIBILITY);
  const lastSizeVisibleRef = useRef(0);
  useEffect(() => {
    if (!trackSizeVisible) return;
    const sizeVisible = lastSizeVisibleRef.current;
    const nextVisible = sizeVisible > 0;
    setVisibility((prev) =>
      prev.visible === nextVisible && prev.sizeVisible === sizeVisible
        ? prev
        : { visible: nextVisible, sizeVisible },
    );
  }, [trackSizeVisible]);
  useViewabilityAmount<ThreadFeedEntry>(
    useCallback(
      (token) => {
        const bucket = quantizeMobileWidgetVisibilityBucket(token.sizeVisible, token.size);
        lastSizeVisibleRef.current = bucket;
        const nextVisible = bucket > 0;
        if (!trackSizeVisible) {
          setVisibility((prev) =>
            prev.visible === nextVisible
              ? prev
              : nextVisible
                ? PLAIN_VISIBLE_VISIBILITY
                : INITIAL_WIDGET_VISIBILITY,
          );
          return;
        }
        setVisibility((prev) =>
          prev.visible === nextVisible && prev.sizeVisible === bucket
            ? prev
            : { visible: nextVisible, sizeVisible: bucket },
        );
      },
      [trackSizeVisible],
    ),
  );
  return (
    <ThreadMediaVisibleContext value={visibility.visible}>
      <ThreadWidgetVisibilityContext value={visibility}>
        {props.children}
      </ThreadWidgetVisibilityContext>
    </ThreadMediaVisibleContext>
  );
}

/** Automation prompts are long, repeated runbooks; a folded bubble keeps them out of the way. */
function ThreadAutomationMessageRow(props: {
  readonly environmentId: EnvironmentId;
  readonly text: string;
  readonly context?: OrchestrationMessageContext;
  readonly scheduledTaskId: ScheduledTaskId | undefined;
  readonly timestampLabel: string;
  readonly expanded: boolean;
  readonly onToggle: () => void;
  readonly bubbleColor: ColorValue;
  readonly bubbleMaxWidth: number | "85%";
  readonly contentMaxWidth: number;
  readonly iconSubtleColor: ColorValue;
  readonly markdownStyles: MarkdownStyleSet;
  readonly reviewCommentColors: ReviewCommentColors;
  readonly skills?: ReadonlyArray<SelectableMarkdownSkill>;
  readonly linkHandlers: MarkdownLinkHandlers;
  readonly renderImage: MarkdownImageRenderer;
}) {
  const navigation = useNavigation();
  const tasks = useEnvironmentQuery(
    props.scheduledTaskId
      ? serverEnvironment.scheduledTasksLive({ environmentId: props.environmentId, input: {} })
      : null,
  );
  const taskTitle = tasks.data?.tasks.find((task) => task.id === props.scheduledTaskId)?.title;
  const summary = taskTitle ?? props.text.trim().split(/\r?\n/, 1)[0] ?? "";

  return (
    <View className="mb-5 items-end">
      <View
        className="min-w-0 rounded-[20px]"
        style={{
          backgroundColor: props.bubbleColor,
          maxWidth: props.bubbleMaxWidth,
          ...(props.expanded ? { width: props.bubbleMaxWidth } : null),
        }}
      >
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`Automation: ${summary}`}
          accessibilityHint={`Double tap to ${props.expanded ? "hide" : "show"} the prompt.`}
          accessibilityState={{ expanded: props.expanded }}
          hitSlop={4}
          className="min-h-10 flex-row items-center gap-1.5 px-3.5 py-2"
          onPress={() => {
            void Haptics.selectionAsync();
            props.onToggle();
          }}
        >
          <SymbolView
            name="calendar.badge.clock"
            size={14}
            weight="medium"
            tintColorClassName="accent-user-bubble-foreground-muted"
            type="monochrome"
          />
          <Text className="font-goat-medium text-sm text-user-bubble-foreground-muted">
            Automation
          </Text>
          <Text numberOfLines={1} className="min-w-0 shrink text-sm text-user-bubble-foreground">
            {summary}
          </Text>
          <ThreadDisclosureChevron
            expanded={props.expanded}
            collapsedDirection="down"
            size={11}
            tintColor={props.iconSubtleColor}
          />
        </Pressable>
        {props.expanded ? (
          <View className="px-3.5 pb-2.5">
            <MarkdownImageAvailableWidthContext value={props.contentMaxWidth}>
              <UserMessageContent
                text={renderAssistantCitationsAsText(props.text)}
                environmentId={props.environmentId}
                context={props.context}
                markdownStyles={props.markdownStyles}
                reviewCommentColors={props.reviewCommentColors}
                skills={props.skills}
                linkHandlers={props.linkHandlers}
                renderImage={props.renderImage}
              />
            </MarkdownImageAvailableWidthContext>
          </View>
        ) : null}
      </View>
      {props.expanded ? (
        <View className="mt-1 flex-row items-center justify-end gap-2 pr-0.5">
          {props.scheduledTaskId ? (
            <Pressable
              accessibilityRole="link"
              hitSlop={6}
              onPress={() => openSettings(navigation, "SettingsScheduledTasks")}
            >
              <Text className="font-goat-medium text-xs text-foreground-secondary">
                Open automation
              </Text>
            </Pressable>
          ) : null}
          <Text className="font-goat-medium text-xs tabular-nums text-foreground-secondary">
            {props.timestampLabel}
          </Text>
          <UserMessageCopyButton
            text={props.text}
            onCopy={undefined}
            tintColor={props.iconSubtleColor}
          />
        </View>
      ) : null}
    </View>
  );
}

function RunFoldButton({
  entry,
  environmentId,
  threadId,
  onToggle,
  rowSizing,
  iconColor,
}: {
  entry: Extract<ThreadFeedEntry, { type: "run-fold" }>;
  environmentId: EnvironmentId;
  threadId: ThreadId;
  onToggle: (runId: RunId) => void;
  rowSizing: ReturnType<typeof deriveThreadWorkLogSizing>;
  iconColor: ColorValue;
}) {
  const loadWork = useAtomCommand(threadEnvironment.loadEarlierHistory, { reportFailure: false });
  const anchorsKey = entry.deferredWorkItemIds?.join("\n") ?? "";
  const [failed, setFailed] = useState(false);
  const load = () => {
    if (!anchorsKey) return;
    void Promise.all(
      anchorsKey
        .split("\n")
        .map((workAnchorId) => loadWork({ environmentId, input: { threadId, workAnchorId } })),
    ).then((results) =>
      setFailed(
        results.some((result) => result._tag === "Failure" || result.value._tag === "error"),
      ),
    );
  };
  const loadOnExpand = useEffectEvent(load);
  // oxlint-disable-next-line goat/react-effect-budget -- Restored expanded folds load their deferred server history on mount.
  useEffect(() => {
    if (entry.expanded && anchorsKey && environmentId && threadId) loadOnExpand();
  }, [entry.expanded, anchorsKey, environmentId, threadId]);
  const error = anchorsKey && failed ? "Couldn't load work. Tap to retry." : null;
  const loading = entry.expanded && anchorsKey !== "" && !failed;
  const foldHeight = Math.max(TURN_FOLD_HEIGHT - 3.5, rowSizing.estimatedRowHeight);
  const toggle = () => {
    setFailed(false);
    if (error && entry.expanded) load();
    else onToggle(entry.runId);
  };

  return (
    <View className="min-w-0 flex-1">
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded: entry.expanded, busy: loading }}
        onPress={toggle}
        hitSlop={4}
        className="min-w-0 flex-1 flex-row items-center gap-2"
        style={{ minHeight: foldHeight }}
      >
        <Text
          key={rowSizing.textSizeKey}
          numberOfLines={1}
          className="shrink font-goat-medium text-sm tabular-nums text-foreground-muted"
        >
          {entry.label}
          {error ? ` · ${error}` : ""}
        </Text>
        <ThreadDisclosureChevron
          expanded={entry.expanded}
          collapsedDirection="right"
          size={15}
          tintColor={iconColor}
        />
      </Pressable>
      {loading ? (
        <View
          accessible={false}
          importantForAccessibility="no-hide-descendants"
          className="gap-2 px-1 pb-2"
        >
          {(["40%", "60%", "33%"] as const).map((width) => (
            <View key={width} className="flex-row items-center gap-2">
              <View className="size-3 rounded bg-subtle-strong" />
              <View className="h-2.5 rounded-full bg-subtle-strong" style={{ width }} />
            </View>
          ))}
        </View>
      ) : null}
    </View>
  );
}

function renderFeedEntry(
  info: { item: ThreadFeedRow; index: number },
  props: Pick<
    ThreadFeedProps,
    | "detailRef"
    | "environmentId"
    | "offline"
    | "onUseArtifactTemplate"
    | "skills"
    | "dispatchingMessageId"
    | "onEditPendingMessage"
    | "threadId"
    | "workspaceRoot"
  > & {
    readonly setupFoldRowId: string | null;
    readonly worktreeSetup: WorktreeSetupCardProps | null;
    readonly setupDetailsOpen: boolean;
    readonly onOpenSetupDetails: () => void;
    readonly formatMessageTime: (input: string) => string;
    readonly copiedRowId: string | null;
    readonly expandedWorkRows: Record<string, boolean>;
    readonly workRowSizing: ReturnType<typeof deriveThreadWorkLogSizing>;
    readonly workGroupScrollPositions: Map<string, ThreadWorkGroupScrollPosition>;
    readonly terminalAssistantMessageIds: ReadonlySet<string>;
    readonly turnCopyTextByTerminalId?: ReadonlyMap<string, string>;
    readonly unsettledTurnId: RunId | null;
    readonly compactionLabelsByEntryId: ReadonlyMap<string, { title: string; compacting: string }>;
    readonly failedRunIds: ReadonlySet<RunId>;
    readonly onCopyWorkRow: (rowId: string, value: string) => void;
    readonly onToggleWorkGroup: (groupId: string, anchorKey?: string) => void;
    readonly onToggleWorkRow: (rowId: string, anchorKey?: string, groupId?: string) => void;
    readonly onToggleTurnFold: (runId: RunId) => void;
    readonly onOpenTurnDiff: (checkpoint: ThreadCheckpointSummary) => void;
    readonly onPressPreview: (source: FilePreviewSource) => void;
    readonly onPlaybackStart: () => void;
    readonly markdownLinkHandlers: MarkdownLinkHandlers;
    readonly renderMarkdownImage: MarkdownImageRenderer;
    readonly renderViewedImage: MarkdownImageRenderer;
    readonly renderReasoning: (text: string) => ReactNode;
    readonly iconSubtleColor: string | import("react-native").ColorValue;
    readonly replyActionSize: { readonly button: number; readonly icon: number };
    readonly screenColor: string;
    readonly userBubbleColor: string | import("react-native").ColorValue;
    readonly markdownStyles: MarkdownStyleSets;
    readonly reviewCommentColors: ReviewCommentColors;
    readonly reviewCommentBubbleWidth: number;
    readonly themeAppearance: "light" | "dark";
    readonly duoColumns: boolean;
    readonly userBubbleMaxWidth: number;
    readonly markdownContentWidth: number;
    readonly contentWidth: number;
    readonly threadTitle: string;
    readonly workflowOpening: WorkflowOpening | null;
  },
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
        {toolImages.map((img) => (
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
        ))}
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

  if (entry.type === "message") {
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
    if (isUser && presentation.attribution === "automation") {
      const rowId = `automation:${message.id}`;
      return (
        <ThreadAutomationMessageRow
          environmentId={props.environmentId}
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
    if (isUser) {
      const enterAnimated = isFreshTimestamp(message.createdAt);
      const foldRowId = presentation.attribution === "agent" ? `agent:${message.id}` : null;
      const foldExpanded = foldRowId !== null && (props.expandedWorkRows[foldRowId] ?? false);
      const bubbleBodyVisible = foldRowId === null || foldExpanded;
      const intentBadge =
        foldRowId !== null
          ? null
          : resolveUserMessageIntentBadge(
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
          {foldRowId !== null ? (
            <AgentMessageSentByLabel
              environmentId={props.environmentId}
              senderThreadId={message.senderThreadId}
              remoteSender={message.context?.remoteSender}
            />
          ) : null}
          {presentation.attribution === "t3code" ? (
            <Text className="mb-1 pr-1 font-goat-medium text-2xs text-foreground-muted">
              Sent by GOAT
            </Text>
          ) : null}
          {presentation.guestName !== undefined ? (
            <GuestMessageName name={presentation.guestName} />
          ) : null}
          <View
            className="min-w-0 rounded-[20px]"
            style={{
              backgroundColor: userBubbleColor,
              maxWidth: props.duoColumns ? "85%" : props.userBubbleMaxWidth,
              ...(!bubbleBodyVisible
                ? null
                : hasReviewCommentContext
                  ? { width: props.reviewCommentBubbleWidth }
                  : hasWideBlock || foldExpanded
                    ? { width: props.duoColumns ? "85%" : props.userBubbleMaxWidth }
                    : null),
            }}
          >
            {presentation.attribution === "guest" ? <GuestBubbleTint /> : null}
            {foldRowId !== null ? (
              <AgentMessageFoldHeader
                summary={
                  replaceComposerContextReferences(presentation.text, (ref) => ref.label)
                    .split(/\r?\n/)
                    .find((line) => line.trim().length > 0)
                    ?.trim() ?? ""
                }
                expanded={foldExpanded}
                onToggle={() => props.onToggleWorkRow(foldRowId, entry.id)}
                iconSubtleColor={iconSubtleColor}
              />
            ) : null}
            {bubbleBodyVisible ? (
              <View className={cn("gap-2 px-3.5 pb-2.5", foldRowId === null && "pt-2.5")}>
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
                      collapsible={foldRowId === null}
                      expanded={props.expandedWorkRows[`message:${message.id}`] ?? false}
                      onToggle={() => props.onToggleWorkRow(`message:${message.id}`, entry.id)}
                      bubbleColor={userBubbleColor}
                    >
                      <UserMessageContent
                        text={renderedText}
                        environmentId={props.environmentId}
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
            ) : null}
          </View>
          {bubbleBodyVisible ? (
            <View className="mt-1 flex-row items-center justify-end gap-1 pr-0.5">
              {foldRowId !== null ? (
                <OpenSenderThreadButton
                  environmentId={props.environmentId}
                  senderThreadId={message.senderThreadId}
                  remoteSender={message.context?.remoteSender}
                />
              ) : null}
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
                {entry.pendingMessage && !entry.acknowledged ? "Pending" : timestampLabel}
              </Text>
              {props.onEditPendingMessage !== null &&
              entry.pendingMessage &&
              !entry.acknowledged &&
              !entry.pendingMessage.creation &&
              entry.pendingMessage.messageId !== props.dispatchingMessageId ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel="Edit pending message"
                  hitSlop={8}
                  className="size-7 items-center justify-center"
                  onPress={() => {
                    if (entry.pendingMessage && props.onEditPendingMessage) {
                      props.onEditPendingMessage(entry.pendingMessage);
                    }
                  }}
                >
                  <SymbolView name="pencil" size={14} tintColor={iconSubtleColor} />
                </Pressable>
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
          ) : null}
          {entry.pendingMessage && !entry.acknowledged ? (
            <PendingMessageWaitReason messageId={entry.pendingMessage.messageId} />
          ) : null}
        </Animated.View>
      );
    }

    if (!message.streaming && renderedText.trim().length === 0 && attachments.length === 0) {
      return null;
    }

    const enterAnimated = isFreshTimestamp(message.createdAt);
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
        {message.streaming || renderedText.trim().length > 0 ? (
          <MarkdownImageAvailableWidthContext value={props.markdownContentWidth}>
            <LiveAssistantMarkdownContent
              detailRef={props.detailRef}
              projectedItem={message.projectedItem}
              fallbackText={message.text}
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
        {showAssistantMeta ? (
          <View className="mt-1 flex-row items-center gap-1">
            {statusBadge ? <AssistantStatusBadge status={statusBadge} /> : null}
            <CopyTextButton
              accessibilityLabel="Copy message"
              text={props.turnCopyTextByTerminalId?.get(message.id) ?? renderedText}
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
      </Animated.View>
    );
  }

  return (
    <ThreadWorkLog
      key={`${entry.id}:${props.workRowSizing.textSizeKey}`}
      activities={entry.activities}
      continuesWorkLog={entry.continuesWorkLog}
      environmentId={props.environmentId}
      threadId={props.threadId}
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

function AssistantStatusBadge(props: { readonly status: string }) {
  return (
    <View className="rounded-full border border-border px-1.5 py-0.5">
      <Text className="font-goat-medium text-2xs text-foreground-secondary">{props.status}</Text>
    </View>
  );
}

type UserMessageContentProps = {
  readonly text: string;
  readonly environmentId: EnvironmentId;
  readonly context?: OrchestrationMessageContext;
  readonly markdownStyles: MarkdownStyleSet;
  readonly reviewCommentColors: ReviewCommentColors;
  readonly skills?: ReadonlyArray<SelectableMarkdownSkill>;
  readonly linkHandlers: MarkdownLinkHandlers;
  readonly renderImage: MarkdownImageRenderer;
};

function UserMessageContent(props: UserMessageContentProps) {
  const [selected, setSelected] = useState<{ contextId: string; label: string } | null>(null);
  const navigation = useNavigation();
  const openLinkedThread = useOpenLinkedThread();
  const { selectedThread } = useThreadSelection();
  const liveText = useLiveThreadLinkLabels(props.text, props.environmentId);
  const threadIcons = useContextChipIcons(props.environmentId, liveText, props.context?.records);
  const text = replaceComposerContextReferences(liveText, (ref) => {
    const available = props.context?.records.some((record) => record.contextId === ref.contextId);
    return `[${ref.label}${available ? "" : " (unavailable)"}](${GOAT_CONTEXT_LINK_PROTOCOL}://v1/${ref.kind}/${ref.contextId})`;
  });
  const onLinkPress = (href: string) => {
    const reference = parseComposerContextHref(href);
    if (!reference) return props.linkHandlers.onLinkPress?.(href);
    const record = props.context?.records.find(
      (record) => record.contextId === reference.contextId,
    );
    if (record?.kind === "mention" && "path" in record) {
      props.linkHandlers.onLinkPress?.(record.path);
      return;
    }
    if (record?.kind === "thread" && "threadId" in record) {
      openLinkedThread({
        environmentId: String(record.environmentId),
        threadId: String(record.threadId),
      });
      return;
    }
    const document = composerDocumentAttachmentRecord(record);
    if (document) {
      navigation.navigate("ThreadAttachment", {
        environmentId: String(props.environmentId),
        ...(selectedThread ? { threadId: String(selectedThread.id) } : {}),
        attachmentId: document.attachmentId,
        name: document.name,
        mimeType: document.mimeType,
        sizeBytes: String(document.sizeBytes),
      });
      return;
    }
    setSelected({ contextId: reference.contextId, label: record?.label ?? "Context unavailable" });
  };
  return (
    <>
      <UserMessageMarkdownContent
        {...props}
        text={text}
        linkHandlers={{
          ...props.linkHandlers,
          onLinkPress,
          fileContextMenu: (href) => {
            const reference = parseComposerContextHref(href);
            if (!reference) return props.linkHandlers.fileContextMenu(href);
            const record = props.context?.records.find(
              (item) => item.contextId === reference.contextId,
            );
            return {
              title: record?.label ?? "Context unavailable",
              actions: [
                { id: "open-context", title: "Open context" },
                { id: "copy-context", title: "Copy context", disabled: !record },
              ],
            };
          },
          onFileContextMenuAction: (href, actionId) => {
            const reference = parseComposerContextHref(href);
            if (!reference) return props.linkHandlers.onFileContextMenuAction(href, actionId);
            if (actionId === "open-context") return onLinkPress(href);
            const record = props.context?.records.find(
              (item) => item.contextId === reference.contextId,
            );
            if (actionId === "copy-context" && record) {
              void writeComposerContextClipboard(
                formatComposerContextReference({
                  ...reference,
                  label: record.label,
                }),
                {
                  version: 1,
                  source: { environmentId: props.environmentId },
                  records: [record],
                },
              )
                .then(() => Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success))
                .catch(() => {
                  Dialog.alert("Could not copy context", "Try copying this context again.");
                });
            }
          },
          linkCustomization: (href) =>
            withChipIcon(
              enrichedContextLinkCustomization(href, props.context?.records ?? []) ??
                props.linkHandlers.linkCustomization?.(href),
              threadIcons.get(href),
            ),
        }}
      />
      {selected ? (
        <ComposerContextSheet
          label={selected.label}
          environmentId={props.environmentId}
          records={props.context?.records}
          record={props.context?.records.find((record) => record.contextId === selected.contextId)}
          onClose={() => setSelected(null)}
        />
      ) : null}
    </>
  );
}

function UserMessageMarkdownContent(props: UserMessageContentProps) {
  const text = props.text;
  const segments = parseReviewCommentMessageSegments(text);
  const hasReviewComment = segments.some((segment) => segment.kind === "review-comment");
  const contextClipboardFragment = props.context
    ? (encodeComposerContextFragment({
        version: 1,
        source: { environmentId: props.environmentId },
        records: props.context.records,
      }) ?? undefined)
    : undefined;
  if (!hasReviewComment) {
    return (
      <SelectableMarkdownText
        markdown={text}
        contextClipboardFragment={contextClipboardFragment}
        skills={props.skills}
        textStyle={props.markdownStyles.nativeTextStyle}
        preserveLeadingWhitespace
        {...props.linkHandlers}
        renderImage={props.renderImage}
      />
    );
  }

  return (
    <View className="w-full gap-2">
      {segments.map((segment) => {
        if (segment.kind === "review-comment") {
          return (
            <ReviewCommentCard
              key={segment.comment.id}
              comment={segment.comment}
              colors={props.reviewCommentColors}
            />
          );
        }

        const text = segment.text.trim();
        if (text.length === 0) {
          return null;
        }

        return (
          <SelectableMarkdownText
            key={segment.id}
            markdown={text}
            contextClipboardFragment={contextClipboardFragment}
            skills={props.skills}
            textStyle={props.markdownStyles.nativeTextStyle}
            preserveLeadingWhitespace
            {...props.linkHandlers}
            renderImage={props.renderImage}
          />
        );
      })}
    </View>
  );
}

// A hook's return value is frozen to the compiler, so ThreadFeed's later
// hooks can't drag this derivation into an uncached scope.
function useThreadFeedPresentation(
  props: ThreadFeedProps,
  expandedTurnIds: ReadonlySet<RunId>,
  expandedWorkGroups: Record<string, boolean>,
) {
  const [feedCache] = useState(createThreadFeedCache);
  return appendPendingThreadMessages(
    deriveThreadFeedPresentation(
      props.feed,
      props.latestRun,
      expandedTurnIds,
      new Set(
        Object.entries(expandedWorkGroups)
          .filter(([, expanded]) => expanded)
          .map(([groupId]) => groupId),
      ),
      props.activeWorkStartedAt,
      props.runlessWorkActive ?? false,
      feedCache,
      {
        toolCallVisibility: props.toolCallVisibility ?? "showAll",
        revealedMessageId: props.jumpToMessageId ?? null,
      },
    ),
    props.feed,
    props.queuedMessages,
  );
}

type DisclosureLayout = {
  positions: ReadonlyMap<string, number>;
  anchorIndex: number;
  list: LegendListRef;
  playing: boolean;
};
const DISCLOSURE_DETAIL_DELAY_MS = 135;
const DISCLOSURE_DETAIL_FADE_MS = 70;
const unsubscribeNothing = () => {};

function DisclosureRow(props: {
  itemKey: string;
  index: number;
  layout: DisclosureLayout | null;
  children: ReactNode;
}) {
  const { itemKey, layout } = props;
  const previous = layout?.positions.get(itemKey);
  const subscribe = useCallback(
    (notify: () => void) => {
      if (!layout || layout.playing || previous === undefined || previous <= 0)
        return unsubscribeNothing;
      return layout.list.getState().listenToPosition(itemKey, notify);
    },
    [itemKey, layout, previous],
  );
  const getOffset = () => {
    if (!layout || layout.playing || previous === undefined || previous <= 0) return 0;
    const state = layout.list.getState();
    const position = state.positionAtIndex(props.index);
    const anchor = state.positionAtIndex(layout.anchorIndex);
    return position === undefined || anchor === undefined ? 0 : previous - (position - anchor);
  };
  const offset = useSyncExternalStore(subscribe, getOffset, getOffset);
  const entering = !!layout && previous === undefined;
  return (
    <Animated.View
      collapsable={false}
      style={
        layout
          ? {
              opacity: entering && !layout.playing ? 0 : 1,
              transform: [{ translateY: offset }],
              transitionProperty: layout?.playing ? (entering ? "opacity" : "transform") : "none",
              transitionDuration: entering
                ? DISCLOSURE_DETAIL_FADE_MS
                : THREAD_DISCLOSURE_TRANSITION_MS,
              transitionDelay: entering ? DISCLOSURE_DETAIL_DELAY_MS : 0,
              transitionTimingFunction: "ease-out",
            }
          : undefined
      }
    >
      {props.children}
    </Animated.View>
  );
}

export function deriveMobileTurnCopyTextByTerminalId(
  presentedFeed: ReadonlyArray<ThreadFeedRow>,
  terminalAssistantMessageIds: ReadonlySet<string>,
): ReadonlyMap<string, string> {
  const segmentsByRunId = new Map<RunId, string[]>();
  const terminalIdByRunId = new Map<RunId, string>();
  for (const entry of presentedFeed) {
    if (entry.type !== "message" || entry.message.role !== "assistant" || !entry.message.runId) {
      continue;
    }
    const text = renderAssistantCitationsAsText(
      resolveUserMessagePresentation(entry.message).text,
    ).trim();
    if (text.length > 0) {
      const bucket = segmentsByRunId.get(entry.message.runId);
      if (bucket) {
        bucket.push(text);
      } else {
        segmentsByRunId.set(entry.message.runId, [text]);
      }
    }
    if (terminalAssistantMessageIds.has(entry.message.id)) {
      terminalIdByRunId.set(entry.message.runId, entry.message.id);
    }
  }
  const out = new Map<string, string>();
  for (const [runId, terminalId] of terminalIdByRunId) {
    const segments = segmentsByRunId.get(runId);
    if (segments && segments.length > 1) {
      out.set(terminalId, segments.join("\n\n"));
    }
  }
  return out;
}

/**
 * Derives the per-row primitive flags `IsolatedFeedEntry` compares so streaming deltas
 * (which produce fresh `props.feed` arrays and lookup Sets/Maps) never break `React.memo`
 * on unchanged historical rows.
 */
export function deriveIsolatedFeedRowProps(
  entry: ThreadFeedRow,
  lookups: {
    readonly failedRunIds: ReadonlySet<RunId>;
    readonly terminalAssistantMessageIds: ReadonlySet<string>;
    readonly turnCopyTextByTerminalId?: ReadonlyMap<string, string>;
    readonly compactionLabelsByEntryId: ReadonlyMap<
      string,
      { readonly title: string; readonly compacting: string }
    >;
    readonly unsettledTurnId?: RunId | null;
    readonly copiedRowId?: string | null;
    readonly dispatchingMessageId?: MessageId | null;
    readonly canEditPending?: boolean;
    readonly expandedWorkRows?: Readonly<Record<string, boolean>>;
  },
): {
  readonly isFailedRun: boolean;
  readonly isTerminalAssistantMessage: boolean;
  readonly turnCopyText: string | undefined;
  readonly compactionLabelTitle: string | undefined;
  readonly compactionLabelCompacting: string | undefined;
  readonly isUnsettledTurn: boolean;
  readonly copiedRowId: string | null;
  readonly isDispatchingPending: boolean;
  readonly canEditPending: boolean;
  readonly rowExpandedKey: string;
} {
  const isFailedRun =
    entry.type === "message" &&
    entry.message.runId !== null &&
    lookups.failedRunIds.has(entry.message.runId);
  const isTerminalAssistantMessage =
    entry.type === "message" &&
    entry.message.role === "assistant" &&
    lookups.terminalAssistantMessageIds.has(entry.message.id);
  const turnCopyText = isTerminalAssistantMessage
    ? lookups.turnCopyTextByTerminalId?.get(entry.message.id)
    : undefined;
  const compactionLabels =
    entry.type === "activity-group" ? lookups.compactionLabelsByEntryId.get(entry.id) : undefined;
  const unsettledTurnId = lookups.unsettledTurnId ?? null;
  const isUnsettledTurn =
    unsettledTurnId !== null &&
    ((entry.type === "message" && entry.message.runId === unsettledTurnId) ||
      (entry.type === "activity-group" && entry.runId === unsettledTurnId));
  const copiedCandidate = lookups.copiedRowId ?? null;
  const copiedRowId =
    copiedCandidate !== null &&
    entry.type === "activity-group" &&
    entry.activities.some((activity) => activity.id === copiedCandidate)
      ? copiedCandidate
      : null;
  const dispatchingMessageId = lookups.dispatchingMessageId ?? null;
  const isDispatchingPending =
    dispatchingMessageId !== null &&
    entry.type === "message" &&
    entry.pendingMessage?.messageId === dispatchingMessageId;
  const canEditPending =
    lookups.canEditPending === true &&
    entry.type === "message" &&
    entry.pendingMessage !== undefined;
  const expandedWorkRows = lookups.expandedWorkRows;
  let rowExpandedKey = "";
  if (expandedWorkRows !== undefined) {
    if (entry.type === "message") {
      const id = entry.message.id;
      const a = expandedWorkRows[`automation:${id}`] ? "1" : "";
      const b = expandedWorkRows[`agent:${id}`] ? "2" : "";
      const c = expandedWorkRows[`message:${id}`] ? "3" : "";
      if (a || b || c) rowExpandedKey = `${a}${b}${c}`;
    } else if (entry.type === "activity-group") {
      if (expandedWorkRows[entry.id]) {
        rowExpandedKey = `group:${entry.id}`;
      }
      for (const activity of entry.activities) {
        if (expandedWorkRows[activity.id]) {
          rowExpandedKey = rowExpandedKey ? `${rowExpandedKey}\n${activity.id}` : activity.id;
        }
      }
    }
  }
  return {
    isFailedRun,
    isTerminalAssistantMessage,
    turnCopyText,
    compactionLabelTitle: compactionLabels?.title,
    compactionLabelCompacting: compactionLabels?.compacting,
    isUnsettledTurn,
    copiedRowId,
    isDispatchingPending,
    canEditPending,
    rowExpandedKey,
  };
}

/**
 * Isolates each timeline row during streaming deltas: unchanged historical rows skip re-render
 * while only the active streaming row (whose `entry` reference updates) re-renders.
 */
export const IsolatedFeedEntry = memo(
  function IsolatedFeedEntry(props: {
    readonly entry: ThreadFeedRow;
    readonly index: number;
    readonly appearanceKey: object;
    readonly isFailedRun: boolean;
    readonly isTerminalAssistantMessage: boolean;
    readonly turnCopyText?: string | undefined;
    readonly compactionLabelTitle: string | undefined;
    readonly compactionLabelCompacting: string | undefined;
    readonly isUnsettledTurn?: boolean;
    readonly copiedRowId?: string | null;
    readonly isDispatchingPending?: boolean;
    readonly canEditPending?: boolean;
    readonly rowExpandedKey?: string;
    readonly render: () => ReactNode;
  }) {
    return props.render();
  },
  (prev, next) =>
    prev.entry === next.entry &&
    prev.index === next.index &&
    prev.appearanceKey === next.appearanceKey &&
    prev.isFailedRun === next.isFailedRun &&
    prev.isTerminalAssistantMessage === next.isTerminalAssistantMessage &&
    prev.turnCopyText === next.turnCopyText &&
    prev.compactionLabelTitle === next.compactionLabelTitle &&
    prev.compactionLabelCompacting === next.compactionLabelCompacting &&
    prev.isUnsettledTurn === next.isUnsettledTurn &&
    prev.copiedRowId === next.copiedRowId &&
    prev.isDispatchingPending === next.isDispatchingPending &&
    prev.canEditPending === next.canEditPending &&
    prev.rowExpandedKey === next.rowExpandedKey,
);

export const ThreadFeed = memo(function ThreadFeed({
  ref,
  ...props
}: ThreadFeedProps & { readonly ref?: Ref<ThreadFeedHandle> }) {
  const formatMessageTime = useMessageTimeFormatter();
  const { listRef, onEndFollowEnabledChange, onHeaderMaterialVisibilityChange } = props;
  const workflowOpening = useWorkflowOpening(props.detailRef);
  const guestShare = useThreadGuestShare(props.detailRef);
  const deviceType = useDeviceType();
  const duoColumns = useNativeWorkspaceColumnsSupported() && isDuoDevice(deviceType);
  const openPullRequest = useOpenPullRequest();
  const navigation = useNavigation();
  const openLinkedThread = useOpenLinkedThread();
  const onOpenTurnDiff = useCallback(
    (checkpoint: ThreadCheckpointSummary) => {
      setReviewSelectedSectionId(
        scopedThreadKey(props.environmentId, props.threadId),
        getReviewSectionIdForCheckpoint(checkpoint),
      );
      navigation.navigate("ThreadReview", {
        environmentId: props.environmentId,
        threadId: props.threadId,
      });
    },
    [navigation, props.environmentId, props.threadId],
  );
  const { themeAppearance } = useAppearancePreferences();
  const copyFeedbackTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const disclosureSettleFrameRef = useRef<number | null>(null);
  const settleAnchorFrameRef = useRef<number | null>(null);
  const disclosureSettleSecondFrameRef = useRef<number | null>(null);
  const disclosureAnchorKeyRef = useRef<string | null>(null);
  const userScrollSettleTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const headerMaterialVisibleRef = useRef(false);
  const { width: windowWidth, fontScale } = useWindowDimensions();
  const { appearance } = useAppearancePreferences();
  const workRowSizing = useMemo(
    () =>
      deriveThreadWorkLogSizing({
        baseFontSize: appearance.baseFontSize,
        fontScale,
      }),
    [appearance.baseFontSize, fontScale],
  );
  const settledPaneWidth = useWorkspaceSettledContentWidth();
  const [measuredViewportWidth, setViewportWidth] = useState(() =>
    initialFeedViewportWidth(props.layoutVariant === "split", settledPaneWidth, windowWidth),
  );
  const viewportWidth =
    settledPaneWidth !== null ? Math.round(settledPaneWidth) : measuredViewportWidth;
  const [viewportHeight, setViewportHeight] = useState(0);
  const [disclosureToggleSettling, setDisclosureToggleSettling] = useState(false);
  const [disclosureLayout, setDisclosureLayout] = useState<DisclosureLayout | null>(null);
  const disclosureMotionRef = useRef<DisclosureLayout | null>(null);
  const disclosureMotionTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const reduceMotion = useReduceMotionEnabled();
  const headerEndRef = useRef<ComponentRef<typeof View>>(null);
  const lastFeedId = props.feed.at(-1)?.id;
  const [disclosureGap, setDisclosureGap] = useState<{
    space: number;
    tail: typeof lastFeedId;
  } | null>(null);
  const disclosureTopSpace = disclosureGap?.tail === lastFeedId ? (disclosureGap?.space ?? 0) : 0;
  // LegendList's geometric follow threshold can reclaim users reading history when streamed rows grow.
  const [endFollowEnabled, setEndFollowEnabled] = useState(true);
  const endFollowEnabledRef = useRef(true);
  // A return landing lets go of the sent message's anchor, which otherwise holds the end until
  // every row below it is measured; the next send anchors its own message again.
  const [releasedAnchorId, setReleasedAnchorId] = useState<MessageId | null>(null);
  const anchorMessageId =
    props.anchorMessageId !== null && props.anchorMessageId === releasedAnchorId
      ? null
      : props.anchorMessageId;
  const [returnFollowsEnd, setReturnFollowsEnd] = useState(false);
  const returnHoldTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const returnFrameRef = useRef<number | null>(null);
  // Only user scrolls from drag through momentum break follow; ignore MVCP and programmatic adjustments.
  const userScrollSessionRef = useRef(false);
  const setEndFollow = (enabled: boolean) => {
    if (endFollowEnabledRef.current === enabled) {
      return;
    }
    endFollowEnabledRef.current = enabled;
    setEndFollowEnabled(enabled);
    onEndFollowEnabledChange?.(enabled);
  };
  const transitionEndFollow = (event: ThreadFeedLiveFollowEvent) => {
    setEndFollow(resolveThreadFeedLiveFollow(endFollowEnabledRef.current, event));
  };
  // Capture the reader's anchor before width reflow; LegendList thresholds see only new geometry.
  // iOS preserves it during re-measures. Android restores after because following disables MVCP.
  // undefined means no reflow; null means reflow with nothing to restore.
  const reflowAnchorRef = useRef<ThreadFeedReflowAnchor | null | undefined>(undefined);
  const reflowAnchorsSizeChanges = Platform.OS === "ios";
  const [reflowFollowsEnd, setReflowFollowsEnd] = useState(false);
  const reflowSettleTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const listHeaderSizeRef = useRef(0);
  const loadedListKeyRef = useRef<string | null>(null);
  const cancelReflow = () => {
    if (reflowAnchorRef.current === undefined) return;
    reflowAnchorRef.current = undefined;
    setReflowFollowsEnd(false);
  };
  const [interactionState, setInteractionState] = useState<{
    readonly copiedRowId: string | null;
    readonly expandedWorkGroups: Record<string, boolean>;
    readonly expandedWorkRows: Record<string, boolean>;
    readonly expandedTurnIds: ReadonlySet<RunId>;
  }>({
    copiedRowId: null,
    expandedWorkGroups: {},
    expandedWorkRows: {},
    expandedTurnIds: new Set(),
  });
  const { copiedRowId, expandedWorkGroups, expandedWorkRows, expandedTurnIds } = interactionState;
  const markdownLinkRequest = useRef<AbortController | null>(null);
  const onInlinePlaybackStart = () => {
    markdownLinkRequest.current?.abort();
  };
  useFocusEffect(useCallback(() => () => markdownLinkRequest.current?.abort(), []));
  // A preview belongs to the thread and presentation it was opened from: a change closes it and
  // aborts a pending lookup.
  const markdownLinkScope = JSON.stringify([
    props.environmentId,
    props.threadId,
    props.contentPresentation.kind,
  ]);
  // oxlint-disable-next-line react/exhaustive-effect-dependencies -- A scope change (thread or presentation) aborts the pending link lookup opened from the old scope.
  useLayoutEffect(() => () => markdownLinkRequest.current?.abort(), [markdownLinkScope]);
  const [preview, setPreview] = useState<{
    readonly scope: string;
    readonly file: FilePreviewSource | null;
    readonly video: VideoPreviewSource | null;
  } | null>(null);
  if (preview !== null && preview.scope !== markdownLinkScope) setPreview(null);
  const expandedFile = preview?.scope === markdownLinkScope ? preview.file : null;
  const expandedVideo = preview?.scope === markdownLinkScope ? preview.video : null;
  const openPreview = (
    scope: string,
    media: { file: FilePreviewSource } | { video: VideoPreviewSource },
  ) =>
    setPreview((current) => {
      const live = current?.scope === scope ? current : null;
      return {
        scope,
        file: "file" in media ? media.file : (live?.file ?? null),
        video: "video" in media ? media.video : (live?.video ?? null),
      };
    });
  const closeFilePreview = () =>
    setPreview((current) => (current === null ? null : { ...current, file: null }));
  const closeVideoPreview = () =>
    setPreview((current) => (current === null ? null : { ...current, video: null }));
  const fileShareSourceIdentifier = useId();
  const shareFileChip = useFileChipShare(
    props.environmentId,
    props.threadId,
    fileShareSourceIdentifier,
  );
  const horizontalPadding = props.layoutVariant === "split" ? 20 : 16;
  const contentLeftInset = props.contentSideInsets?.left ?? 0;
  const contentRightInset = props.contentSideInsets?.right ?? 0;
  const usableViewportWidth = Math.max(0, viewportWidth - contentLeftInset - contentRightInset);
  const contentHorizontalPadding = deriveCenteredContentHorizontalPadding({
    viewportWidth: usableViewportWidth,
    maxContentWidth: props.contentMaxWidth ?? null,
    minimumPadding: horizontalPadding,
  });
  const contentWidth = Math.max(0, usableViewportWidth - contentHorizontalPadding * 2);
  const userBubbleMaxWidth = contentWidth * 0.85;
  const markdownContentWidth = Math.max(0, contentWidth - ASSISTANT_ROW_HORIZONTAL_PADDING * 2);
  const reviewCommentBubbleWidth = Math.min(Math.max(280, contentWidth * 0.85), contentWidth);
  const insets = useSafeAreaInsets();
  const topContentInset = props.contentTopInset ?? insets.top + IOS_NAV_BAR_HEIGHT;
  const bottomContentInset = props.contentBottomInset ?? 18;
  const usesNativeAutomaticInsets =
    props.usesAutomaticContentInsets === true && Platform.OS === "ios";
  const initialContentInset = deriveThreadFeedInitialContentInset({
    platform: Platform.OS,
    usesNativeAutomaticInsets,
    bottomContentInset,
  });
  // LegendList cannot see UIKit's adjustedContentInset; include header height in anchor offsets.
  const navigationHeaderHeight = useContext(HeaderHeightContext);
  const anchorTopInset = usesNativeAutomaticInsets
    ? (navigationHeaderHeight ?? insets.top + IOS_NAV_BAR_HEIGHT)
    : topContentInset;

  const theme = useUniwindTheme();
  const iconSubtleColor = theme["--color-icon-subtle"];
  const { buttonSize: androidButtonSize, smallIconSize: androidIconSize } =
    useAndroidControlSizing();
  const replyActionSize = useMemo(
    () =>
      Platform.OS === "android"
        ? { button: androidButtonSize, icon: androidIconSize }
        : { button: 28, icon: 13 },
    [androidButtonSize, androidIconSize],
  );
  const screenColor = theme["--color-screen"];
  const userBubbleColor = theme["--color-user-bubble"];
  const openSkillInstructions = (path: string) => {
    void Haptics.selectionAsync();
    navigation.navigate("ThreadFile", {
      environmentId: String(props.environmentId),
      threadId: String(props.threadId),
      path: fileRoutePathSegments(path),
    });
  };
  // A link names a thread by its own id; a thread another machine relays is held under a machine-scoped one.
  const resolveLinkedThread = (href: string) => {
    const linkedThreadId = parseThreadLinkHref(href);
    if (!linkedThreadId) return null;
    const contextNodeId = decodeRemoteMachineThreadId(props.threadId)?.nodeId ?? null;
    return resolveMobileThreadLink({
      environmentId: props.environmentId,
      threadId: linkedThreadId,
      contextThreadId: props.threadId,
      refs: appAtomRegistry.get(environmentThreadShells.threadRefsAtom),
      placeTurnThread: (threadId) =>
        placeFeedTurnThread(
          collectFeedTurnThreadTargets(props.feed),
          threadId,
          knownMachinesOf(getMobileFleetSnapshots(), String(props.environmentId)),
          contextNodeId,
        ),
    });
  };
  const onMarkdownLinkPress = (href: string, imageEmbed = false) => {
    markdownLinkRequest.current?.abort();
    const request = new AbortController();
    markdownLinkRequest.current = request;
    const skill = enrichedSkillReference(href, props.skills);
    if (skill) {
      const instructionsPath = enrichedSkillInstructionsPath(skill);
      if (instructionsPath) openSkillInstructions(instructionsPath);
      return;
    }
    const target = resolveLinkedThread(href);
    if (target?.kind === "ambiguous" || target?.kind === "unplaced") {
      Dialog.alert(
        "Thread unavailable",
        target.kind === "ambiguous" ? THREAD_LINK_AMBIGUOUS : THREAD_LINK_UNPLACED,
      );
      return;
    }
    if (target) {
      openLinkedThread({
        environmentId: String(target.ref.environmentId),
        threadId: String(target.ref.threadId),
      });
      return;
    }
    const media = resolveMarkdownMediaPreview(href, {
      environmentId: props.environmentId,
      threadId: props.threadId,
      workspaceRoot: props.workspaceRoot,
      imageEmbed,
      environmentConnection: readMobileMediaConnection(props.environmentId),
    });
    if (media && media.kind !== "file") {
      void Haptics.selectionAsync();
      const scope = markdownLinkScope;
      const openMediaPreview = () => {
        if (request.signal.aborted) return;
        openPreview(
          scope,
          media.kind === "video" ? { video: media.source } : { file: media.source },
        );
      };
      const resource = "resource" in media.source ? media.source.resource : null;
      const mediaPath = resource && "path" in resource ? resource.path : null;
      if (
        typeof mediaPath === "string" &&
        !props.threadId.startsWith("goat2-remote:") &&
        readEnvironmentScope(props.environmentId, AuthFilesystemReadScope)
      ) {
        void executeAtomQuery(
          appAtomRegistry,
          projectEnvironment.fileMetadata({
            environmentId: props.environmentId,
            input: { path: mediaPath },
          }),
          { signal: request.signal, reportFailure: false, reportDefect: false },
        ).then((result) => {
          if (request.signal.aborted) return;
          if (result._tag === "Success" && result.value?.kind === "directory") {
            navigation.navigate("ThreadFile", {
              environmentId: String(props.environmentId),
              threadId: String(props.threadId),
              path: fileRoutePathSegments(mediaPath),
            });
          } else openMediaPreview();
        }, openMediaPreview);
      } else openMediaPreview();
      return;
    }

    const presentation = resolveMarkdownLinkPresentation(href);
    if (presentation.kind === "file") {
      const path = resolveFileLinkPath(props.workspaceRoot, presentation.path);
      if (path === null) return;
      void findFileLinkTarget({
        environmentId: props.environmentId,
        threadId: props.threadId,
        workspaceRoot: props.workspaceRoot,
        linkPath: presentation.path,
        path,
        signal: request.signal,
      }).then((target) => {
        if (request.signal.aborted) return;
        void Haptics.selectionAsync();
        navigation.navigate("ThreadFile", {
          environmentId: String(props.environmentId),
          threadId: String(props.threadId),
          path: fileRoutePathSegments(target),
          ...(presentation.line ? { line: String(presentation.line) } : {}),
        });
      });
      return;
    }

    if (presentation.href) {
      if (/^https?:\/\//i.test(presentation.href) && isPdfFile({ name: presentation.href })) {
        const routed = routeMobileMediaUrl(props.environmentId, presentation.href);
        if (routed._tag === "Unreachable") {
          Dialog.alert("Unable to open link", routed.reason);
          return;
        }
        openPreview(markdownLinkScope, {
          file: { kind: "pdf", uri: routed.url, name: "Document.pdf" },
        });
        return;
      }
      void openPullRequest(presentation.href);
    }
  };
  const resolveImageSource = useMarkdownImageSource({
    environmentId: props.environmentId,
    threadId: props.threadId,
    workspaceRoot: props.workspaceRoot ?? null,
  });
  const markdownLinkHandlers: MarkdownLinkHandlers = {
    fileEmbedLabel: (href, standalone) =>
      markdownFileEmbedLabel(
        href,
        {
          environmentId: props.environmentId,
          threadId: props.threadId,
          workspaceRoot: props.workspaceRoot,
        },
        standalone,
      ),
    onLinkPress: onMarkdownLinkPress,
    linkCustomization: enrichedThreadLinkCustomization,
    onImagePress: (href) => onMarkdownLinkPress(href, true),
    resolveImageSource,
    fileContextMenu: (href) => {
      const skill = enrichedSkillReference(href, props.skills);
      if (skill) {
        return {
          title: enrichedSkillDisplayName(skill),
          actions: [
            {
              id: "open-skill",
              title: "View instructions",
              disabled: !enrichedSkillInstructionsPath(skill),
            },
            { id: "copy-skill", title: "Copy skill" },
          ],
        };
      }
      const thread = resolveLinkedThread(href);
      if (thread) {
        return {
          title:
            (thread.kind === "thread"
              ? appAtomRegistry.get(environmentThreadShells.threadShellAtom(thread.ref))?.title
              : undefined) ?? "Thread",
          actions: [
            { id: "open-thread", title: "Open thread" },
            { id: "copy-thread-link", title: "Copy link" },
          ],
        };
      }
      const target = resolveFileChipTarget(href, props.workspaceRoot);
      return target ? fileChipMenu(target) : undefined;
    },
    onFileContextMenuAction: (href, actionId) => {
      const skill = enrichedSkillReference(href, props.skills);
      if (skill) {
        const instructionsPath = enrichedSkillInstructionsPath(skill);
        if (actionId === "open-skill" && instructionsPath) openSkillInstructions(instructionsPath);
        else if (actionId === "copy-skill") copyTextWithHaptic(`$${skill.name}`);
        return;
      }
      if (resolveLinkedThread(href)) {
        if (actionId === "open-thread") onMarkdownLinkPress(href);
        else if (actionId === "copy-thread-link") copyTextWithHaptic(href);
        return;
      }
      const target = resolveFileChipTarget(href, props.workspaceRoot);
      if (!target) return;
      switch (actionId) {
        case "copy-full-path":
        case "copy-relative-path": {
          const presentation = resolveMarkdownLinkPresentation(href);
          const path =
            presentation.kind === "file"
              ? resolveFileLinkPath(props.workspaceRoot, presentation.path)
              : null;
          if (presentation.kind !== "file" || path === null) return;
          markdownLinkRequest.current?.abort();
          const request = new AbortController();
          markdownLinkRequest.current = request;
          void findFileLinkTarget({
            environmentId: props.environmentId,
            threadId: props.threadId,
            workspaceRoot: props.workspaceRoot,
            linkPath: presentation.path,
            path,
            signal: request.signal,
          }).then((found) => {
            if (request.signal.aborted) return;
            const fullPath =
              props.workspaceRoot && !isAbsolutePath(found)
                ? resolveWorkspaceFilePath(props.workspaceRoot, found)
                : found;
            const clipboardPath = fileChipClipboardPath(
              {
                ...target,
                ...(target.fullPath ? { fullPath } : {}),
                ...(target.relativePath
                  ? {
                      relativePath:
                        resolveWorkspaceRelativeFilePath(props.workspaceRoot, fullPath) ??
                        target.relativePath,
                    }
                  : {}),
              },
              actionId,
            );
            if (clipboardPath !== undefined) copyTextWithHaptic(clipboardPath);
          });
          return;
        }
        case "open-file":
          onMarkdownLinkPress(href);
          return;
        case "save":
          shareFileChip(target);
          return;
      }
    },
  };
  const markdownStyles = useMarkdownStyles(theme);
  const renderMarkdownImage: MarkdownImageRenderer = (image) => {
    const media = resolveMarkdownMediaPreview(image.href, {
      environmentId: props.environmentId,
      threadId: props.threadId,
      workspaceRoot: props.workspaceRoot,
      imageEmbed: true,
    });
    if (media?.kind === "video") {
      return (
        <ThreadMarkdownVideo
          key={image.href}
          source={{ ...media.source, name: image.alt ?? media.source.name }}
          environmentId={props.environmentId}
          onPlaybackStart={onInlinePlaybackStart}
        />
      );
    }
    if (media?.kind === "audio") {
      return (
        <ThreadInlineFilePreview
          key={image.href}
          source={media.source}
          onOpen={() => onMarkdownLinkPress(image.href, true)}
          onPlaybackStart={onInlinePlaybackStart}
        />
      );
    }
    const fileLink = resolveMarkdownLinkPresentation(image.href);
    if (
      (media && (media.kind === "pdf" || media.kind === "document" || media.kind === "file")) ||
      (fileLink.kind === "file" && fileLink.line !== undefined)
    ) {
      const name = media?.source.name ?? (fileLink.kind === "file" ? fileLink.label : "Open file");
      return (
        <Text
          accessibilityRole="link"
          accessibilityLabel={`Open ${name}`}
          onPress={() => onMarkdownLinkPress(image.href, true)}
          style={{
            color: markdownStyles.assistant.nativeTextStyle.linkColor,
            fontSize: markdownStyles.assistant.nativeTextStyle.fontSize,
            lineHeight: markdownStyles.assistant.nativeTextStyle.lineHeight,
          }}
        >
          {name}
        </Text>
      );
    }
    const imageSource = classifyMarkdownImageSource(image.href, props.workspaceRoot ?? null);
    if (imageSource._tag === "Direct") {
      return (
        <ThreadMarkdownDirectImage
          environmentId={props.environmentId}
          uri={imageSource.uri}
          alt={image.alt}
          actionsSource={media?.source.actionsSource}
          onPressPreview={onPressPreview}
        />
      );
    }
    if (
      media?.kind !== "image" ||
      !("resource" in media.source) ||
      media.source.resource._tag !== "media-file"
    ) {
      return <ThreadMarkdownImageUnavailable alt={image.alt} />;
    }
    return (
      <ThreadMarkdownImage
        environmentId={media.source.environmentId}
        resource={media.source.resource}
        alt={image.alt}
        srcFragment={media.source.srcFragment}
        actionsSource={media.source.actionsSource}
        onPressPreview={onPressPreview}
      />
    );
  };
  const renderViewedImage: MarkdownImageRenderer = (image) => {
    const viewedImage = resolveViewedImageAsset(image.href, {
      threadId: props.threadId,
      workspaceRoot: props.workspaceRoot,
    });
    const media = viewedImage
      ? resolveMarkdownMediaPreview(viewedImageMarkdownSource(image.href), {
          environmentId: props.environmentId,
          threadId: props.threadId,
          workspaceRoot: props.workspaceRoot,
          imageEmbed: true,
        })
      : null;
    const actionsSource = media?.source.actionsSource;
    return viewedImage ? (
      <ThreadMarkdownImage
        environmentId={props.environmentId}
        resource={viewedImage.resource}
        alt={viewedImage.alt}
        srcFragment={viewedImage.srcFragment}
        actionsSource={
          actionsSource && "resource" in actionsSource
            ? { ...actionsSource, resource: viewedImage.resource }
            : undefined
        }
        onPressPreview={onPressPreview}
      />
    ) : null;
  };
  const renderReasoning = (text: string) => (
    <AssistantMarkdownContent
      markdown={text}
      environmentId={props.environmentId}
      markdownStyles={markdownStyles.assistant}
      linkHandlers={markdownLinkHandlers}
      renderImage={renderMarkdownImage}
      skills={props.skills}
    />
  );
  const reviewCommentColors = useReviewCommentColors();
  const compactionLabelsByEntryId = useMemo(
    () => threadFeedCompactionLabels(props.feed),
    [props.feed],
  );
  const setupDetails = useSetupDetails(scopedThreadKey(props.environmentId, props.threadId));
  const reportHeaderMaterialVisibility = (visible: boolean) => {
    if (headerMaterialVisibleRef.current === visible) {
      return;
    }
    headerMaterialVisibleRef.current = visible;
    onHeaderMaterialVisibilityChange?.(visible);
  };
  const feedThreadKey = scopedThreadKey(props.environmentId, props.threadId);
  const [workGroupScrollPositions] = useState(
    () => new Map<string, ThreadWorkGroupScrollPosition>(),
  );
  const clearUserScrollSettle = () => {
    if (userScrollSettleTimerRef.current !== null) {
      clearTimeout(userScrollSettleTimerRef.current);
      userScrollSettleTimerRef.current = null;
    }
  };

  // Opening at a message: once the filled list has loaded, the render that sees
  // the jump unfolds a run hiding the message and stops following the end, so
  // the committed list holds the target row with end maintenance off.
  const [loadedListKey, setLoadedListKey] = useState<string | null>(null);
  const [landedListKey, setLandedListKey] = useState<string | null>(null);
  const landingFallback = useRef<{ key: string; timer: ReturnType<typeof setTimeout> } | null>(
    null,
  );
  const { jumpToMessageId } = props;
  const jumpReady = !!jumpToMessageId && loadedListKey === `${feedThreadKey}:filled`;
  const [appendPendingTurn] = useState(createPendingTurnAppender);
  const presentedFeed = appendGuestPendingMessages(
    appendPendingTurn(useThreadFeedPresentation(props, expandedTurnIds, expandedWorkGroups), {
      zen: props.toolCallVisibility === "zen",
      dispatchingMessageId: props.dispatchingMessageId,
    }),
    guestShare,
  );
  const hasStreamingRow = hasActiveStreamingFeedRow(presentedFeed);
  const streamSettlingGuard = useStreamingSettlingGuard(hasStreamingRow);
  const rawUnsettledTurnId = threadFeedRunIsUnsettled(props.latestRun)
    ? props.latestRun.runId
    : null;
  const unsettledTurnId =
    rawUnsettledTurnId ??
    (streamSettlingGuard.isSettling ? (props.latestRun?.runId ?? null) : null);
  const worktreeSetupSnapshot = props.worktreeSetup?.snapshot ?? null;
  const worktreeSetupTurnStarted = props.worktreeSetup?.turnStarted ?? false;
  const worktreeSetupDetailsSnapshot = props.worktreeSetupDetails?.snapshot ?? null;
  const detailEnvId = props.detailRef?.environmentId ?? null;
  const detailThreadId = props.detailRef?.threadId ?? null;
  const stableDetailRef = useMemo(
    () =>
      detailEnvId !== null && detailThreadId !== null
        ? { environmentId: detailEnvId, threadId: detailThreadId }
        : null,
    [detailEnvId, detailThreadId],
  );
  // Global appearance key shared by every IsolatedFeedEntry: excludes per-row flags
  // (`unsettledTurnId`, `copiedRowId`, `dispatchingMessageId`, `canEditPending`,
  // `expandedWorkRows`) so turn start/settle or row-local state never invalidates
  // every mounted historical row.
  const canEditPending = props.onEditPendingMessage !== null;
  const listAppearanceData = useMemo(
    () => ({
      setupDetailsOpen: setupDetails.isOpen,
      formatMessageTime,
      disclosureLayout,
      detailRef: stableDetailRef,
      environmentId: props.environmentId,
      threadId: props.threadId,
      workspaceRoot: props.workspaceRoot,
      threadTitle: props.threadTitle,
      duoColumns,
      onUseArtifactTemplate: props.onUseArtifactTemplate,
      // Handoff cards read it through renderItem; a visible card must follow a reconnect.
      offline: props.offline,
      reduceMotion,
      worktreeSetupSnapshot,
      worktreeSetupTurnStarted,
      worktreeSetupDetailsSnapshot,
      preparingWorktree: props.preparingWorktree,
      workRowSizing,
      iconSubtleColor,
      markdownStyles,
      resolveImageSource,
      reviewCommentColors,
      themeAppearance,
      userBubbleColor,
      viewportWidth,
      contentWidth,
      skills: props.skills,
      workflowOpening,
    }),
    [
      setupDetails.isOpen,
      formatMessageTime,
      disclosureLayout,
      stableDetailRef,
      props.environmentId,
      props.threadId,
      props.workspaceRoot,
      props.threadTitle,
      duoColumns,
      props.onUseArtifactTemplate,
      props.offline,
      reduceMotion,
      worktreeSetupSnapshot,
      worktreeSetupTurnStarted,
      worktreeSetupDetailsSnapshot,
      props.preparingWorktree,
      workRowSizing,
      iconSubtleColor,
      markdownStyles,
      resolveImageSource,
      reviewCommentColors,
      themeAppearance,
      userBubbleColor,
      viewportWidth,
      contentWidth,
      props.skills,
      workflowOpening,
    ],
  );
  // LegendList only re-runs renderItem for unchanged data rows when extraData changes;
  // include row-local triggers here while IsolatedFeedEntry bails out on unaffected rows.
  const listExtraData = useMemo(
    () => ({
      listAppearanceData,
      dispatchingMessageId: props.dispatchingMessageId,
      canEditPending,
      unsettledTurnId,
      copiedRowId,
      expandedWorkRows,
    }),
    [
      listAppearanceData,
      props.dispatchingMessageId,
      canEditPending,
      unsettledTurnId,
      copiedRowId,
      expandedWorkRows,
    ],
  );
  const jumpRunId =
    jumpReady &&
    !presentedFeed.some((entry) => entry.type === "message" && entry.id === jumpToMessageId)
      ? messageFoldRunId(props.feed, jumpToMessageId, presentedFeed)
      : null;
  if (jumpRunId && !expandedTurnIds.has(jumpRunId)) {
    setInteractionState((current) => ({
      ...current,
      expandedTurnIds: new Set(current.expandedTurnIds).add(jumpRunId),
    }));
  }
  const setupPresentation = worktreeSetupPresentation({
    hasSetup: !!props.worktreeSetup,
    preparing: !!props.preparingWorktree,
  });
  const finishedSetupDetails =
    !props.worktreeSetup &&
    props.worktreeSetupDetails &&
    props.worktreeSetupDetails.snapshot.phase === "done" &&
    !props.worktreeSetupDetails.snapshot.stages.some((stage) => stage.status === "failed") &&
    worktreeSetupHandedOff(props.worktreeSetupDetails);
  const setupAnchorIndex = presentedFeed.findIndex(
    (entry) => entry.type === "message" && entry.message.role === "user",
  );
  const setupPrompt = presentedFeed[setupAnchorIndex];
  const setupRunId =
    setupPrompt?.type === "message"
      ? (setupPrompt.message.runId ??
        (presentedFeed.filter((entry) => entry.type === "message" && entry.message.role === "user")
          .length === 1
          ? (props.latestRun?.runId ?? `runless:${setupPrompt.id}`)
          : `runless:${setupPrompt.id}`))
      : null;
  const setupFoldRowId =
    props.worktreeSetup &&
    worktreeSetupHandedOff(props.worktreeSetup) &&
    props.worktreeSetup.snapshot.phase === "running"
      ? (presentedFeed.find(
          (entry, index) =>
            index > setupAnchorIndex && entry.type === "run-fold" && entry.runId === setupRunId,
        )?.id ?? null)
      : null;
  // The empty↔filled key below remounts the list and resets its imperative
  // content-inset override. Seed each fresh instance as it attaches with the
  // current overlay height before the scroll integration's next reaction;
  // on Android the declarative contentInset floor covers this same window.
  const listMountKey = `${feedThreadKey}:${presentedFeed.some((entry) => entry.type !== "thinking") ? "filled" : "empty"}`;
  const settling = feedHeaderHidden(presentedFeed.length > 0, landedListKey === listMountKey);
  // oxlint-disable-next-line goat/react-effect-budget -- A remounted list must cancel its pending reveal fallback and bound how long a large feed stays hidden waiting for onLoad.
  useEffect(() => {
    const mountRevealTimer = listMountKey.endsWith(":filled")
      ? setTimeout(() => setLandedListKey(listMountKey), 650)
      : null;
    return () => {
      if (mountRevealTimer !== null) clearTimeout(mountRevealTimer);
      if (landingFallback.current?.key === listMountKey) {
        clearTimeout(landingFallback.current.timer);
        landingFallback.current = null;
      }
    };
  }, [listMountKey]);
  const { contentInsetEndAdjustment } = props;
  const attachList = (list: LegendListRef | null) => {
    listRef.current = list;
    const bottom = contentInsetEndAdjustment.get();
    if (list && bottom > 0) list.reportContentInset({ bottom });
  };
  const jumpIndex = jumpReady
    ? presentedFeed.findIndex((entry) => entry.type === "message" && entry.id === jumpToMessageId)
    : null;
  const followsEnd = endFollowEnabled && !jumpReady;
  const reportLanding = (loaded: boolean) => {
    const state = listRef.current?.getState();
    if (
      state &&
      feedHasLanded({
        loaded,
        measured: state.contentLength > 0 && state.scrollLength > 0,
        distanceFromEnd: Math.max(0, state.contentLength - state.scrollLength - state.scroll),
        followsEnd,
        jumping: !!jumpToMessageId,
      })
    ) {
      setLandedListKey(listMountKey);
      if (landingFallback.current !== null) clearTimeout(landingFallback.current.timer);
      landingFallback.current = null;
    }
  };
  const historyAndEndPin = useThreadFeedHistoryAndEndPin({
    listRef,
    loadedListKeyRef,
    userScrollSessionRef,
    listMountKey,
    feedThreadKey,
    feedLength: props.feed.length,
    anchorTopInset,
    settling,
    followsEnd,
    jumpReady,
    disclosureToggleSettling,
    historyControls: props.historyControls,
    reportHeaderMaterialVisibility,
    reportLanding,
    transitionEndFollow,
  });
  const holdReturnEnd = () => {
    if (returnHoldTimerRef.current !== null) clearTimeout(returnHoldTimerRef.current);
    returnHoldTimerRef.current = setTimeout(() => {
      returnHoldTimerRef.current = null;
      setReturnFollowsEnd(false);
    }, FEED_RETURN_HOLD_MS);
  };
  const releaseReturnHold = () => {
    if (returnFrameRef.current !== null) cancelAnimationFrame(returnFrameRef.current);
    returnFrameRef.current = null;
    if (returnHoldTimerRef.current === null) return;
    clearTimeout(returnHoldTimerRef.current);
    returnHoldTimerRef.current = null;
    setReturnFollowsEnd(false);
  };
  // Back from another app or screen with something new: show the newest message and follow it.
  const landAtLatest = () => {
    clearUserScrollSettle();
    historyAndEndPin.onEndFollowReset();
    userScrollSessionRef.current = false;
    setDisclosureGap(null);
    cancelReflow();
    setReleasedAnchorId(props.anchorMessageId);
    transitionEndFollow({ type: "reset" });
    // Rows the resync appended have only estimated sizes; follow the end however far they grow.
    setReturnFollowsEnd(true);
    holdReturnEnd();
    if (returnFrameRef.current !== null) cancelAnimationFrame(returnFrameRef.current);
    returnFrameRef.current = requestAnimationFrame(() => {
      returnFrameRef.current = null;
      void listRef.current?.scrollToEnd({ animated: false });
    });
  };
  const returnLanding = useThreadFeedReturnLanding({
    tail: threadFeedTailSignature(props.feed),
    catchingUp: props.catchingUp ?? false,
    jumping: !!jumpToMessageId,
    landAtLatest,
  });
  // oxlint-disable-next-line goat/react-effect-budget -- Cancels a pending return scroll and its follow hold when the feed unmounts.
  useEffect(
    () => () => {
      if (returnFrameRef.current !== null) cancelAnimationFrame(returnFrameRef.current);
      if (returnHoldTimerRef.current !== null) clearTimeout(returnHoldTimerRef.current);
    },
    [],
  );
  const handleScrollBeginDrag = () => {
    clearUserScrollSettle();
    returnLanding.cancel();
    releaseReturnHold();
    historyAndEndPin.onUserScrollBegin();
    userScrollSessionRef.current = true;
    setLandedListKey(listMountKey);
    cancelReflow();
    // Pause before the first scroll event. Otherwise a stream update can run
    // maintainScrollAtEnd between touch-down and the drag leaving its threshold.
    transitionEndFollow({ type: "user-scroll-begin" });
  };
  const finishUserScroll = (releaseIsAtEnd?: boolean) => {
    clearUserScrollSettle();
    const userScrollSessionActive = userScrollSessionRef.current;
    userScrollSessionRef.current = false;
    transitionEndFollow({
      type: "user-scroll-end",
      // Without momentum, retain release position; stream growth during detection must not disable follow.
      isAtEnd: releaseIsAtEnd ?? listRef.current?.getState().isAtEnd ?? false,
      userScrollSessionActive,
    });
  };
  // Zero release velocity may still produce momentum; wait for native detection before ending the session.
  const handleScrollEndDrag = () => {
    clearUserScrollSettle();
    const releaseIsAtEnd = listRef.current?.getState().isAtEnd ?? false;
    userScrollSettleTimerRef.current = setTimeout(() => finishUserScroll(releaseIsAtEnd), 160);
  };
  const handleMomentumScrollBegin = () => {
    if (userScrollSessionRef.current) {
      clearUserScrollSettle();
    }
  };
  const handleMomentumScrollEnd = () => {
    finishUserScroll();
  };
  // ThreadDetailScreen remounts the feed per thread, so only a send resets following.
  useImperativeHandle(ref, () => ({
    resetEndFollow: () => {
      clearUserScrollSettle();
      returnLanding.cancel();
      releaseReturnHold();
      historyAndEndPin.onEndFollowReset();
      userScrollSessionRef.current = false;
      setDisclosureGap(null);
      cancelReflow();
      transitionEndFollow({ type: "reset" });
    },
  }));
  const landJump = useEffectEvent((index: number) => {
    returnLanding.cancel();
    releaseReturnHold();
    if (index !== -1) {
      historyAndEndPin.onEndFollowDisabled();
      setEndFollow(false);
      void listRef.current?.scrollToIndex({ index, viewPosition: 0.2, animated: false });
    }
    props.onJumpedToMessage?.();
  });
  // Z: a native list scroll after the commit that rendered its target row. The
  // row is often already measured, so no LegendList callback fires for that
  // commit, and setEndFollow notifies the parent, so it can't run during render.
  useEffect(() => {
    if (jumpIndex !== null) landJump(jumpIndex);
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Jumping to a different message whose row index is unchanged must still land the jump.
  }, [jumpToMessageId, jumpIndex]);

  const reflowLayout = () => ({
    rowsTop: FEED_PADDING_TOP + listHeaderSizeRef.current,
    headerInset: anchorTopInset,
  });
  const settleReflow = () => {
    reflowSettleTimerRef.current = null;
    const anchor = reflowAnchorRef.current;
    cancelReflow();
    const list = listRef.current;
    if (reflowAnchorsSizeChanges || !anchor || anchor === "end" || !list) return;
    if (userScrollSessionRef.current) return;
    if (loadedListKeyRef.current !== listMountKey) return;
    const target = resolveThreadFeedReflowScroll(anchor, list.getState(), reflowLayout());
    if (target) void list.scrollToIndex({ ...target, viewPosition: 0, animated: false });
  };
  const beginReflow = () => {
    // Until the list loads, its own initial end positioning owns the offset.
    if (loadedListKeyRef.current !== listMountKey) return;
    if (reflowAnchorRef.current === undefined) {
      const listState = listRef.current?.getState();
      const anchor =
        listState && !userScrollSessionRef.current
          ? resolveThreadFeedReflowAnchor(listState, reflowLayout(), endFollowEnabledRef.current)
          : null;
      reflowAnchorRef.current = anchor;
      if (anchor === "end" && !reflowAnchorsSizeChanges) {
        // The list may already have judged the first new sizes against its own threshold, so
        // pin the end once; the lifted threshold keeps it there as later rows re-measure.
        setReflowFollowsEnd(true);
        void listRef.current?.scrollToEnd({ animated: false });
      }
    }
    // Every re-measure restarts the countdown.
    if (reflowSettleTimerRef.current !== null) clearTimeout(reflowSettleTimerRef.current);
    reflowSettleTimerRef.current = setTimeout(
      settleReflow,
      reflowAnchorsSizeChanges ? FEED_REFLOW_HOLD_MS : FEED_REFLOW_SETTLE_MS,
    );
  };

  const holdReflowAnchor = () => {
    const anchor = reflowAnchorRef.current;
    if (anchor === "end") return Number.POSITIVE_INFINITY;
    const list = listRef.current;
    return anchor && list
      ? resolveThreadFeedReflowOffset(anchor, list.getState(), reflowLayout())
      : undefined;
  };

  const handleViewportLayout = (event: LayoutChangeEvent) => {
    const nextWidth = Math.round(event.nativeEvent.layout.width);
    const nextHeight = Math.round(event.nativeEvent.layout.height);
    // A native resize re-wraps the rows before JS hears of it. This event reaches JS ahead
    // of the row measurements it caused, since layout events are sent parent first.
    if (Math.abs(measuredViewportWidth - nextWidth) > 1) beginReflow();
    if (
      Math.abs(measuredViewportWidth - nextWidth) > 1 ||
      Math.abs(viewportHeight - nextHeight) > 1
    ) {
      setDisclosureGap(null);
    }
    setViewportWidth((current) => (Math.abs(current - nextWidth) > 1 ? nextWidth : current));
    setViewportHeight((current) => (Math.abs(current - nextHeight) > 1 ? nextHeight : current));
  };

  const anchoredEndSpace = resolveChatListAnchoredEndSpace(
    presentedFeed,
    anchorMessageId,
    (entry) => (entry.type === "message" ? entry.id : null),
    { anchorOffset: anchorTopInset + CHAT_LIST_ANCHOR_OFFSET },
  );
  const failedRunIds = useMemo(
    () => failedFeedRunIds(props.feed, props.latestRun),
    [props.feed, props.latestRun],
  );
  const terminalAssistantMessageIds = useMemo(() => {
    const terminalIdsByTurn = new Map<RunId, string>();
    for (const entry of props.feed) {
      if (entry.type === "message" && entry.message.role === "assistant" && entry.message.runId) {
        terminalIdsByTurn.set(entry.message.runId, entry.message.id);
      }
    }
    return new Set(terminalIdsByTurn.values());
  }, [props.feed]);
  const turnCopyTextByTerminalId = useMemo(
    () => deriveMobileTurnCopyTextByTerminalId(presentedFeed, terminalAssistantMessageIds),
    [presentedFeed, terminalAssistantMessageIds],
  );
  // The threads each run started or messaged, for the cards after its answer (folded work included).
  // Retain the previous Map identity when feed updates add unrelated rows so TurnThreadTargetsContext stays quiet.
  const [selectTurnThreadTargets] = useState(createTurnThreadTargetsCache);
  const turnThreadTargets = selectTurnThreadTargets(props.feed);
  // An interrupted run unfolds; a run that is no longer latest folds back.
  const [previousLatestRun, setPreviousLatestRun] = useState(props.latestRun);
  // A settling run folds its work above its reply; anchor the reply, not the user message above.
  const [settleAnchorId, setSettleAnchorId] = useState<string | null>(null);
  if (previousLatestRun !== props.latestRun) {
    setPreviousLatestRun(props.latestRun);
    setSettleAnchorId((anchor) =>
      nextSettleAnchorId(anchor, previousLatestRun, props.latestRun, presentedFeed),
    );
    const latest = props.latestRun;
    const previous = previousLatestRun;
    if (latest && previous) {
      if (latest.runId !== previous.runId) {
        if (expandedTurnIds.has(previous.runId)) {
          setInteractionState((current) => {
            const next = new Set(current.expandedTurnIds);
            next.delete(previous.runId);
            return { ...current, expandedTurnIds: next };
          });
        }
      } else if (previous.status === "running" && latest.status === "interrupted") {
        setInteractionState((current) => ({
          ...current,
          expandedTurnIds: new Set(current.expandedTurnIds).add(latest.runId),
        }));
      }
    }
  }

  // Timers and frames the feed schedules die with it.
  useEffect(
    () => () => {
      if (userScrollSettleTimerRef.current !== null) clearTimeout(userScrollSettleTimerRef.current);
      if (reflowSettleTimerRef.current !== null) clearTimeout(reflowSettleTimerRef.current);
      if (copyFeedbackTimeoutRef.current) clearTimeout(copyFeedbackTimeoutRef.current);
      if (disclosureMotionTimer.current !== null) clearTimeout(disclosureMotionTimer.current);
      if (disclosureSettleFrameRef.current !== null) {
        cancelAnimationFrame(disclosureSettleFrameRef.current);
      }
      if (disclosureSettleSecondFrameRef.current !== null) {
        cancelAnimationFrame(disclosureSettleSecondFrameRef.current);
      }
    },
    [userScrollSettleTimerRef],
  );

  const settleDisclosureAfterLayout = () => {
    if (disclosureSettleFrameRef.current !== null) {
      cancelAnimationFrame(disclosureSettleFrameRef.current);
    }
    if (disclosureSettleSecondFrameRef.current !== null) {
      cancelAnimationFrame(disclosureSettleSecondFrameRef.current);
    }
    disclosureSettleFrameRef.current = requestAnimationFrame(() => {
      disclosureSettleSecondFrameRef.current = requestAnimationFrame(() => {
        const listState = listRef.current?.getState();
        if (listState) {
          transitionEndFollow({
            type: "disclosure-settled",
            isAtEnd: listState.isAtEnd,
            userScrollSessionActive: userScrollSessionRef.current,
          });
        }
        disclosureAnchorKeyRef.current = null;
        historyAndEndPin.onDisclosureSettlingChange(false);
        setDisclosureToggleSettling(false);
        const motion = disclosureMotionRef.current;
        if (motion && !motion.playing) {
          const playing = { ...motion, playing: true };
          disclosureMotionRef.current = playing;
          setDisclosureLayout(playing);
          disclosureMotionTimer.current = setTimeout(
            () => {
              disclosureMotionRef.current = null;
              setDisclosureLayout(null);
              disclosureMotionTimer.current = null;
            },
            DISCLOSURE_DETAIL_DELAY_MS + DISCLOSURE_DETAIL_FADE_MS + 16,
          );
        }
        disclosureSettleFrameRef.current = null;
        disclosureSettleSecondFrameRef.current = null;
      });
    });
  };

  // The quiet-frame countdown's first frame lands after the disclosure's commit.
  // Every measured item-size change restarts it, so end maintenance cannot
  // wake between the data mutation and LegendList's final layout correction.
  const suspendEndScrollMaintenanceForDisclosure = (anchorKey: string | null) => {
    historyAndEndPin.onDisclosureSettlingChange(true);
    cancelReflow();
    const list = listRef.current;
    if (list && anchorKey && !reduceMotion) {
      const state = list.getState();
      const anchorIndex = state.indexByKey(anchorKey);
      if (anchorIndex !== undefined) {
        const anchor = state.positionAtIndex(anchorIndex);
        const anchorTop = state.elementAtIndex(anchorIndex)?.getBoundingClientRect().top;
        const positions = new Map<string, number>();
        for (let i = state.startBuffered; i <= state.endBuffered; i++) {
          const item = presentedFeed[i];
          if (!item) continue;
          const displayed =
            disclosureMotionRef.current &&
            state.elementAtIndex(i)?.firstElementChild?.getBoundingClientRect().top;
          positions.set(
            item.id,
            displayed != null && anchorTop !== undefined
              ? displayed - anchorTop
              : state.positionAtIndex(i) - anchor,
          );
        }
        const motion = {
          positions,
          anchorIndex,
          list,
          playing: false,
        };
        if (disclosureMotionTimer.current !== null) clearTimeout(disclosureMotionTimer.current);
        disclosureMotionRef.current = motion;
        setDisclosureLayout(motion);
      }
    }
    // Keep a short feed's bottom-alignment gap through collapse too; replacing it mid-frame moves the tap target.
    const first = list?.getState().elementAtIndex(0);
    if (first && headerEndRef.current) {
      const gap =
        first.getBoundingClientRect().top - headerEndRef.current.getBoundingClientRect().bottom;
      if (gap > 1) setDisclosureGap({ space: disclosureTopSpace + gap, tail: lastFeedId });
    }
    disclosureAnchorKeyRef.current = anchorKey;
    setDisclosureToggleSettling(true);
    settleDisclosureAfterLayout();
  };

  const handleItemSizeChanged = (info: { size: number; previous: number }) => {
    if (disclosureAnchorKeyRef.current !== null) settleDisclosureAfterLayout();
    if (settleAnchorId !== null) releaseSettleAnchorAfterLayout();
    if (returnHoldTimerRef.current !== null) holdReturnEnd();
    historyAndEndPin.handleItemSizeGrowth(info);
  };
  const settleAnchorIndex =
    settleAnchorId === null ? -1 : presentedFeed.findIndex((row) => row.id === settleAnchorId);
  const releaseSettleAnchorAfterLayout = useEffectEvent(() => {
    if (settleAnchorFrameRef.current !== null) cancelAnimationFrame(settleAnchorFrameRef.current);
    settleAnchorFrameRef.current = requestAnimationFrame(() => {
      settleAnchorFrameRef.current = requestAnimationFrame(() => {
        settleAnchorFrameRef.current = null;
        setSettleAnchorId(null);
      });
    });
  });
  // oxlint-disable-next-line goat/react-effect-budget -- the fold's rows measure after commit; release the anchor once they settle
  useEffect(() => {
    if (settleAnchorId === null) return;
    releaseSettleAnchorAfterLayout();
    return () => {
      if (settleAnchorFrameRef.current !== null) cancelAnimationFrame(settleAnchorFrameRef.current);
      settleAnchorFrameRef.current = null;
    };
  }, [settleAnchorId]);

  const shouldRestoreVisibleContentPosition = (entry: ThreadFeedRow, index: number) => {
    const disclosureAnchorKey = disclosureAnchorKeyRef.current;
    if (disclosureAnchorKey !== null) return entry.id === disclosureAnchorKey;
    return settleAnchorIndex < 0 || index >= settleAnchorIndex;
  };

  const maintainVisibleContentPosition = {
    data: true,
    size: true,
    shouldRestorePosition: shouldRestoreVisibleContentPosition,
  };

  const onCopyWorkRow = (rowId: string, value: string) => {
    copyTextWithHaptic(value, {
      target: "thread-work-row",
      feedback: "selection",
    });
    setInteractionState((current) => ({ ...current, copiedRowId: rowId }));
    if (copyFeedbackTimeoutRef.current) {
      clearTimeout(copyFeedbackTimeoutRef.current);
    }
    copyFeedbackTimeoutRef.current = setTimeout(() => {
      setInteractionState((current) =>
        current.copiedRowId === rowId ? { ...current, copiedRowId: null } : current,
      );
      copyFeedbackTimeoutRef.current = null;
    }, 1200);
  };

  const onToggleWorkGroup = (groupId: string, anchorKey?: string) => {
    suspendEndScrollMaintenanceForDisclosure(anchorKey ?? `work-toggle:${groupId}`);
    setInteractionState((current) => ({
      ...current,
      expandedWorkGroups: {
        ...current.expandedWorkGroups,
        [groupId]: !(current.expandedWorkGroups[groupId] ?? false),
      },
    }));
  };

  // Lone rows share their group's disclosure state so opened details survive a second call joining.
  const onToggleWorkRow = (rowId: string, anchorKey?: string, groupId?: string) => {
    suspendEndScrollMaintenanceForDisclosure(anchorKey ?? null);
    setInteractionState((current) => {
      const expanded = !(current.expandedWorkRows[rowId] ?? false);
      return {
        ...current,
        expandedWorkRows: { ...current.expandedWorkRows, [rowId]: expanded },
        ...(groupId === undefined
          ? {}
          : { expandedWorkGroups: { ...current.expandedWorkGroups, [groupId]: expanded } }),
      };
    });
  };

  const onToggleTurnFold = (runId: RunId) => {
    suspendEndScrollMaintenanceForDisclosure(`run-fold:${runId}`);
    setInteractionState((current) => {
      const next = new Set(current.expandedTurnIds);
      if (next.has(runId)) {
        next.delete(runId);
      } else {
        next.add(runId);
      }
      return { ...current, expandedTurnIds: next };
    });
  };

  const onPressPreview = (source: FilePreviewSource) => {
    markdownLinkRequest.current?.abort();
    openPreview(markdownLinkScope, { file: source });
  };

  // Without this, every row above the viewport is assumed to be
  // estimatedItemSize tall, and scrolling up through unmeasured content
  // corrects each row's height as it mounts — the feed visibly jumps.
  const getFixedItemSize = (entry: ThreadFeedRow) => {
    if (entry.type === "guest-pending") return undefined;
    if (entry.type === "pending-fold") return resolveThreadFeedFixedItemSize("run-fold");
    if (entry.type === "html-render") {
      const cachedHeight = getCachedWidgetHeight(entry.id);
      return htmlRenderRowHeight(
        cachedHeight ?? htmlRenderFrameHeight(entry.render, contentWidth),
      );
    }
    if (workRowSizing.fixedRowHeight === undefined || entry.checkpointSummary) {
      return undefined;
    }
    switch (entry.type) {
      case "run-fold":
        return resolveThreadFeedFixedItemSize(entry.type);
      case "work-toggle":
        return entry.thought ? undefined : WORK_GROUP_TOGGLE_HEIGHT;
      case "thinking":
        return THREAD_WORK_ROW_MIN_HEIGHT;
      case "activity-group":
        if (entry.activities[0]?.projectedItem.item.type === "subagent") {
          return undefined;
        }
        if (isContextCompactionActivityGroup(entry) || isContextHandoffActivityGroup(entry)) {
          return undefined;
        }
        if (
          entry.activities[0]?.groupedToolDetail &&
          entry.activities.every((activity) => activity.workEntry.itemType === "reasoning")
        ) {
          return undefined;
        }
        return entry.activities.some(
          (activity) => activity.prominent || expandedWorkRows[activity.id],
        )
          ? undefined
          : collapsedWorkLogHeight(entry.activities, entry.continuesWorkLog);
      default:
        return undefined;
    }
  };
  // Row geometry inputs mostly arrive as props with no handler here. LegendList
  // reads getFixedItemSize only when it renders, so its size cache is cleared
  // after the commit that hands it rows at the new geometry; clearing earlier
  // re-caches old sizes.
  const { textSizeKey } = workRowSizing;
  const hasHtmlRenders = presentedFeed.some((entry) => entry.type === "html-render");
  const previousRowGeometry = useRef({ textSizeKey, contentWidth });
  useLayoutEffect(() => {
    const previous = previousRowGeometry.current;
    if (previous.textSizeKey === textSizeKey && previous.contentWidth === contentWidth) return;
    previousRowGeometry.current = { textSizeKey, contentWidth };
    // Rows re-rendered at this width are measured in the next commit, after this effect.
    if (previous.contentWidth !== contentWidth) beginReflow();
    if (previous.textSizeKey !== textSizeKey || hasHtmlRenders) {
      listRef.current?.clearCaches({ mode: "sizes" });
    }
  }, [textSizeKey, contentWidth, hasHtmlRenders, beginReflow, listRef]);

  const renderItem = (info: { item: ThreadFeedRow; index: number }) => {
    const rowIsolation = deriveIsolatedFeedRowProps(info.item, {
      failedRunIds,
      terminalAssistantMessageIds,
      turnCopyTextByTerminalId,
      compactionLabelsByEntryId,
      unsettledTurnId,
      copiedRowId,
      dispatchingMessageId: props.dispatchingMessageId,
      canEditPending,
      expandedWorkRows,
    });
    return (
      <DisclosureRow
        key={info.item.id}
        itemKey={info.item.id}
        index={info.index}
        layout={disclosureLayout}
      >
        <MessageImageGalleryScope
          entry={info.item}
          environmentId={props.environmentId}
          threadId={props.threadId}
          workspaceRoot={props.workspaceRoot}
        >
          <ThreadMediaVisibility trackSizeVisible={rowTracksWidgetSizeVisible(info.item)}>
            <ThreadFeedMessageFrame
              entry={info.item}
              environmentId={props.environmentId}
              threadId={props.threadId}
              iconColor={iconSubtleColor}
            >
              <TurnThreadTargetsContext value={turnThreadTargets}>
                <FeedEntryShimmerContext value={info.index}>
                  <IsolatedFeedEntry
                    entry={info.item}
                    index={info.index}
                    appearanceKey={listAppearanceData}
                    isFailedRun={rowIsolation.isFailedRun}
                    isTerminalAssistantMessage={rowIsolation.isTerminalAssistantMessage}
                    turnCopyText={rowIsolation.turnCopyText}
                    compactionLabelTitle={rowIsolation.compactionLabelTitle}
                    compactionLabelCompacting={rowIsolation.compactionLabelCompacting}
                    isUnsettledTurn={rowIsolation.isUnsettledTurn}
                    copiedRowId={rowIsolation.copiedRowId}
                    isDispatchingPending={rowIsolation.isDispatchingPending}
                    canEditPending={rowIsolation.canEditPending}
                    rowExpandedKey={rowIsolation.rowExpandedKey}
                    render={() =>
                      renderFeedEntry(info, {
                      detailRef: stableDetailRef,
                      setupFoldRowId,
                      worktreeSetup: props.worktreeSetup ?? null,
                      setupDetailsOpen: setupDetails.isOpen,
                      onOpenSetupDetails: setupDetails.open,
                      formatMessageTime,
                      environmentId: props.environmentId,
                      offline: props.offline,
                      dispatchingMessageId: props.dispatchingMessageId,
                      onEditPendingMessage: props.onEditPendingMessage,
                      onUseArtifactTemplate: props.onUseArtifactTemplate,
                      threadId: props.threadId,
                      copiedRowId,
                      expandedWorkRows,
                      workRowSizing,
                      workGroupScrollPositions,
                      terminalAssistantMessageIds,
                      turnCopyTextByTerminalId,
                      unsettledTurnId,
                      compactionLabelsByEntryId,
                      failedRunIds,
                      onCopyWorkRow,
                      onToggleWorkGroup,
                      onToggleWorkRow,
                      onToggleTurnFold,
                      onOpenTurnDiff,
                      onPressPreview,
                      onPlaybackStart: onInlinePlaybackStart,
                      markdownLinkHandlers,
                      renderMarkdownImage,
                      renderViewedImage,
                      renderReasoning,
                      iconSubtleColor,
                      replyActionSize,
                      screenColor,
                      userBubbleColor,
                      markdownStyles,
                      reviewCommentColors,
                      reviewCommentBubbleWidth,
                      themeAppearance,
                      duoColumns,
                      userBubbleMaxWidth,
                      markdownContentWidth,
                      contentWidth,
                      threadTitle: props.threadTitle,
                      skills: props.skills,
                      workspaceRoot: props.workspaceRoot,
                      workflowOpening,
                    })
                  }
                />
              </FeedEntryShimmerContext>
              </TurnThreadTargetsContext>
          </ThreadFeedMessageFrame>
          {props.worktreeSetup && info.index === setupAnchorIndex ? (
            <WorktreeSetupCard
              key={props.threadId}
              {...props.worktreeSetup}
              detailsOpen={setupDetails.isOpen}
              onOpenDetails={setupDetails.open}
              foldAvailable={setupFoldRowId !== null}
            />
          ) : finishedSetupDetails && info.index === setupAnchorIndex ? (
            <WorktreeSetupDetailsLink onOpen={setupDetails.open} />
          ) : setupPresentation === "preparing" && info.index === setupAnchorIndex ? (
            <WorktreePreparingHeader />
          ) : null}
        </ThreadMediaVisibility>
      </MessageImageGalleryScope>
    </DisclosureRow>
    );
  };

  if (props.contentPresentation.kind === "unavailable" && props.queuedMessages.length === 0) {
    const canRetry =
      canRetryThreadContentPresentation(props.contentPresentation) &&
      props.onRetryLoad !== undefined;
    return (
      <ThreadFeedPlaceholder
        title={props.contentPresentation.title}
        detail={props.contentPresentation.detail}
        actionLabel={canRetry ? "Retry" : undefined}
        onAction={canRetry ? props.onRetryLoad : undefined}
        topInset={anchorTopInset}
        bottomInset={bottomContentInset}
        keyboardLift={props.placeholderKeyboardLift}
        horizontalPadding={horizontalPadding}
        contentSideInsets={props.contentSideInsets}
      />
    );
  }

  if (
    props.contentPresentation.kind === "loading" &&
    presentedFeed.length === 0 &&
    props.queuedMessages.length === 0
  ) {
    return (
      <ThreadFeedPlaceholder
        loading
        title="Syncing conversation…"
        detail="Loading recent messages from the host."
        topInset={anchorTopInset}
        bottomInset={bottomContentInset}
        keyboardLift={props.placeholderKeyboardLift}
        horizontalPadding={horizontalPadding}
        contentSideInsets={props.contentSideInsets}
      />
    );
  }

  return (
    <PresentationSource identifier={fileShareSourceIdentifier} style={{ flex: 1 }}>
      <View className="flex-1" onLayout={handleViewportLayout}>
        <View className="flex-1">
          {/* oxlint-disable-next-line goat/require-registered-list-scroll -- ThreadFeedScrollView is passed through the iOS-only spread below; the prop rejects undefined. */}
          <KeyboardAwareLegendList
            ref={attachList}
            // LegendList cannot see adjustedContentInset; remount so initial positioning waits for UIKit attachment.
            key={listMountKey}
            // Thread rows hold stateful disclosures/media/webviews; keep remount-on-reuse explicit to silence LegendList's default warning.
            recycleItems={false}
            style={settling ? { flex: 1, opacity: 0 } : { flex: 1 }}
            // RN 0.81+ drops inset-area touches (facebook/react-native#54123), making blank post-send space unscrollable.
            applyWorkaroundForContentInsetHitTestBug
            {...(Platform.OS === "ios" ? { ScrollViewComponent: ThreadFeedScrollView } : {})}
            // Horizontal Duo reservations are already included in the row padding.
            contentInsetAdjustmentBehavior={
              usesNativeAutomaticInsets
                ? duoColumns && props.layoutVariant === "split"
                  ? "scrollableAxes"
                  : "automatic"
                : "never"
            }
            automaticallyAdjustsScrollIndicatorInsets={usesNativeAutomaticInsets}
            {...(usesNativeAutomaticInsets
              ? {
                  // Manual contentInset zeroes UIKit's automatic header inset and scroll-edge region; derive it from the transparent header.
                  scrollIndicatorInsets: { top: 0, left: 0, right: 0, bottom: 0 },
                }
              : { scrollIndicatorInsets: { top: topContentInset, bottom: 0 } })}
            {...(anchoredEndSpace ? { anchoredEndSpace } : {})}
            // Patched LegendList math must allow -headerInset so short-content end scrolls rest below the header.
            contentInsetStartAdjustment={usesNativeAutomaticInsets ? anchorTopInset : 0}
            contentInsetEndAdjustment={props.contentInsetEndAdjustment}
            keyboardOffset={props.keyboardOffset}
            // UIKit adds the safe-area bottom to raw contentInset; ThreadDetailScreen under-reports it.
            // Include that extra inset in LegendList's scroll math so end scrolls reach the resting offset.
            contentInsetEndStaticAdjustment={usesNativeAutomaticInsets ? insets.bottom : 0}
            // Seed composer height until keyboard integration reports it, or Android's initial end scroll runs too early.
            {...(initialContentInset ? { contentInset: initialContentInset } : {})}
            adjustedInsetCompensation={usesNativeAutomaticInsets ? insets.bottom : 0}
            freeze={props.freeze}
            // Follow the measured end immediately; animating estimates races row measurement on acknowledgement.
            maintainScrollAtEnd={
              disclosureToggleSettling || props.sendingWithKeyboard || !followsEnd
                ? false
                : {
                    animated: false,
                    on: {
                      dataChange: true,
                      itemLayout: true,
                      layout: true,
                    },
                  }
            }
            // A reflow or initial settling grows tall rows well past the near-end threshold
            // that otherwise lets a status-bar tap leave the end.
            maintainScrollAtEndThreshold={
              reflowFollowsEnd || returnFollowsEnd || settling
                ? Number.POSITIVE_INFINITY
                : undefined
            }
            sizeChangeAnchor={reflowAnchorsSizeChanges ? holdReflowAnchor : undefined}
            maintainVisibleContentPosition={
              (followsEnd && !disclosureToggleSettling) ||
              (disclosureToggleSettling && disclosureTopSpace > 0)
                ? false
                : maintainVisibleContentPosition
            }
            data={presentedFeed}
            extraData={listExtraData}
            renderItem={renderItem}
            viewabilityConfig={THREAD_MEDIA_VIEWABILITY_CONFIG}
            keyExtractor={(entry) => entry.id}
            getItemType={(entry) => resolveThreadFeedItemType(entry, terminalAssistantMessageIds)}
            getFixedItemSize={getFixedItemSize}
            // Native layout transitions retain stale row positions during sync, even at duration zero.
            onItemSizeChanged={handleItemSizeChanged}
            drawDistance={500}
            keyboardShouldPersistTaps="always"
            keyboardDismissMode="none"
            keyboardLiftBehavior={props.sendingWithKeyboard ? "persistent" : "whenAtEnd"}
            // Seed viewport size to skip programmatic attach-time positioning, which races UIKit's adjustedContentInset.
            {...(viewportHeight > 0 && viewportWidth > 0
              ? { estimatedListSize: { height: viewportHeight, width: viewportWidth } }
              : {})}
            // Enable overflow: RN scrollTo clamps against raw insets and ignores the automatic header inset.
            scrollToOverflowEnabled
            estimatedItemSize={180}
            alignItemsAtEnd
            initialScrollAtEnd
            onLoad={() => {
              loadedListKeyRef.current = listMountKey;
              setLoadedListKey(listMountKey);
              if (landingFallback.current !== null) clearTimeout(landingFallback.current.timer);
              landingFallback.current = {
                key: listMountKey,
                timer: setTimeout(() => setLandedListKey(listMountKey), 500),
              };
              reportLanding(true);
            }}
            // Row positions start below the header; the reflow anchor converts between them.
            onMetricsChange={(metrics) => {
              listHeaderSizeRef.current = metrics.headerSize;
              reportLanding(loadedListKeyRef.current === listMountKey);
            }}
            onScroll={historyAndEndPin.handleScroll}
            onScrollBeginDrag={handleScrollBeginDrag}
            onScrollEndDrag={handleScrollEndDrag}
            onMomentumScrollBegin={handleMomentumScrollBegin}
            onMomentumScrollEnd={handleMomentumScrollEnd}
            scrollEventThrottle={16}
            ListHeaderComponent={
              <View style={settling ? { opacity: 0 } : undefined}>
                {usesNativeAutomaticInsets ? null : <View style={{ height: topContentInset }} />}
                {setupAnchorIndex < 0 && props.worktreeSetup ? (
                  <WorktreeSetupCard
                    key={props.threadId}
                    {...props.worktreeSetup}
                    detailsOpen={setupDetails.isOpen}
                    onOpenDetails={setupDetails.open}
                    foldAvailable={setupFoldRowId !== null}
                  />
                ) : null}
                {setupAnchorIndex < 0 && finishedSetupDetails ? (
                  <WorktreeSetupDetailsLink onOpen={setupDetails.open} />
                ) : null}
                {setupAnchorIndex < 0 && setupPresentation === "preparing" ? (
                  <WorktreePreparingHeader />
                ) : null}
                {props.historyControls ? (
                  <ThreadFeedLoadEarlierControl
                    {...props.historyControls}
                    onLoadEarlier={() => {
                      returnLanding.cancel();
                      historyAndEndPin.triggerLoadEarlier();
                    }}
                  />
                ) : null}
                <View ref={headerEndRef} collapsable={false} />
              </View>
            }
            ListFooterComponent={
              props.pendingHandoff || props.statusLines?.length ? (
                <View>
                  {props.pendingHandoff ? (
                    <ThreadHandoffDivider
                      environmentId={props.environmentId}
                      endpoints={props.pendingHandoff}
                      iconColor={iconSubtleColor}
                      surfaceColor={screenColor}
                      label="Context handoff pending"
                    />
                  ) : null}
                  {props.statusLines?.map((line) => (
                    <ThreadStatusLine key={line.key} line={line} iconColor={iconSubtleColor} />
                  ))}
                </View>
              ) : null
            }
            contentContainerStyle={{
              ...(props.fitShortFeedToViewport ? { minHeight: "100%" } : {}),
              paddingTop: FEED_PADDING_TOP + disclosureTopSpace,
              paddingLeft: contentHorizontalPadding + contentLeftInset,
              paddingRight: contentHorizontalPadding + contentRightInset,
            }}
          />
        </View>
        {presentedFeed.length === 0 &&
        !props.worktreeSetup &&
        setupPresentation !== "preparing" &&
        props.activeWorkStartedAt === null &&
        props.contentPresentation.kind === "ready" ? (
          <View
            pointerEvents="none"
            style={[StyleSheet.absoluteFill, { left: contentLeftInset, right: contentRightInset }]}
          >
            <ThreadFeedPlaceholder
              title="No conversation yet"
              detail="Ask the agent to inspect the repo, run a command, or continue the active thread."
              topInset={anchorTopInset}
              bottomInset={bottomContentInset}
              keyboardLift={props.placeholderKeyboardLift}
              horizontalPadding={horizontalPadding}
            />
          </View>
        ) : null}
        {setupDetails.isOpen && props.worktreeSetupDetails ? (
          <WorktreeSetupDetails {...props.worktreeSetupDetails} onClose={setupDetails.close} />
        ) : null}
        <VideoPreviewModal source={expandedVideo} onRequestClose={closeVideoPreview} />
        <FilePreviewModal source={expandedFile} onRequestClose={closeFilePreview} />
      </View>
    </PresentationSource>
  );
});

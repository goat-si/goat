import type { ThreadStatusLineModel } from "../thread-status-line";
import type { MarkdownStyleSets } from "../threadMarkdownStyles";
import type { MarkdownLinkHandlers } from "../AssistantMarkdownBlocks";
import type { WorktreeSetupCardProps } from "../worktree-setup-card";
import type { LegendListRef } from "@legendapp/list/react-native";
import type { PullRefreshBinding } from "../../../state/use-environment-pull-refresh";
import type { HandoffEndpoints } from "@goat2/client-runtime/handoff";
import type { ThreadCheckpointSummary } from "@goat2/client-runtime/state/thread-checkpoints";
import type { WorkflowOpening } from "@goat2/client-runtime/state/subagentRuntime";
import {
  ThreadId,
  type EnvironmentId,
  type MessageId,
  type RunId,
  type ScopedThreadRef,
} from "@goat2/contracts";
import type { ToolCallVisibility } from "@goat2/contracts/settings";
import type { CodexArtifactTemplate } from "@goat2/client/codex-artifact-templates";
import type { ReactNode, RefObject } from "react";
import type { FilePreviewSource } from "../../../components/FilePreviewModal";
import type { SharedValue } from "react-native-reanimated";
import type {
  MarkdownImageRenderer,
  SelectableMarkdownSkill,
} from "../../../native/SelectableMarkdownText";
import type { ThreadFeedHistoryControls } from "../ThreadFeedLoadEarlierControl";
import type { ReviewCommentColors } from "../../review/ReviewCommentCard";
import { deriveThreadWorkLogSizing, type LayoutVariant } from "../../../lib/layout";
import type { ThreadFeedEntry, ThreadFeedLatestRun } from "../../../lib/threadActivity";
import type { ThreadContentPresentation } from "../threadContentPresentation";
import type { ThreadWorkGroupScrollPosition } from "../thread-feed-live-follow";
import type { QueuedThreadMessage } from "../../../state/thread-outbox-model";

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
  /** A pull on the timeline's top edge; offered only once the conversation's start is loaded. */
  readonly pullRefresh?: PullRefreshBinding | null;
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

/** Everything a feed row reads to render, handed to each row by ThreadFeed's renderItem. */
export type FeedEntryRenderProps = Pick<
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
  };

/** Row disclosures and copy feedback the feed holds for its rows. */
export type ThreadFeedInteractionState = {
  readonly copiedRowId: string | null;
  readonly expandedWorkGroups: Record<string, boolean>;
  readonly expandedWorkRows: Record<string, boolean>;
  readonly expandedTurnIds: ReadonlySet<RunId>;
};

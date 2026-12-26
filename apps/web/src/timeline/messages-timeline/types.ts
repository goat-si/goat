import type { BotWorkNotice } from "../../bot-home/botWorkNotices.ts";
import type { CloudRunCard } from "@goat2/client/runtime/state/cloudTask";
import type { MediaGenCardData } from "@goat2/client";
import type { WorkLogLineCounts } from "@goat2/client/line-counts";
import type { contextCompactionTokenCounts } from "@goat2/client/runtime/work-log/presentation";
import type { ToolGroupSummaryKind } from "@goat2/client/work-log";
import type {
  MessageId,
  OrchestrationV2ProjectedTurnItem,
  RunAttemptId,
  RunId,
  ThreadId,
  TurnItemId,
  WorktreeSetupSnapshot,
} from "@goat2/contracts";
import type { ToolCallVisibility } from "@goat2/contracts/settings";
import type { GoatMcpToolPresentation } from "@goat2/client/runtime/shared/goatMcpToolPresentation";
import type { HtmlRenderReference } from "@goat2/client/html-render";
import type { McpAppReference } from "@goat2/client/mcp-app";
import type { TimelineEntry, WorkLogEntry } from "../../session-logic";
import type { ChatMessage, ProposedPlan, TurnDiffSummary } from "../../types";
import type { TurnArtifactTarget } from "../../components/chat/turnArtifactTargets";
import type { TimelineLatestRun } from "../../components/chat/timelineLatestRun";
import type { TurnThreadTarget } from "../../components/chat/turnThreadTargets";
import type { HostFoldedTurn } from "./turnFolds";

export interface TimelineDurationMessage {
  id: string;
  role: "user" | "assistant" | "system";
  createdAt: string;
  updatedAt: string;
  streaming: boolean;
}

export type MessagesTimelineRow = MessagesTimelineRowContent & {
  readonly continuesWorkLog?: boolean;
  /** GOAT 2 Bot chat: speaker gap and bubble group decided from the rows in page order (timeline/botChatRhythm.ts),
   * drawn as data-bot-* attributes on the row so it paints once with its final spacing. */
  readonly botRhythm?: BotRowRhythm;
};

export interface BotRowRhythm {
  /** A message row: "tight" after a message from the same speaker, else "speaker". */
  readonly gap?: "tight" | "speaker";
  /** An assistant bubble's place in a run of consecutive bot bubbles. */
  readonly group?: "single" | "first" | "middle" | "last";
  /** An answer meta row inside a bubble group (only the group's last meta row shows). */
  readonly metaHidden?: true;
}

type MessagesTimelineRowContent =
  | {
      kind: "cloud-run";
      id: string;
      createdAt: string | null;
      card: CloudRunCard;
    }
  | {
      kind: "worktree-setup";
      id: string;
      createdAt: string | null;
      snapshot: WorktreeSetupSnapshot;
      embedded: boolean;
    }
  | {
      kind: "work";
      id: string;
      createdAt: string;
      groupedEntries: WorkLogEntry[];
      isExpandedToolGroup: boolean;
      displayLabel?: string;
      /** Count of consecutive identical unresolved failed tool calls coalesced into this row. */
      repeatCount?: number;
      /** The changed files of a run that failed before any assistant text, drawn under the row with its error. */
      turnDiffSummary?: TurnDiffSummary | undefined;
    }
  | {
      kind: "work-live";
      id: string;
      createdAt: string;
      entry: WorkLogEntry;
      groupedEntries: WorkLogEntry[];
      groupId: string;
      expanded: boolean;
      active: boolean;
      thought?: WorkLogEntry;
    }
  | {
      kind: "working";
      id: string;
      createdAt: string | null;
      survivingRestartNotice?: string | null;
      /** A running compaction owns the working row, so its divider appears only once it ends. */
      compacting?: true;
    }
  | {
      kind: "thinking";
      id: string;
      createdAt: string | null;
      label?: string;
      groupId?: string;
      expanded?: boolean;
    }
  | {
      kind: "work-toggle";
      id: string;
      createdAt: string;
      runId?: RunId | null;
      groupId: string;
      hiddenCount: number;
      expanded: boolean;
      summary: string;
      summaryKind: ToolGroupSummaryKind;
      toolSurface?: WorkLogEntry["toolSurface"];
      toolIcon?: WorkLogEntry["toolIcon"];
      summaryToolIcon?: "browser" | "device" | "goat2" | "pull-request";
      hasFailure: boolean;
      /** Total elapsed milliseconds for the group, when measured; UI renders only when >= 5s. */
      durationMs?: number;
      /** Total lines added and removed, for a group of edits that all reported counts. */
      lineCounts?: WorkLogLineCounts;
    }
  | {
      /** Images the agent opened or generated in the tool group above, kept visible while collapsed. */
      kind: "viewed-images";
      id: string;
      createdAt: string;
      paths: ReadonlyArray<string>;
      toolImages?: ReadonlyArray<InlineToolOutputImageRef>;
    }
  | {
      kind: "turn-fold";
      memoryUserRow?: Extract<MessagesTimelineRowContent, { kind: "message" }>;
      deferredWorkItemIds?: ReadonlyArray<string>;
      /** The host's replay left this turn's work out (Perf-R6a): opening the row loads it. */
      hostFold?: { readonly loading: boolean; readonly error: string | null };
      id: string;
      createdAt: string;
      runId: RunId;
      status: TurnFoldStatus;
      duration: string | null;
      expanded: boolean;
    }
  | {
      kind: "attempt-fold";
      deferredWorkItemIds?: ReadonlyArray<string>;
      id: string;
      createdAt: string;
      runId: RunId;
      attemptId: RunAttemptId;
      label: string;
      expanded: boolean;
    }
  | {
      kind: "context-compaction";
      id: string;
      createdAt: string;
      label: string;
      tokenCounts: ReturnType<typeof contextCompactionTokenCounts>;
      active: boolean;
      /** Replaces "Context compacted" when GOAT compacted without being asked. */
      title?: string;
      failed?: true;
      /** The provider's reason, when a failed compaction gave one. */
      failure?: string;
    }
  | {
      kind: "message";
      showMemoryWork?: boolean;
      id: string;
      createdAt: string;
      message: ChatMessage;
      /** Bot chat: the same bot's next messages, folded into this row (bot-home/botChatRows.ts). */
      agentUpdates?: ReadonlyArray<ChatMessage>;
      projectedItem?: OrchestrationV2ProjectedTurnItem;
      durationStart: string;
      showAssistantMeta: boolean;
      suppressEmptyResponse?: boolean;
      showAssistantCopyButton: boolean;
      assistantCopyStreaming: boolean;
      assistantCopyText?: string | undefined;
      assistantTurnDiffSummary?: TurnDiffSummary | undefined;
      revertTurnCount?: number | undefined;
    }
  | {
      kind: "thread-cards";
      id: string;
      createdAt: string;
      runId: RunId;
      targets: ReadonlyArray<TurnThreadTarget>;
    }
  | {
      /** GOAT 2 (ART-UX): the artifacts the run created or updated, as chips after its answer. */
      kind: "artifact-cards";
      id: string;
      createdAt: string;
      runId: RunId;
      targets: ReadonlyArray<TurnArtifactTarget>;
    }
  | {
      /** Bot chat: results the host reported for the bot's workers and schedules (bot-home/botWorkNotices.ts). */
      kind: "bot-work";
      id: string;
      createdAt: string;
      results: ReadonlyArray<BotWorkNotice>;
    }
  | {
      kind: "assistant-meta";
      projectedItem?: OrchestrationV2ProjectedTurnItem;
      id: string;
      createdAt: string;
      message: ChatMessage;
      showAssistantCopyButton: boolean;
      assistantCopyStreaming: boolean;
      assistantCopyText?: string | undefined;
    }
  | {
      kind: "event";
      id: string;
      createdAt: string;
      projectedItem: OrchestrationV2ProjectedTurnItem;
      subagents?: ReadonlyArray<OrchestrationV2ProjectedTurnItem>;
      /** The changed files of a run that ended before any assistant text, drawn under its end row. */
      turnDiffSummary?: TurnDiffSummary | undefined;
    }
  | {
      kind: "proposed-plan";
      id: string;
      createdAt: string;
      proposedPlan: ProposedPlan;
    }
  | {
      kind: "html-render";
      id: string;
      createdAt: string;
      htmlRender: HtmlRenderReference;
    }
  | Extract<TimelineEntry, { kind: "sent-message" }>
  | {
      kind: "mcp-app";
      id: string;
      createdAt: string;
      sourceThreadId: ThreadId;
      itemId: TurnItemId;
      revision: string;
      mcpApp: McpAppReference;
    };

export interface StableMessagesTimelineRowsState {
  byId: Map<string, MessagesTimelineRow>;
  result: MessagesTimelineRow[];
}

export type TimelineToolPresentation = GoatMcpToolPresentation;

export interface InlineToolOutputImageRef {
  readonly threadId: ThreadId;
  readonly itemId: TurnItemId;
  readonly index: number;
  readonly label: string;
  readonly mediaGen?: MediaGenCardData;
}

export type TurnFoldStatus = "worked" | "stopped" | "continued";

export type MessagesTimelineRowsInput = {
  timelineEntries: ReadonlyArray<TimelineEntry>;
  latestRun?: TimelineLatestRun | null;
  usageLimitRunId?: RunId | null;
  runningRunId?: RunId | null;
  expandedRunIds?: ReadonlySet<RunId>;
  /** Settled turns the host's replay folded (Perf-R6a), by run: their fold rows show and load the work on open. */
  hostFoldedTurns?: ReadonlyMap<RunId, HostFoldedTurn> | undefined;
  /** Request ids still open in the log, plus `runId/itemId` for each. A question keeps its preceding message while its id is here or it is answered. */
  openRequestIds?: ReadonlySet<string> | undefined;
  /** Request ids a person answered in the log, keyed like `openRequestIds`. Such a question keeps its preceding message too (#6296). */
  answeredRequestIds?: ReadonlySet<string> | undefined;
  expandedAttemptIds?: ReadonlySet<RunAttemptId>;
  expandedWorkGroupIds?: ReadonlySet<string>;
  isWorking: boolean;
  /** Native subagent work has no app run; runless entries form the live response. */
  runlessWorkActive?: boolean;
  activeTurnStartedAt?: string | null;
  turnDiffSummaries: ReadonlyArray<TurnDiffSummary>;
  supportsConversationRollback: boolean;
  threadStartCheckpointAvailable?: boolean;
  availableRevertTurnCounts?: ReadonlySet<number> | undefined;
  liveAgentTaskIds?: ReadonlySet<string> | undefined;
  worktreeSetup?: WorktreeSetupSnapshot | null;
  cloudRun?: CloudRunCard | null;
  toolCallVisibility?: ToolCallVisibility;
  revealedMessageId?: MessageId | null;
};

export interface MessagesTimelineRowsProjection {
  readonly input: MessagesTimelineRowsInput;
  readonly rows: MessagesTimelineRow[];
}

/**
 * Runless (imported V1) turns and work after a steer fold under synthetic
 * keys, so the entry's own run id is not enough to open them.
 */
export type TimelineFoldInput = Pick<
  MessagesTimelineRowsInput,
  | "timelineEntries"
  | "latestRun"
  | "isWorking"
  | "runlessWorkActive"
  | "runningRunId"
  | "toolCallVisibility"
  | "revealedMessageId"
  | "openRequestIds"
  | "answeredRequestIds"
>;

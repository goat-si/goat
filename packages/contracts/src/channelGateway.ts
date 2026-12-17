import { BotProposalFields } from "./botProfile.ts";
import * as Schema from "effect/Schema";

import { BotColor, BotId, BotProfile, BotRole } from "./botProfile.ts";
import { AuthEnvironmentScopes } from "./auth.ts";
import {
  AuthSessionId,
  EnvironmentId,
  IsoDateTime,
  MachineNodeId,
  NonNegativeInt,
  PositiveInt,
  ThreadId,
  TrimmedNonEmptyString,
} from "./baseSchemas.ts";
import {
  ChannelChildWork,
  ChannelChildWorkId,
  ChannelChildWorkState,
  GoatBotWorkKind,
} from "./channelChildWork.ts";
import { ChatAttachment } from "./chatAttachment.ts";
import {
  ChannelActorRef,
  ChannelBindingId,
  ChannelConversationId,
  ChannelDeliveryErrorCode,
  ChannelDeliveryId,
  ChannelInputId,
  ChannelKind,
  ChannelQuestionId,
  ChannelReceptionId,
  ChannelReplyAddress,
  ChannelTaskId,
} from "./channelCommon.ts";
import {
  ChannelBotRef,
  ChannelTask,
  ChannelTaskChip,
  ChannelTaskStatus,
  ChannelWorkerRef,
  ChannelTaskDoneMeans,
  ChannelTaskAttemptEvidence,
} from "./channelLedger.ts";
import { ChannelDeliverableView } from "./channelDeliverables.ts";
import { ChannelTaskNeedsYou, ChannelTaskPullRequest } from "./channelWorkerObservation.ts";
import { RuntimeMode } from "./providerPolicy.ts";
import { ModelSelection } from "./modelSelection.ts";
import { GoatBotHomeClaim } from "./settings.ts";

/**
 * The one door channel input comes through. Every transport (the GOAT bot, Slack, MCP agents)
 * hands the gateway the same message shape and gets the same durable receipt back. The receipt
 * confirms storage only; the reply arrives later through the conversation's reply address.
 */

// The same fence keys a phone's roster, confirmation read and queued message.
const ChannelPoolOwner = Schema.Struct({
  clusterId: TrimmedNonEmptyString,
  nodeId: TrimmedNonEmptyString,
  generation: Schema.String,
  rosterRevision: Schema.String,
});

/**
 * A normalized inbound message. `kind`, `connectionId`, `actor`, and `replyAddress` are
 * checked against the caller's authenticated context; a caller cannot pick them freely.
 */
export const ChannelInboundMessage = Schema.Struct({
  kind: ChannelKind,
  connectionId: TrimmedNonEmptyString,
  conversationKey: TrimmedNonEmptyString,
  externalMessageId: TrimmedNonEmptyString,
  /** Scoped per owner, kind, and connection. The same key with different content is rejected. */
  idempotencyKey: TrimmedNonEmptyString,
  actor: ChannelActorRef,
  replyAddress: ChannelReplyAddress,
  text: Schema.String,
  attachments: Schema.Array(ChatAttachment),
  receivedAt: IsoDateTime,
  intent: Schema.Literals(["message", "report", "answer"]),
  taskId: Schema.optional(ChannelTaskId),
  questionId: Schema.optional(ChannelQuestionId),
  /**
   * GOAT bot chat only: the bot this message is addressed to (picked with `@` in the composer). The host delivers it,
   * as the person's own message, to that bot's chat and answers with that chat as `conversationId`; a bot that cannot
   * take it (unknown, archived) is refused with `not_found` and `deliverableProblem`, never sent to the current bot.
   */
  targetBotId: Schema.optional(BotId),
  /** The committed Hub destination when this message entered the phone outbox. */
  expectedPoolOwner: Schema.optional(ChannelPoolOwner),
});
export type ChannelInboundMessage = typeof ChannelInboundMessage.Type;

export const ChannelIngestInput = ChannelInboundMessage;
export type ChannelIngestInput = ChannelInboundMessage;

/**
 * `rejected` is a result, not an error: input from an unlinked account comes back rejected,
 * with a link notice already committed for delivery to its reply address.
 */
export const ChannelIngestState = Schema.Literals([
  "accepted",
  "processing",
  "replied",
  "rejected",
]);
export type ChannelIngestState = typeof ChannelIngestState.Type;

export const ChannelIngestResult = Schema.Struct({
  inputId: ChannelInputId,
  conversationId: ChannelConversationId,
  bindingId: ChannelBindingId,
  receptionId: Schema.optional(ChannelReceptionId),
  /** True when this idempotency key was already stored; nothing ran twice. */
  duplicate: Schema.Boolean,
  state: ChannelIngestState,
  acceptedAt: IsoDateTime,
  /** Empty until reception decides; read them later with getInput. */
  taskIds: Schema.Array(ChannelTaskId),
  /** For GOAT bot input, the orchestration sequence that recorded the user message. */
  timelineSequence: Schema.optional(Schema.Number),
});
export type ChannelIngestResult = typeof ChannelIngestResult.Type;

export const ChannelInputSnapshot = Schema.Struct({
  ...ChannelIngestResult.fields,
  readAt: Schema.optional(IsoDateTime),
  reply: Schema.optional(
    Schema.Struct({
      text: Schema.String,
      sentAt: Schema.optional(IsoDateTime),
      inReplyToInputId: ChannelInputId,
    }),
  ),
  failure: Schema.optional(
    Schema.Struct({
      reason: TrimmedNonEmptyString,
      message: Schema.String,
    }),
  ),
});
export type ChannelInputSnapshot = typeof ChannelInputSnapshot.Type;

export const ChannelOutboundKind = Schema.Literals([
  "receipt",
  "result",
  "question",
  "failure",
  "task_chip",
]);
export type ChannelOutboundKind = typeof ChannelOutboundKind.Type;

/** One delivery to a transport. Delivery is at least once; `deliveryId` stays the same on retry. */
export const ChannelOutboundMessage = Schema.Struct({
  followApproval: Schema.optionalKey(
    Schema.Struct({
      sessionId: AuthSessionId,
      principalId: Schema.String,
      instance: Schema.optionalKey(Schema.Struct({ key: Schema.String, id: Schema.String })),
    }),
  ),
  deliveryId: ChannelDeliveryId,
  destination: ChannelReplyAddress,
  kind: ChannelOutboundKind,
  text: Schema.String,
  inReplyToInputId: Schema.optional(ChannelInputId),
  taskId: Schema.optional(ChannelTaskId),
  taskVersion: Schema.optional(PositiveInt),
  /** The attempt of the task this message speaks for; servers before it omit it. */
  taskGeneration: Schema.optional(PositiveInt),
  chip: Schema.optional(ChannelTaskChip),
  /** The original requester to tag, such as a Slack user id. */
  mentionActorId: Schema.optional(TrimmedNonEmptyString),
  /** A Slack notice visible only to this user. */
  slackPrivateNotice: Schema.optionalKey(
    Schema.Struct({
      userId: TrimmedNonEmptyString,
      text: TrimmedNonEmptyString,
    }),
  ),
  /** Display name of the member bot posting a Slack reply. */
  slackBotName: Schema.optionalKey(TrimmedNonEmptyString),
  /** Answers a question offers; transports without buttons list them in the text. */
  options: Schema.optional(Schema.Array(TrimmedNonEmptyString)),
  questionId: Schema.optional(ChannelQuestionId),
  /**
   * Progress before the answer, such as a milestone or where the work runs. Channels that keep
   * every message send only one such message; anything else always goes.
   */
  interim: Schema.optional(Schema.Literal(true)),
  /** See ChannelMessageMeta.questionKind. */
  questionKind: Schema.optional(Schema.Literal("task")),
  /**
   * Reception's committed decision about a person's answer from a task question's card, for the
   * GOAT bot to record on that person's message (ChannelMessageMeta.answersQuestionId).
   */
  personAnswer: Schema.optional(
    Schema.Struct({ answersQuestionId: Schema.NullOr(ChannelQuestionId) }),
  ),
});
export type ChannelOutboundMessage = typeof ChannelOutboundMessage.Type;

export const ChannelDeliveryReceipt = Schema.Struct({
  deliveryId: ChannelDeliveryId,
  acceptedAt: IsoDateTime,
  externalMessageId: Schema.optional(TrimmedNonEmptyString),
});
export type ChannelDeliveryReceipt = typeof ChannelDeliveryReceipt.Type;

/** Creates a one-time code that links an external account to this server's owner. */
export const ChannelIdentityLinkCreateInput = Schema.Struct({
  connectionId: TrimmedNonEmptyString,
  runtimeModeCeiling: RuntimeMode,
  grantedScopes: Schema.optional(AuthEnvironmentScopes),
  expiresInSeconds: Schema.optional(PositiveInt),
});
export type ChannelIdentityLinkCreateInput = typeof ChannelIdentityLinkCreateInput.Type;

export const ChannelIdentityLinkCreateResult = Schema.Struct({
  code: TrimmedNonEmptyString,
  expiresAt: IsoDateTime,
});
export type ChannelIdentityLinkCreateResult = typeof ChannelIdentityLinkCreateResult.Type;

/**
 * Sent by a transport when an external user replies with a link code; never stored as a message.
 * The gateway commits a success or failure notice to `replyAddress`, deduplicated by
 * `idempotencyKey`, before it returns.
 */
export const ChannelIdentityLinkConsumeInput = Schema.Struct({
  connectionId: TrimmedNonEmptyString,
  externalActorId: TrimmedNonEmptyString,
  code: TrimmedNonEmptyString,
  idempotencyKey: TrimmedNonEmptyString,
  replyAddress: ChannelReplyAddress,
});
export type ChannelIdentityLinkConsumeInput = typeof ChannelIdentityLinkConsumeInput.Type;

export const ChannelIdentityLinkConsumeResult = Schema.Struct({
  principalId: TrimmedNonEmptyString,
  linkedAt: IsoDateTime,
});
export type ChannelIdentityLinkConsumeResult = typeof ChannelIdentityLinkConsumeResult.Type;

export const ChannelNoticeKind = Schema.Literals(["link_help", "link_invalid"]);
export type ChannelNoticeKind = typeof ChannelNoticeKind.Type;

/** A fixed notice a transport asks for, such as help for a `link` command without a code. */
export const ChannelNoticeInput = Schema.Struct({
  connectionId: TrimmedNonEmptyString,
  idempotencyKey: TrimmedNonEmptyString,
  replyAddress: ChannelReplyAddress,
  actor: ChannelActorRef,
  notice: ChannelNoticeKind,
});
export type ChannelNoticeInput = typeof ChannelNoticeInput.Type;

/** The notice is committed for delivery; `duplicate` means this key was already handled. */
export const ChannelNoticeReceipt = Schema.Struct({
  deliveryId: ChannelDeliveryId,
  duplicate: Schema.Boolean,
});
export type ChannelNoticeReceipt = typeof ChannelNoticeReceipt.Type;

/** Removes a link. Tasks keep the requester snapshot they were created with. */
export const ChannelIdentityUnlinkInput = Schema.Struct({
  connectionId: TrimmedNonEmptyString,
  externalActorId: TrimmedNonEmptyString,
});
export type ChannelIdentityUnlinkInput = typeof ChannelIdentityUnlinkInput.Type;

const CHANNEL_GATEWAY_FAILURE_MESSAGES = {
  identity_unlinked: "This account is not linked to GOAT yet.",
  forbidden: "This request is not allowed for this sender.",
  cross_environment_follow: "Following requires the bot and thread to be on the same environment.",
  invalid_input: "The channel message is not valid.",
  bot_package_invalid: "This bot package is invalid, unsupported, or exceeds the export limits.",
  idempotency_conflict: "A different message was already stored under this idempotency key.",
  adapter_unavailable: "This channel is not available on this server.",
  legacy_active: "The previous global agent is still running. Stop it before switching.",
  persistence_failed: "Could not store the channel message.",
  delivery_failed: "Could not deliver the channel message.",
  not_found: "The requested channel record does not exist.",
  task_not_found: "The requested channel task does not exist.",
  not_home: "GOAT Bot runs on another machine in this cluster.",
  bot_busy: "This bot still has work in progress.",
  bot_limit: "This owner already has the most bots allowed.",
  stream_unavailable: "Task changes are not streaming here; read again when you return.",
} as const;

export const ChannelGatewayErrorReason = Schema.Literals(
  Object.keys(CHANNEL_GATEWAY_FAILURE_MESSAGES) as Array<
    keyof typeof CHANNEL_GATEWAY_FAILURE_MESSAGES
  >,
);
export type ChannelGatewayErrorReason = typeof ChannelGatewayErrorReason.Type;

/**
 * A channel operation failed. The message is safe to show users and agents: it never contains
 * channel message text, tokens, or link codes. There is no `cause` field because a cause would
 * be encoded onto the wire; the server logs it before mapping to this error.
 */
export class ChannelGatewayError extends Schema.TaggedError<ChannelGatewayError>()(
  "ChannelGatewayError",
  {
    reason: ChannelGatewayErrorReason,
    conflictingBotName: Schema.optionalKey(BotProfile.fields.name),
    deliverableProblem: Schema.optionalKey(TrimmedNonEmptyString.check(Schema.isMaxLength(512))),
    attachmentProblem: Schema.optionalKey(Schema.Literal("expired")),
    /** Seconds the caller should wait before retrying, when the transport said so. */
    retryAfterSeconds: Schema.optionalKey(PositiveInt),
    /**
     * For `delivery_failed`: `not_sent` when the channel certainly did not get the message,
     * `unknown` when it may have (a timeout). The outbox records unknown as ambiguous.
     */
    deliveryOutcome: Schema.optionalKey(Schema.Literals(["not_sent", "unknown"])),
    deliveryErrorCode: Schema.optionalKey(ChannelDeliveryErrorCode),
    /** For `not_home`: the environment the cluster's GOAT Bot home claim names. */
    homeEnvironmentId: Schema.optionalKey(EnvironmentId),
  },
) {
  override get message(): string {
    if (this.deliverableProblem) return this.deliverableProblem;
    return this.conflictingBotName === undefined
      ? CHANNEL_GATEWAY_FAILURE_MESSAGES[this.reason]
      : `A bot named “${this.conflictingBotName}” is already active.`;
  }
}

/** Resolves the canonical GOAT bot, adopting a stopped legacy global agent when one is given. */
export const ChannelEnsureBotInput = Schema.Struct({
  candidateThreadId: Schema.optional(ThreadId),
});
export type ChannelEnsureBotInput = typeof ChannelEnsureBotInput.Type;

export const ChannelEnsureBotResult = ChannelBotRef;
export type ChannelEnsureBotResult = ChannelBotRef;

/**
 * What a client shows about the GOAT bot without opening it: which thread is the bot (null until
 * an `ensureBot` creates one; this never creates it) and how many tasks, from any channel, wait on
 * a person: an open question, or a worker thread that needs an answer, approval, sign-in or resume.
 * Tasks already waiting when the bot thread was last visited (`thread.visit`) count as read.
 */
export const ChannelGetBotStatusInput = Schema.Struct({
  botId: Schema.optionalKey(BotId),
  expectedPoolOwner: Schema.optionalKey(ChannelPoolOwner),
});
export type ChannelGetBotStatusInput = typeof ChannelGetBotStatusInput.Type;

export const ChannelGetBotStatusResult = Schema.Struct({
  bot: Schema.NullOr(ChannelBotRef),
  waitingCount: NonNegativeInt,
  /**
   * The newest message the bot's main chat shows, as one plain line, for a roster row: a task's
   * own messages stay out as they stay in its view, and a message of only files reads as their
   * names. Older servers sent the raw text of any message. Absent from servers before it existed
   * and while the conversation is empty.
   */
  latest: Schema.optionalKey(
    Schema.Struct({
      text: Schema.String,
      at: IsoDateTime,
      author: Schema.Literals(["bot", "person"]),
    }),
  ),
  /**
   * Whether the bot's tasks are going, for a roster row. `active`: a task is received,
   * dispatching or running and the chat would not say it waits on the person; an automatic
   * usage-limit pause is not active. Absent from servers before it existed.
   */
  tasks: Schema.optionalKey(Schema.Struct({ active: Schema.Boolean })),
});
export type ChannelGetBotStatusResult = typeof ChannelGetBotStatusResult.Type;

/**
 * One thing a bot waits on the person for, across all of the owner's bots: an open question, an
 * approval, a sign-in or a usage-limit pause, with the words its card shows. `taskId` (with
 * `questionId` or `requestId` when there is one) is the card or task view it opens.
 */
export const ChannelOpenAsk = Schema.Struct({
  botId: BotId,
  taskId: ChannelTaskId,
  kind: Schema.Literals(["question", "approval", "sign_in", "usage_limit"]),
  text: Schema.String,
  askedAt: IsoDateTime,
  questionId: Schema.optionalKey(ChannelQuestionId),
  requestId: Schema.optionalKey(TrimmedNonEmptyString),
});
export type ChannelOpenAsk = typeof ChannelOpenAsk.Type;
/** How many asks a read returns unless it asks for more. */
export const CHANNEL_OPEN_ASKS_DEFAULT_LIMIT = 50;
export const CHANNEL_OPEN_ASKS_MAX_LIMIT = 500;
/** Servers with the goatBotOpenAsksLimit capability honour `limit`; older ones return the default. */
export const ChannelListOpenAsksInput = Schema.Struct({
  limit: Schema.optionalKey(
    PositiveInt.check(Schema.isLessThanOrEqualTo(CHANNEL_OPEN_ASKS_MAX_LIMIT)),
  ),
});
export type ChannelListOpenAsksInput = typeof ChannelListOpenAsksInput.Type;
/** The newest asks; `total` counts them all, and `truncated` says it is a lower bound. */
export const ChannelListOpenAsksResult = Schema.Struct({
  asks: Schema.Array(ChannelOpenAsk),
  total: NonNegativeInt,
  truncated: Schema.Boolean,
});
export type ChannelListOpenAsksResult = typeof ChannelListOpenAsksResult.Type;
export const ChannelSubscribeTaskChangesInput = Schema.Struct({});
export type ChannelSubscribeTaskChangesInput = typeof ChannelSubscribeTaskChangesInput.Type;
/**
 * Revision 0 when the subscription starts, then a higher one after each change to the owner's
 * tasks or bots (several close together arrive as one). It says only "read again".
 */
export const ChannelTaskChangesEvent = Schema.Struct({ revision: NonNegativeInt });
export type ChannelTaskChangesEvent = typeof ChannelTaskChangesEvent.Type;

/** Main first; never creates a bot. Deleted members only when asked for. */
export const ChannelListBotsInput = Schema.Struct({
  expectedPoolOwner: Schema.optionalKey(ChannelPoolOwner),
  includeDeleted: Schema.optionalKey(Schema.Boolean),
});
export const ChannelListBotsResult = Schema.Struct({ bots: Schema.Array(BotProfile) });
export type ChannelListBotsInput = typeof ChannelListBotsInput.Type;
export type ChannelListBotsResult = typeof ChannelListBotsResult.Type;

/** A bot’s identity, conversation and tool limits as agents see them. */
export const ChannelBotSummary = Schema.Struct({
  botId: BotId,
  role: BotRole,
  name: BotProfile.fields.name,
  purpose: BotProfile.fields.purpose,
  tools: BotProfile.fields.tools,
  importedToolNames: BotProfile.fields.importedToolNames,
  hidden: Schema.Boolean,
  sessionThreadId: ThreadId,
});

/**
 * Changes only the keys sent; null clears an avatar, a member's model or its color. The main bot
 * refuses a model (a setting) and a color. A model needs `goatBotMemberModelEdit`, a color
 * `goatBotProfileColor`; older servers drop either key.
 */
export const ChannelUpdateBotInput = Schema.Struct({
  botId: BotId,
  name: Schema.optionalKey(BotProfile.fields.name),
  avatar: Schema.optionalKey(BotProfile.fields.avatar),
  purpose: Schema.optionalKey(BotProfile.fields.purpose),
  instructions: BotProfile.fields.instructions,
  tools: BotProfile.fields.tools,
  defaultModelSelection: Schema.optionalKey(BotProfile.fields.defaultModelSelection),
  /** Omit to leave unchanged, null to clear the bot's default work machine. */
  defaultWorkMachineId: Schema.optionalKey(Schema.NullOr(MachineNodeId)),
  runtimeMode: BotProfile.fields.runtimeMode,
  color: Schema.optionalKey(Schema.NullOr(BotColor)),
  avatarImageUrl: BotProfile.fields.avatarImageUrl,
  avatarCrop: BotProfile.fields.avatarCrop,
  /** Needs `goatBotMemoryIsolation`; the bot's session picks it up with its next message. */
  excludeSharedMemory: Schema.optionalKey(Schema.Boolean),
  /** Pause once before externally visible actions; default false (follow through). */
  finalConfirm: Schema.optionalKey(Schema.Boolean),
  /**
   * The Pool owner the client saw. When it names another machine than the paired host (a phone
   * paired to a secondary), only `defaultModelSelection` may change and the paired host relays it
   * to that Hub, refusing it once the owner has changed.
   */
  expectedPoolOwner: Schema.optionalKey(ChannelPoolOwner),
});
export const ChannelUpdateBotResult = Schema.Struct({ bot: BotProfile });

export const ChannelProposeBotInput = Schema.Struct({
  ...BotProposalFields.fields,
  clientRequestId: TrimmedNonEmptyString.check(Schema.isMaxLength(128)),
  templateId: Schema.optionalKey(TrimmedNonEmptyString.check(Schema.isMaxLength(128))),
});
export type ChannelProposeBotInput = typeof ChannelProposeBotInput.Type;
export const ChannelProposeBotResult = Schema.Struct({ proposalId: TrimmedNonEmptyString });
export const ChannelResolveBotProposalInput = Schema.Struct({
  proposalId: TrimmedNonEmptyString.check(Schema.isPattern(/^[a-f0-9]{64}$/)),
  accept: Schema.Boolean,
});
export type ChannelResolveBotProposalInput = typeof ChannelResolveBotProposalInput.Type;

export { ChannelBotResult, ChannelCreateBotInput } from "./channelBotCreate.ts";

export const ChannelSetBotHiddenInput = Schema.Struct({ botId: BotId, hidden: Schema.Boolean });
export type ChannelSetBotHiddenInput = typeof ChannelSetBotHiddenInput.Type;
/** Refused with bot_busy while the bot has open work; its thread is archived, not removed. */
export const ChannelDeleteBotInput = Schema.Struct({ botId: BotId });
export type ChannelDeleteBotInput = typeof ChannelDeleteBotInput.Type;
export const ChannelRestoreBotInput = Schema.Struct({ botId: BotId });
export type ChannelRestoreBotInput = typeof ChannelRestoreBotInput.Type;
export const ChannelBotChatTabInput = Schema.Struct({
  botId: BotId,
  clientRequestId: TrimmedNonEmptyString,
  action: Schema.Union([
    Schema.Struct({ op: Schema.Literal("open"), title: Schema.optionalKey(Schema.String), modelSelection: Schema.optionalKey(ModelSelection) }),
    Schema.Struct({ op: Schema.Literal("close"), threadId: ThreadId }),
    Schema.Struct({ op: Schema.Literal("reopen"), threadId: Schema.optionalKey(ThreadId) }),
  ]),
});
export type ChannelBotChatTabInput = typeof ChannelBotChatTabInput.Type;
export const ChannelBotChatTabResult = Schema.Struct({ botId: BotId, threadId: ThreadId, bot: BotProfile });
export type ChannelBotChatTabResult = typeof ChannelBotChatTabResult.Type;
export type ChannelUpdateBotInput = typeof ChannelUpdateBotInput.Type;
export type ChannelUpdateBotResult = typeof ChannelUpdateBotResult.Type;

export const ChannelTaskView = Schema.Struct({
  taskId: ChannelTaskId,
  pinnedAt: Schema.NullOr(IsoDateTime),
  doneAt: Schema.NullOr(IsoDateTime),
  readThrough: Schema.NullOr(IsoDateTime),
  snoozedUntil: Schema.optionalKey(IsoDateTime),
});
export type ChannelTaskView = typeof ChannelTaskView.Type;

export const ChannelUpdateTaskViewInput = Schema.Struct({
  taskId: ChannelTaskId,
  pinned: Schema.optional(Schema.Boolean),
  done: Schema.optional(Schema.Boolean),
  readThrough: Schema.optional(IsoDateTime),
});
export type ChannelUpdateTaskViewInput = typeof ChannelUpdateTaskViewInput.Type;

export const ChannelUnsnoozeBotTaskInput = Schema.Struct({ taskId: ChannelTaskId, botId: BotId });
export type ChannelUnsnoozeBotTaskInput = typeof ChannelUnsnoozeBotTaskInput.Type;
const ChannelBotTaskSnoozePreset = Schema.Literals(["hour", "tomorrow", "week"]);
export const ChannelSnoozeBotTaskInput = Schema.Union([
  Schema.Struct({ ...ChannelUnsnoozeBotTaskInput.fields, until: IsoDateTime }),
  Schema.Struct({
    ...ChannelUnsnoozeBotTaskInput.fields,
    preset: ChannelBotTaskSnoozePreset,
    timeZone: Schema.optionalKey(TrimmedNonEmptyString.check(Schema.isMaxLength(64))),
  }),
]);
export type ChannelSnoozeBotTaskInput = typeof ChannelSnoozeBotTaskInput.Type;

/** Shipped clients reject a longer list, so listing more needs a new key. */
export const CHANNEL_BOT_ROW_PULL_REQUESTS = 5;
/**
 * A pull request of a work row's task. An absent state means the host was never read, or the
 * pull request is no longer refreshed (its threads settled, archived or gone, or a remote task
 * that stopped running), so its last state may be stale.
 */
export const BotRowPullRequest = ChannelTaskPullRequest.mapFields(
  ({ url: _url, linkedAt: _linkedAt, ...fields }) => fields,
);
export type BotRowPullRequest = typeof BotRowPullRequest.Type;
const botRowPullRequestFields = {
  /** Open first, then without a state, merged, closed; absent when the task has none. */
  pullRequests: Schema.optionalKey(
    Schema.Array(BotRowPullRequest).check(Schema.isMaxLength(CHANNEL_BOT_ROW_PULL_REQUESTS)),
  ),
  /** The task's pull requests beyond those listed. */
  pullRequestsOmitted: Schema.optionalKey(PositiveInt),
};

export const BotThreadRow = Schema.Union([
  Schema.Struct({
    kind: Schema.Literal("task"),
    task: Schema.Struct({
      taskId: ChannelTaskId,
      doneMeans: Schema.optionalKey(ChannelTaskDoneMeans),
      title: TrimmedNonEmptyString,
      status: ChannelTaskStatus,
      version: Schema.optionalKey(PositiveInt),
      updatedAt: IsoDateTime,
      completedAt: Schema.optional(IsoDateTime),
      /** The attempt this row shows; absent means the first. */
      generation: Schema.optional(PositiveInt),
    }),
    view: ChannelTaskView,
    lastActivityAt: IsoDateTime,
    unread: Schema.Boolean,
    mainMessagesSinceQuiet: NonNegativeInt,
    /** The task's worker thread on this machine, which this row opens. */
    worker: Schema.optional(Schema.Struct({ environmentId: EnvironmentId, threadId: ThreadId })),
    ...botRowPullRequestFields,
  }),
  Schema.Struct({
    kind: Schema.Literal("coding"),
    taskId: ChannelTaskId,
    environmentId: EnvironmentId,
    threadId: ThreadId,
    title: Schema.optional(Schema.String),
    state: ChannelChildWorkState,
    lastActivityAt: IsoDateTime,
    /** Absent when the launch recorded none and its project does not say. */
    workKind: Schema.optional(GoatBotWorkKind),
  }),
]);
export type BotThreadRow = typeof BotThreadRow.Type;
/**
 * A worker on another machine over SSH. Its host is this machine's SSH alias, and opening the
 * thread requires the destination's environment ID. The origin can report the worker's PRs.
 */
export const BotRemoteWork = Schema.Struct({
  childWorkId: ChannelChildWorkId,
  taskId: ChannelTaskId,
  /** The bot thread that launched it, which the destination records as its launcher. */
  callerThreadId: ThreadId,
  host: TrimmedNonEmptyString,
  state: ChannelChildWorkState,
  lastActivityAt: IsoDateTime,
  threadId: Schema.optional(ThreadId),
  environmentId: Schema.optional(EnvironmentId),
  workKind: Schema.optional(GoatBotWorkKind),
  ...botRowPullRequestFields,
});
export type BotRemoteWork = typeof BotRemoteWork.Type;
/** A history page's tasks, and the launched threads it lists per task, newest first. */
export const BotTaskSummary = Schema.Struct({
  taskId: ChannelTaskId,
  title: TrimmedNonEmptyString,
  doneMeans: Schema.optionalKey(ChannelTaskDoneMeans),
  titleTruncated: Schema.optionalKey(Schema.Boolean),
  status: ChannelTaskStatus,
  version: Schema.optionalKey(PositiveInt),
  updatedAt: IsoDateTime,
  completedAt: Schema.optional(IsoDateTime),
  generation: Schema.optional(PositiveInt),
});
export const BotTaskRow = Schema.Struct({
  kind: Schema.Literal("task"),
  task: BotTaskSummary,
  view: ChannelTaskView,
  lastActivityAt: IsoDateTime,
  unread: Schema.Boolean,
  mainMessagesSinceQuiet: NonNegativeInt,
  worker: Schema.optional(Schema.Struct({ environmentId: EnvironmentId, threadId: ThreadId })),
  ...botRowPullRequestFields,
});
export const BotCodingRow = Schema.Struct({
  kind: Schema.Literal("coding"),
  taskId: ChannelTaskId,
  environmentId: EnvironmentId,
  threadId: ThreadId,
  title: Schema.optional(Schema.String),
  titleTruncated: Schema.optionalKey(Schema.Boolean),
  state: ChannelChildWorkState,
  lastActivityAt: IsoDateTime,
  workKind: Schema.optional(GoatBotWorkKind),
});
export const CHANNEL_BOT_TASK_APPROVAL_LIMIT = 64;
export const CHANNEL_BOT_TASK_ACTIVITY_LIMIT = 50;
const activityFields = {
  id: TrimmedNonEmptyString,
  actor: Schema.Literals(["bot", "person", "goat"]),
  at: IsoDateTime,
};
const questionFields = { requestId: TrimmedNonEmptyString };
const activityEntry = <const Type extends string, Fields extends Schema.Struct.Fields>(
  type: Type,
  fields: Fields,
) => Schema.Struct({ type: Schema.Literal(type), ...activityFields, ...fields });
const workerActivityEntry = <const Type extends "worker_started" | "worker_finished">(type: Type) =>
  activityEntry(type, {
    environmentId: Schema.optionalKey(EnvironmentId),
    host: Schema.optionalKey(TrimmedNonEmptyString),
    threadId: ThreadId,
  }).check(
    Schema.makeFilter(
      ({ environmentId, host }) => environmentId !== undefined || host !== undefined,
      {
        expected: "a worker environment or SSH host",
      },
    ),
  );

export const ChannelBotTaskActivityEntry = Schema.Union([
  activityEntry("created", {}),
  activityEntry("status", { status: ChannelTaskStatus }),
  workerActivityEntry("worker_started"),
  workerActivityEntry("worker_finished"),
  activityEntry("pr_linked", { repo: TrimmedNonEmptyString, number: PositiveInt }),
  activityEntry("asked", questionFields),
  activityEntry("answered", questionFields),
  activityEntry("snoozed", { until: IsoDateTime }),
  activityEntry("unsnoozed", {}),
]);
export type ChannelBotTaskActivityEntry = typeof ChannelBotTaskActivityEntry.Type;
export const ChannelBotTaskActivity = Schema.Struct({
  entries: Schema.Array(ChannelBotTaskActivityEntry).check(
    Schema.isMaxLength(CHANNEL_BOT_TASK_ACTIVITY_LIMIT),
  ),
  incompleteBefore: Schema.optionalKey(IsoDateTime),
});

export const BotWorkResult = Schema.Struct({
  requiredDeliverables: Schema.optionalKey(
    Schema.Array(ChannelDeliverableView).check(Schema.isMaxLength(16)),
  ),
  task: Schema.Union([
    Schema.Struct({ state: Schema.Literal("known"), row: BotTaskRow }),
    Schema.Struct({
      state: Schema.Literal("unavailable"),
      task: BotTaskSummary,
      worker: Schema.optional(Schema.Struct({ environmentId: EnvironmentId, threadId: ThreadId })),
    }),
  ]),
  codingRows: Schema.Array(BotCodingRow),
  remoteWork: Schema.Array(BotRemoteWork),
  activity: Schema.optionalKey(ChannelBotTaskActivity),
  attemptEvidence: Schema.optionalKey(ChannelTaskAttemptEvidence),
  launchesTruncated: Schema.Boolean,
  partial: Schema.Boolean,
  approvalObservation: Schema.optional(
    Schema.Struct({
      worker: Schema.optional(
        Schema.Struct({
          environmentId: ChannelWorkerRef.fields.environmentId,
          threadId: ChannelWorkerRef.fields.threadId,
          host: ChannelWorkerRef.fields.host,
        }),
      ),
      needsYou: Schema.Array(ChannelTaskNeedsYou).check(
        Schema.isMaxLength(CHANNEL_BOT_TASK_APPROVAL_LIMIT),
      ),
    }),
  ),
});
export type BotWorkResult = typeof BotWorkResult.Type;
export const ChannelGetBotTaskInput = Schema.Struct({ taskId: ChannelTaskId, botId: BotId });
export type ChannelGetBotTaskInput = typeof ChannelGetBotTaskInput.Type;
export const ChannelSearchBotTasksInput = Schema.Struct({
  botId: BotId,
  query: TrimmedNonEmptyString.check(
    Schema.isMaxLength(256),
    Schema.makeFilter((value) => !value.includes("\0"), {
      expected: "a search query without NUL characters",
    }),
  ),
  cursor: Schema.optionalKey(TrimmedNonEmptyString.check(Schema.isMaxLength(512))),
  limit: Schema.optionalKey(PositiveInt.check(Schema.isLessThanOrEqualTo(50))),
});
export type ChannelSearchBotTasksInput = typeof ChannelSearchBotTasksInput.Type;
export const ChannelSearchBotTasksResult = Schema.Struct({
  tasks: Schema.Array(
    Schema.Struct({
      taskId: ChannelTaskId,
      title: TrimmedNonEmptyString,
      titleTruncated: Schema.optionalKey(Schema.Boolean),
      createdAt: IsoDateTime,
    }),
  ).check(Schema.isMaxLength(50)),
  nextCursor: Schema.optionalKey(TrimmedNonEmptyString.check(Schema.isMaxLength(512))),
  partial: Schema.optionalKey(Schema.Boolean),
  endedEarly: Schema.optionalKey(Schema.Boolean),
});
export type ChannelSearchBotTasksResult = typeof ChannelSearchBotTasksResult.Type;
export const CHANNEL_BOT_THREADS_HISTORY_LIMIT = 50;
export const CHANNEL_BOT_THREADS_HISTORY_LAUNCHES = 20;
export const CHANNEL_BOT_THREADS_CURSOR_MAX_LENGTH = 512;
export const CHANNEL_BOT_THREADS_SNOOZE_CHECK_LIMIT = 700;
export const CHANNEL_BOT_THREADS_SNOOZED_LIMIT = 50;
const BotTaskSnooze = Schema.Struct({ taskId: ChannelTaskId, until: IsoDateTime });
/** Opaque and bound to one owner and bot; a server refuses one that is not its own. */
export const ChannelBotThreadsCursor = TrimmedNonEmptyString.check(
  Schema.isMaxLength(CHANNEL_BOT_THREADS_CURSOR_MAX_LENGTH),
);
export const ChannelListBotThreadsInput = Schema.Struct({
  botId: Schema.optionalKey(BotId),
  /** Read the next page of the Snoozed fold, without the rest of Home. */
  snoozedAfter: Schema.optionalKey(ChannelBotThreadsCursor),
  /** Read only the active snoozes of these cached tasks. */
  checkSnoozes: Schema.optionalKey(
    Schema.Array(ChannelTaskId).check(
      Schema.isMinLength(1),
      Schema.isMaxLength(CHANNEL_BOT_THREADS_SNOOZE_CHECK_LIMIT),
    ),
  ),
  /**
   * Read by servers with `goatBotTaskThreadsPaged`: instead of the current list, one page of
   * every task of the bot by creation, newest first, from the cursor the previous page returned.
   * Older servers drop the key and answer the current list.
   */
  history: Schema.optionalKey(
    Schema.Struct({ cursor: Schema.optionalKey(ChannelBotThreadsCursor) }),
  ),
});
export type ChannelListBotThreadsInput = typeof ChannelListBotThreadsInput.Type;
export type ChannelFollowTarget = typeof ChannelFollowTarget.Type;
export const ChannelFollowTarget = Schema.Struct({
  botId: BotId,
  environmentId: EnvironmentId,
  threadId: ThreadId,
});
export type ChannelFollowThreadInput = typeof ChannelFollowThreadInput.Type;
export const ChannelFollowThreadInput = Schema.Struct({
  ...ChannelFollowTarget.fields,
  taskId: ChannelTaskId,
  doneMeans: Schema.optionalKey(Schema.String.check(Schema.isMaxLength(2_000))),
});
export const ChannelFollowedThread = Schema.Struct({
  environmentId: EnvironmentId,
  threadId: ThreadId,
  taskId: ChannelTaskId,
  doneMeans: ChannelFollowThreadInput.fields.doneMeans,
  status: Schema.optionalKey(Schema.String),
  pullRequest: Schema.optionalKey(Schema.String),
});
export type ChannelListFollowedThreadsInput = typeof ChannelListFollowedThreadsInput.Type;
export const ChannelListFollowedThreadsInput = Schema.Struct({ botId: BotId });
export type ChannelListFollowedThreadsResult = typeof ChannelListFollowedThreadsResult.Type;
export const ChannelListFollowedThreadsResult = Schema.Struct({
  followedThreads: Schema.Array(ChannelFollowedThread),
});

export const ChannelBotListResult = Schema.Struct({
  bots: Schema.Array(ChannelBotSummary),
  followedThreads: Schema.optionalKey(Schema.Array(ChannelFollowedThread)),
});
export type ChannelBotListResult = typeof ChannelBotListResult.Type;

export const ChannelListBotThreadsResult = Schema.Struct({
  followedThreads: Schema.optionalKey(Schema.Array(ChannelFollowedThread)),
  rows: Schema.Array(BotThreadRow),
  snoozed: Schema.optionalKey(
    Schema.Array(BotTaskRow).check(Schema.isMaxLength(CHANNEL_BOT_THREADS_SNOOZED_LIMIT)),
  ),
  snoozedNextCursor: Schema.optionalKey(ChannelBotThreadsCursor),
  /** Identifies the active set for Home and its Snoozed pages when pagination is needed. */
  snoozedRevision: Schema.optionalKey(TrimmedNonEmptyString.check(Schema.isMaxLength(64))),
  nextSnoozeExpiry: Schema.optionalKey(IsoDateTime),
  readAt: Schema.optionalKey(IsoDateTime),
  /** Present on a snooze check, including when every requested task is unsnoozed. */
  activeSnoozes: Schema.optionalKey(
    Schema.Array(BotTaskSnooze).check(Schema.isMaxLength(CHANNEL_BOT_THREADS_SNOOZE_CHECK_LIMIT)),
  ),
  /** History pages carry 0: the bot's count belongs to the current list. */
  mainMessageCount: NonNegativeInt,
  /** Absent from servers before it; clients read that as none. */
  remoteWork: Schema.optional(Schema.Array(BotRemoteWork)),
  /**
   * Present when the input asked for history; an answer without it came from a server that does
   * not walk history. A history row's mainMessagesSinceQuiet is the exact count capped at 10, the
   * only value clients compare it with, so a ">= 10" decision matches the current list's.
   */
  history: Schema.optionalKey(
    Schema.Struct({
      /**
       * The next page's start; absent once the walk reached the bot's oldest task. One request
       * examines at most 500 tasks plus one lookahead, so a page can be short or empty and still
       * carry it: keep reading until it is absent.
       */
      nextCursor: Schema.optionalKey(ChannelBotThreadsCursor),
      /** Tasks that launched more threads than this page lists; the rest are in the current list or in Threads. */
      launchesTruncated: Schema.optionalKey(Schema.Array(ChannelTaskId)),
      /** The walk cannot go on: the next task's stored id cannot be named in a cursor. */
      endedEarly: Schema.optionalKey(Schema.Boolean),
      /**
       * This page left out stored tasks, launches, task views or a thread's pull request links it
       * could not read; a row whose view was unreadable shows the empty view. The walk is not a
       * complete account of the bot.
       */
      partial: Schema.optionalKey(Schema.Boolean),
    }),
  ),
});
export type ChannelListBotThreadsResult = typeof ChannelListBotThreadsResult.Type;

export const CHANNEL_LIST_CHILD_WORK_MAX_TASKS = 50;
export const ChannelListChildWorkInput = Schema.Struct({
  taskIds: Schema.Array(ChannelTaskId).check(
    Schema.isMinLength(1),
    Schema.isMaxLength(CHANNEL_LIST_CHILD_WORK_MAX_TASKS),
  ),
});
export type ChannelListChildWorkInput = typeof ChannelListChildWorkInput.Type;
export const ChannelChildWorkGroup = Schema.Struct({
  taskId: ChannelTaskId,
  children: Schema.Array(ChannelChildWork),
  truncated: Schema.Boolean,
});
export type ChannelChildWorkGroup = typeof ChannelChildWorkGroup.Type;
export const ChannelListChildWorkResult = Schema.Struct({
  groups: Schema.Array(ChannelChildWorkGroup),
});
export type ChannelListChildWorkResult = typeof ChannelListChildWorkResult.Type;

export const ChannelGetTaskInput = Schema.Struct({
  taskId: ChannelTaskId,
  botId: Schema.optionalKey(BotId),
  attentionRequest: Schema.optionalKey(Schema.String),
});
export type ChannelGetTaskInput = typeof ChannelGetTaskInput.Type;

export const CHANNEL_LIST_TASKS_MAX_LIMIT = 100;

export const ChannelListTasksInput = Schema.Struct({
  status: Schema.optional(Schema.Array(ChannelTaskStatus)),
  limit: Schema.optional(
    PositiveInt.check(Schema.isLessThanOrEqualTo(CHANNEL_LIST_TASKS_MAX_LIMIT)),
  ),
  cursor: Schema.optional(TrimmedNonEmptyString),
});
export type ChannelListTasksInput = typeof ChannelListTasksInput.Type;
/** The client's task list, which can keep to one bot; agents list through ChannelListTasksInput. */
export const ChannelListTasksRpcInput = Schema.Struct({
  ...ChannelListTasksInput.fields,
  botId: Schema.optionalKey(BotId),
});
export type ChannelListTasksRpcInput = typeof ChannelListTasksRpcInput.Type;

export const ChannelListTasksResult = Schema.Struct({
  tasks: Schema.Array(ChannelTask),
  nextCursor: Schema.optional(TrimmedNonEmptyString),
});
export type ChannelListTasksResult = typeof ChannelListTasksResult.Type;

export const ChannelTaskMoveInput = Schema.Struct({
  taskId: ChannelTaskId,
  host: TrimmedNonEmptyString,
});
export type ChannelTaskMoveInput = typeof ChannelTaskMoveInput.Type;

export const ChannelTaskMoveResult = Schema.Struct({
  taskId: ChannelTaskId,
  generation: PositiveInt,
  host: TrimmedNonEmptyString,
  fromHost: TrimmedNonEmptyString,
  replicaCapturedAt: IsoDateTime,
});
export type ChannelTaskMoveResult = typeof ChannelTaskMoveResult.Type;

export const ChannelRetryTaskInput = Schema.Struct({
  taskId: ChannelTaskId,
  /** One per tap; resending it after a lost reply returns the first result. */
  clientRequestId: TrimmedNonEmptyString.check(Schema.isMaxLength(200)),
});
export type ChannelRetryTaskInput = typeof ChannelRetryTaskInput.Type;

/** Why a person's retry did not start. Clients turn each into their own copy. */
export const ChannelTaskRetryRefusal = Schema.Literals([
  "not_finished",
  "completed",
  "elsewhere",
  "still_running",
  "not_retryable",
  "bot_inactive",
]);
export type ChannelTaskRetryRefusal = typeof ChannelTaskRetryRefusal.Type;

export const ChannelRetryTaskResult = Schema.Union([
  Schema.Struct({
    status: Schema.Literal("started"),
    taskId: ChannelTaskId,
    generation: PositiveInt,
  }),
  Schema.Struct({
    status: Schema.Literal("refused"),
    taskId: ChannelTaskId,
    reason: ChannelTaskRetryRefusal,
  }),
]);
export type ChannelRetryTaskResult = typeof ChannelRetryTaskResult.Type;

export const ChannelGetInputInput = Schema.Struct({ inputId: ChannelInputId });
export type ChannelGetInputInput = typeof ChannelGetInputInput.Type;

/** Where GOAT Bot lives, as this server's settings record it. */
export const ChannelBotHomeStatus = Schema.Struct({
  /** The winning claim this server holds; null until some client or agent claims a home. */
  home: Schema.NullOr(GoatBotHomeClaim),
  /** This server's environment. */
  environmentId: EnvironmentId,
  /** Whether this server may run GOAT Bot: it is the home, or no home is claimed yet. */
  isHome: Schema.Boolean,
});
export type ChannelBotHomeStatus = typeof ChannelBotHomeStatus.Type;

export const ChannelBotHomeClaimResult = Schema.Struct({
  /** False when a newer claim, written meanwhile, still names another machine. */
  claimed: Schema.Boolean,
  home: GoatBotHomeClaim,
  environmentId: EnvironmentId,
});
export type ChannelBotHomeClaimResult = typeof ChannelBotHomeClaimResult.Type;

export const CHANNEL_GATEWAY_WS_METHODS = {
  ensureBot: "channel.ensureBot",
  getBotStatus: "channel.getBotStatus",
  listOpenAsks: "channel.listOpenAsks",
  listBotAttention: "channel.listBotAttention",
  subscribeTaskChanges: "channel.subscribeTaskChanges",
  listBots: "channel.listBots",
  updateBot: "channel.updateBot",
  createBot: "channel.createBot",
  exportBotPackage: "channel.exportBotPackage",
  reviewBotPackage: "channel.reviewBotPackage",
  importBotPackage: "channel.importBotPackage",
  resolveBotProposal: "channel.resolveBotProposal",
  setBotHidden: "channel.setBotHidden",
  deleteBot: "channel.deleteBot",
  restoreBot: "channel.restoreBot",
  botChatTab: "channel.botChatTab",
  followThread: "channel.followThread",
  stopFollowingThread: "channel.stopFollowingThread",
  listFollowedThreads: "channel.listFollowedThreads",
  listBotThreads: "channel.listBotThreads",
  listBotNotes: "channel.listBotNotes",
  listBotArtifacts: "channel.listBotArtifacts",
  readBotArtifact: "channel.readBotArtifact",
  listChildWork: "channel.listChildWork",
  updateTaskView: "channel.updateTaskView",
  snoozeBotTask: "channel.bot_task_snooze",
  unsnoozeBotTask: "channel.bot_task_unsnooze",
  retryTask: "channel.retryTask",
  ingest: "channel.ingest",
  getTask: "channel.getTask",
  getBotTask: "channel.getBotTask",
  searchBotTasks: "channel.searchBotTasks",
  listTasks: "channel.listTasks",
  getInput: "channel.getInput",
  createIdentityLink: "channel.createIdentityLink",
  unlinkIdentity: "channel.unlinkIdentity",
} as const;

/** Agent-facing channel tools. There is deliberately no tool that sends to an arbitrary channel. */
export const CHANNEL_MCP_TOOL_NAMES = {
  ingest: "channel_ingest",
  inputGet: "channel_input_get",
  taskGet: "channel_task_get",
  taskList: "channel_task_list",
  taskReport: "channel_task_report",
  taskMove: "channel_task_move",
  taskFollowUp: "channel_task_follow_up",
  taskStop: "channel_task_stop",
  taskAnswer: "channel_task_answer",
  botHome: "channel_bot_home",
  botHomeClaim: "channel_bot_home_claim",
} as const;

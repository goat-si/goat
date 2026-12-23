import type {
  BotProposalCard,
  EnvironmentId,
  GoatBotEventSubject,
  MemoryReportReference,
  OrchestrationV2TurnItem,
  ThreadId,
} from "@goat2/contracts";
import type { HtmlRenderReference } from "@goat2/client/html-render";

import type { GoatBotArtifactReference } from "./artifactCalls.ts";

/**
 * GOAT Bot's messenger timeline. Only conversation survives: the user's
 * messages, the bot's replies and one card per piece of work. The bot thread
 * holds no tool calls; activitySteps.ts reads them from the session and worker
 * threads and places a collapsed line between these rows, which it leaves as
 * they are.
 *
 * The types here are display models with finished labels. Channel metadata
 * reaches them through readers. A turn is not a card, but its chip still says
 * which questions are open.
 */

export type GoatBotBotTone = "reply" | "status" | "result" | "question" | "failure";
export type GoatBotCardTone = "neutral" | "active" | "attention" | "success" | "danger";

export type GoatBotCardTarget =
  | {
      readonly kind: "thread";
      readonly environmentId: EnvironmentId;
      readonly threadId: ThreadId;
      /** The SSH alias of the machine running remote work; absent for this machine. */
      readonly host?: string;
    }
  | { readonly kind: "none"; readonly label: string };

export interface GoatBotTaskCard {
  /** Identifies the work across updates; a newer revision replaces an older card. */
  readonly key: string;
  readonly revision: number;
  readonly updatedAt: string;
  readonly title: string;
  readonly statusLabel: string;
  readonly tone: GoatBotCardTone;
  /**
   * The requester, prefixed by the originating channel for requests made elsewhere and followed
   * by the machine that runs remote work and why the work was placed there.
   */
  readonly sourceLabel: string | null;
  /** The machine whose copied work this task continued from. */
  readonly continuationLabel?: string | null;
  /** "Attempt 2" after a person retried the task. */
  readonly attemptLabel?: string | null;
  /** The task's attempt this card shows; 1 when the chip names none. */
  readonly generation?: number;
  /** Failed or stopped work on this machine, which a person may run again. */
  readonly retryable?: boolean;
  readonly summary: string | null;
  /** The work has ended: done, failed or cancelled. */
  readonly ended?: boolean;
  /** Something waiting on a person, such as "2 questions · 1 approval". */
  readonly attentionLabel: string | null;
  readonly evidenceLabels?: ReadonlyArray<string>;
  /** Pull requests the worker opened or linked, newest state first known. */
  readonly pullRequests: ReadonlyArray<GoatBotPullRequestLink>;
  readonly target: GoatBotCardTarget;
  /** Its question belongs in the main chat as well as the task's own view. */
  readonly askInChat?: boolean;
  /** The task's open questions; absent on cards from servers that did not send them. */
  readonly openQuestionIds?: ReadonlyArray<string>;
  /** Which input answered which of the task's questions; absent from older servers. */
  readonly answeredQuestions?: ReadonlyArray<GoatBotAnsweredQuestion>;
}

export interface GoatBotAnsweredQuestion {
  readonly questionId: string;
  readonly inputId?: string | undefined;
}

export interface GoatBotPullRequestLink {
  readonly key: string;
  /** Such as "#42 · merged" or "#42 · watching". */
  readonly label: string;
  readonly url: string;
}

export interface GoatBotMessagePresentation {
  /** How a bot message reads. Ignored for the user's own messages. */
  readonly tone: GoatBotBotTone;
  /** When GOAT Bot started reading the user's message. */
  readonly readAt: string | null;
  /** The server's identity for the input, matched against pending sends. */
  readonly requestKey: string | null;
  readonly replyToKey?: string | null;
  readonly clientKey?: string | null;
  /** The work a bot message is about, such as the task its acknowledgement started. */
  readonly taskId?: string | null;
  /** The attempt of that task the message speaks for; null when the server did not say. */
  readonly taskGeneration?: number | null;
  /** Answers a bot question offers. */
  readonly options?: ReadonlyArray<string>;
  /** The question those answers belong to. */
  readonly questionId?: string;
  /** "task" when that question is the task's own, which the server records answers to. */
  readonly questionKind?: "task";
  /** On a person's message sent from a task question's card: the question when the server took
   *  the answer, null when it refused it. */
  readonly answersQuestionId?: string | null;
  readonly memory?: MemoryReportReference;
}

export type NotificationItem = Extract<OrchestrationV2TurnItem, { type: "notification" }>;

type MessageItem = Extract<OrchestrationV2TurnItem, { type: "user_message" | "assistant_message" }>;
export interface GoatBotItemReaders {
  readonly message: (item: MessageItem) => GoatBotMessagePresentation | null;
  readonly taskCard: (item: NotificationItem) => GoatBotTaskCard | null;
}

export interface GoatBotPendingInput {
  /** Made once per submission and reused by every retry of it. */
  readonly clientKey: string;
  /** The bot conversation it goes to; each bot's chat shows only its own. */
  readonly threadId?: string;
  readonly taskId?: string;
  /** The task question this send answers, from its card. */
  readonly questionId?: string;
  readonly text: string;
  readonly attachments?: ReadonlyArray<GoatBotAttachmentLabel>;
  readonly createdAt: string;
  readonly state: "queued" | "sending" | "accepted" | "failed";
  /** The server's identity for the input once it has accepted it. */
  readonly requestKey: string | null;
  /** A final rejection cannot be retried with this input's key. */
  readonly rejectionReason?: string;
  /** Safe category of the last retryable attempt failure. */
  readonly failureReason?: GoatBotSendFailureCategory;
  /** Held while the bot could not take it: it sends by itself once the computer can take it again. */
  readonly waitingForConnection?: true;
}

/** Why a send failed, as closed categories a client can word. */
export type GoatBotSendFailureCategory =
  | "connection"
  | "preparing"
  | "provider"
  | "rejected"
  | "unknown_delivery";

export type GoatBotDelivery =
  | { readonly state: "queued" }
  | { readonly state: "sending" }
  | {
      readonly state: "failed";
      readonly clientKey: string;
      readonly rejectionReason?: string;
      /** Safe category of the last retryable attempt failure. */
      readonly failureReason?: GoatBotSendFailureCategory;
      /** Never sent (or retried): it goes by itself once the computer can take it again. */
      readonly waitingForConnection?: true;
    }
  | { readonly state: "sent" }
  | { readonly state: "delivered" }
  | { readonly state: "read"; readonly readAt: string };

export type GoatBotGroupPosition = "single" | "first" | "middle" | "last";

/** A file the person sent with a message, as its bubble names it. */
export interface GoatBotAttachmentLabel {
  readonly id: string;
  readonly type: string;
  readonly name: string;
}

export type GoatBotRow =
  | { readonly kind: "day"; readonly id: string; readonly at: string }
  | {
      readonly kind: "user";
      readonly id: string;
      /** The message's id (search hits name it; \`id\` is the turn item's). Absent on a row still sending. */
      readonly messageId?: string;
      /** This client's key for a message it is still sending; null once the server row exists. */
      readonly sendKey: string | null;
      /**
       * The server's input id. A pending row gets it when the server accepts the message and the
       * committed row carries the same id, which lets a view follow one message across both.
       */
      readonly requestKey: string | null;
      readonly text: string;
      /**
       * A reply's quoted source and the person's own words after it. `text` stays whole, so a
       * client that does not draw the quote still shows what was sent.
       */
      readonly quote?: string;
      readonly reply?: string;
      readonly attachments?: ReadonlyArray<GoatBotAttachmentLabel>;
      readonly createdAt: string;
      readonly delivery: GoatBotDelivery;
      readonly firstInGroup: boolean;
      readonly groupPosition: GoatBotGroupPosition;
      readonly showReceipt: boolean;
    }
  | {
      readonly kind: "bot";
      readonly id: string;
      /** The answer's message id (search hits name it); absent on rows that are not one assistant message. */
      readonly messageId?: string;
      /**
       * The list key and live-visual scope a client draws this reply under: `run-reply:<runId>:<n>` for the run's n-th
       * reply, so the streaming assistant text and the `user-notified:<seq>` bubble that replaces it at the run's end
       * keep one key (no remount flash), and earlier replies of the run never change theirs. The item id otherwise.
       */
      readonly renderKey?: string;
      readonly text: string;
      readonly createdAt: string;
      readonly tone: GoatBotBotTone;
      readonly proactive: boolean;
      readonly replyTo: string | null;
      /** Answers to pick, only while nothing has been sent since the question. */
      readonly options: ReadonlyArray<string>;
      /** Every answer the question offered, kept after it is answered; absent without choices. */
      readonly choices?: ReadonlyArray<string>;
      /** What the person sent back to a question, picked from its answers or typed. */
      readonly answer?: string;
      /** The input represented by a choice folded into this question. */
      readonly answerInputRowId?: string;
      /** Which of `choices` the answer is, when the person picked one. */
      readonly answerIndex?: number;
      /** The picked answer is still on its way; the question shows that in place of the pick's own message. */
      readonly answerSending?: boolean;
      /** When the picked answer was sent, for previews that read it as the newest message. */
      readonly answeredAt?: string;
      /** The task a picked answer goes to, so it answers this question wherever it is pressed. */
      readonly answerTaskId?: string;
      /** The task question a pick answers, sent so the server records which message answered. */
      readonly answerQuestionId?: string;
      readonly memory?: MemoryReportReference;
      readonly firstInGroup: boolean;
      readonly groupPosition: GoatBotGroupPosition;
    }
  | {
      readonly kind: "task";
      readonly id: string;
      readonly createdAt: string;
      readonly card: GoatBotTaskCard;
      readonly firstInGroup: boolean;
      readonly groupPosition: GoatBotGroupPosition;
    }
  | {
      /**
       * A page the bot made for the person with `html.render` (a chart, a report), drawn inline in its chat as on
       * web (apps/web/src/bot-home/botChatRows.ts keeps "html-render"). It reads as the bot's, beside its words.
       */
      readonly kind: "html-render";
      readonly id: string;
      readonly createdAt: string;
      readonly render: HtmlRenderReference;
      readonly firstInGroup: boolean;
      readonly groupPosition: GoatBotGroupPosition;
    }
  | {
      /**
       * An artifact the bot created or updated (artifact.create / update / promote): a chip opens it in the artifact
       * viewer, as one under a thread's turn does. Several writes to one artifact in a run are one row, newest version.
       */
      readonly kind: "artifact";
      readonly id: string;
      readonly createdAt: string;
      readonly artifact: GoatBotArtifactReference;
      readonly firstInGroup: boolean;
      readonly groupPosition: GoatBotGroupPosition;
    }
  | {
      /** A line about the bot itself, such as a rename or a paused routine. */
      readonly kind: "event";
      readonly botProposal?: BotProposalCard;
      readonly id: string;
      readonly text: string;
      /** The routine or task the line names, which a client can open. */
      readonly subject?: GoatBotEventSubject;
      readonly createdAt: string;
      readonly firstInGroup: boolean;
      readonly groupPosition: GoatBotGroupPosition;
    };

/**
 * Reception gives up after 45 seconds and then sends a failure note, so a reply that has not come
 * by this point is not coming and the reading indicator stops.
 */
export const GOAT_BOT_READING_LIMIT_MS = 90_000;

import type { ChannelQuestionId, ChannelTaskId } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";

import type { GoatBotRef } from "./availability.ts";
import type { GoatBotAttachmentLabel, GoatBotPendingInput } from "./rows.ts";

type EntryState = "queued" | "sending" | "accepted" | "failed";

/** Another bot a message is addressed to: the host delivers it to that bot's chat (`thread`). */
export interface GoatBotRouteTo {
  readonly botId: string;
  readonly threadId: string;
}

interface Entry<A> {
  readonly clientKey: string;
  readonly text: string;
  readonly attachments: ReadonlyArray<A>;
  readonly createdAt: string;
  readonly bot: GoatBotRef;
  readonly taskId?: ChannelTaskId;
  /** The task question this answers, from its card; every attempt sends it the same way. */
  readonly questionId?: ChannelQuestionId;
  /** Set when the message is addressed to another bot; its pending row shows in that bot's chat. */
  readonly routeTo?: GoatBotRouteTo;
  state: EntryState;
  queuedOrder: number;
  requestKey: string | null;
  rejectionReason: string | null;
}

export interface GoatBotSendQueueOptions<
  A extends GoatBotAttachmentLabel = GoatBotAttachmentLabel,
> {
  /**
   * Delivers one message. The key is the message's idempotency key on every attempt, so an
   * attempt must name the same files as the one before it.
   */
  readonly send: (message: {
    readonly clientKey: string;
    readonly text: string;
    readonly attachments: ReadonlyArray<A>;
    readonly receivedAt: string;
    readonly bot: GoatBotRef;
    readonly taskId?: ChannelTaskId;
    readonly questionId?: ChannelQuestionId;
    readonly routeTo?: GoatBotRouteTo;
  }) => Promise<{ readonly requestKey: string; readonly rejected?: string }>;
  /** Checked right before every attempt; when false the queue stops and waits for a retry. */
  readonly canDispatch: (bot: GoatBotRef) => boolean;
  readonly onChange: () => void;
  readonly onSubmit?: (clientKey: string, attachments: ReadonlyArray<A>) => void;
  readonly onForget?: (clientKey: string, attachments: ReadonlyArray<A>) => void;
  readonly makeKey: () => string;
  readonly now?: () => string;
}

export interface GoatBotSendQueue<A extends GoatBotAttachmentLabel = GoatBotAttachmentLabel> {
  /** Queues a message, with any files to send along, and returns its key. */
  readonly submit: (
    text: string,
    bot: GoatBotRef,
    attachments?: ReadonlyArray<A>,
    taskId?: ChannelTaskId,
    questionId?: ChannelQuestionId,
    routeTo?: GoatBotRouteTo,
  ) => string;
  /** Sends a failed message again under the same key. Ignored while it is in flight. */
  readonly retry: (clientKey: string) => void;
  readonly discard: (clientKey: string) => void;
  readonly dispose: () => void;
  /** Forgets accepted messages once their server rows exist. */
  readonly acknowledge: (requestKeys: ReadonlySet<string>) => void;
  readonly pendingInputs: () => ReadonlyArray<GoatBotPendingInput>;
}

/**
 * Sends queued messages one at a time per bot. Failed messages do not hold later ones;
 * a retry lands at its retry time. Each message keeps one key for all attempts.
 */
export function createGoatBotSendQueue<A extends GoatBotAttachmentLabel = GoatBotAttachmentLabel>(
  options: GoatBotSendQueueOptions<A>,
): GoatBotSendQueue<A> {
  const makeKey = options.makeKey;
  const now = options.now ?? (() => DateTime.formatIso(DateTime.nowUnsafe()));
  let entries: Entry<A>[] = [];
  const busy = new Set<string>();
  let pumping = false;
  let queuedOrder = 0;
  let disposed = false;
  let projectedKeys: ReadonlySet<string> = new Set();
  let snapshot: ReadonlyArray<GoatBotPendingInput> = [];

  const changed = () => {
    snapshot = entries.map((entry) => ({
      clientKey: entry.clientKey,
      threadId: entry.routeTo?.threadId ?? entry.bot.threadId,
      ...(entry.taskId === undefined ? {} : { taskId: entry.taskId }),
      ...(entry.questionId === undefined ? {} : { questionId: entry.questionId }),
      text: entry.text,
      ...(entry.attachments.length === 0
        ? {}
        : { attachments: entry.attachments.map(({ id, type, name }) => ({ id, type, name })) }),
      createdAt: entry.createdAt,
      state: entry.state,
      requestKey: entry.requestKey,
      ...(entry.rejectionReason === null ? {} : { rejectionReason: entry.rejectionReason }),
    }));
    options.onChange();
  };

  const pump = () => {
    if (pumping || disposed) return;
    pumping = true;
    try {
      while (!disposed) {
        const next = entries
          .filter(
            (entry) =>
              entry.state === "queued" &&
              !busy.has(JSON.stringify([entry.bot.environmentId, entry.bot.threadId])),
          )
          .reduce<Entry<A> | undefined>(
            (first, entry) =>
              first === undefined || entry.queuedOrder < first.queuedOrder ? entry : first,
            undefined,
          );
        if (next === undefined) break;
        const botKey = JSON.stringify([next.bot.environmentId, next.bot.threadId]);
        if (!options.canDispatch(next.bot)) {
          // Only this bot's messages wait for a retry; another bot's queue keeps going.
          const target = next.bot;
          for (const entry of entries) {
            if (
              entry.state === "queued" &&
              entry.bot.environmentId === target.environmentId &&
              entry.bot.threadId === target.threadId
            )
              entry.state = "failed";
          }
          changed();
          continue;
        }
        busy.add(botKey);
        next.state = "sending";
        changed();
        if (disposed) {
          busy.delete(botKey);
          break;
        }
        (async () =>
          options.send({
            clientKey: next.clientKey,
            text: next.text,
            attachments: next.attachments,
            receivedAt: next.createdAt,
            bot: next.bot,
            ...(next.taskId === undefined ? {} : { taskId: next.taskId }),
            ...(next.questionId === undefined ? {} : { questionId: next.questionId }),
            ...(next.routeTo === undefined ? {} : { routeTo: next.routeTo }),
          }))()
          .then(
            (result) => {
              next.state = result.rejected === undefined ? "accepted" : "failed";
              next.rejectionReason = result.rejected ?? null;
              next.requestKey = result.requestKey;
              if (projectedKeys.has(result.requestKey) || projectedKeys.has(next.clientKey)) {
                if (entries.includes(next)) options.onForget?.(next.clientKey, next.attachments);
                entries = entries.filter((entry) => entry !== next);
              }
            },
            (error: unknown) => {
              next.state = "failed";
              if (typeof error === "object" && error !== null) {
                if ("attachmentProblem" in error && error.attachmentProblem === "expired") {
                  next.rejectionReason = "Attachment expired. Please re-attach the file.";
                } else if (
                  "deliverableProblem" in error &&
                  typeof error.deliverableProblem === "string" &&
                  error.deliverableProblem.trim().length > 0
                ) {
                  next.rejectionReason = error.deliverableProblem.trim();
                }
              }
            },
          )
          .finally(() => {
            busy.delete(botKey);
            changed();
            pump();
          });
      }
    } finally {
      pumping = false;
    }
  };

  return {
    submit: (text, bot, attachments = [], taskId, questionId, routeTo) => {
      if (disposed) throw new Error("GOAT Bot send queue is disposed");
      // A message to another bot is a new message, never a task's answer.
      if (routeTo !== undefined && taskId !== undefined) {
        throw new Error("A message to another bot cannot answer a task");
      }
      const clientKey = makeKey();
      entries = [
        ...entries,
        {
          clientKey,
          text,
          attachments,
          createdAt: now(),
          bot: { ...bot },
          ...(taskId === undefined ? {} : { taskId }),
          ...(taskId === undefined || questionId === undefined ? {} : { questionId }),
          ...(routeTo === undefined ? {} : { routeTo: { ...routeTo } }),
          state: "queued",
          queuedOrder: queuedOrder++,
          requestKey: null,
          rejectionReason: null,
        },
      ];
      options.onSubmit?.(clientKey, attachments);
      changed();
      pump();
      return clientKey;
    },
    retry: (clientKey) => {
      const entry = entries.find((candidate) => candidate.clientKey === clientKey);
      if (entry?.state !== "failed" || entry.rejectionReason !== null) return;
      entry.state = "queued";
      entry.queuedOrder = queuedOrder++;
      changed();
      pump();
    },
    discard: (clientKey) => {
      const entry = entries.find((candidate) => candidate.clientKey === clientKey);
      if (entry?.state !== "failed") return;
      entries = entries.filter((candidate) => candidate !== entry);
      options.onForget?.(entry.clientKey, entry.attachments);
      changed();
    },
    dispose: () => {
      if (disposed) return;
      disposed = true;
      const forgotten = entries;
      entries = [];
      for (const entry of forgotten) options.onForget?.(entry.clientKey, entry.attachments);
      changed();
    },
    acknowledge: (requestKeys) => {
      projectedKeys = requestKeys;
      const kept = entries.filter(
        (entry) =>
          !requestKeys.has(entry.clientKey) &&
          (entry.requestKey === null || !requestKeys.has(entry.requestKey)),
      );
      if (kept.length === entries.length) return;
      for (const entry of entries) {
        if (!kept.includes(entry)) options.onForget?.(entry.clientKey, entry.attachments);
      }
      entries = kept;
      changed();
    },
    pendingInputs: () => snapshot,
  };
}

import type { ChannelQuestionId, ChannelTaskId } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";

import type { GoatBotRef } from "./availability.ts";
import { GOAT_BOT_NOT_ACCEPTED } from "./labels.ts";
import type { GoatBotAttachmentLabel, GoatBotPendingInput } from "./rows.ts";

type EntryState = "queued" | "sending" | "accepted" | "failed";

interface Entry<A> {
  readonly clientKey: string;
  readonly text: string;
  readonly attachments: ReadonlyArray<A>;
  readonly createdAt: string;
  readonly bot: GoatBotRef;
  readonly taskId?: ChannelTaskId;
  /** The task question this answers, from its card; every attempt sends it the same way. */
  readonly questionId?: ChannelQuestionId;
  state: EntryState;
  /** Held while the bot could not take it; sends by itself on resume (never attempted, or retried by the person). */
  waiting: boolean;
  /** Saved by `persist` (or no store); the first attempt waits for it so an app kill cannot lose it. */
  durable: boolean;
  queuedOrder: number;
  requestKey: string | null;
  rejectionReason: string | null;
}

/**
 * One unsent message as an outbox store keeps it across app restarts. `waiting` sends again by itself;
 * `failed` (an attempt whose outcome is unknown) waits for Retry; `rejected` can only be discarded.
 */
export interface GoatBotOutboxRecord<A extends GoatBotAttachmentLabel = GoatBotAttachmentLabel> {
  readonly clientKey: string;
  readonly text: string;
  readonly attachments: ReadonlyArray<A>;
  readonly createdAt: string;
  readonly bot: GoatBotRef;
  readonly taskId?: ChannelTaskId;
  readonly questionId?: ChannelQuestionId;
  readonly status: "waiting" | "failed" | "rejected";
  readonly rejectionReason?: string;
}

const MAX_REMEMBERED_ACCEPTED_KEYS = 512;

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
  }) => Promise<{ readonly requestKey: string; readonly rejected?: string }>;
  /** Checked right before every attempt; when false the queue stops and waits for a retry. */
  readonly canDispatch: (bot: GoatBotRef) => boolean;
  readonly onChange: () => void;
  readonly onSubmit?: (clientKey: string, attachments: ReadonlyArray<A>) => void;
  readonly onForget?: (clientKey: string, attachments: ReadonlyArray<A>) => void;
  readonly makeKey: () => string;
  readonly now?: () => string;
  /**
   * Saves every message not yet accepted, after each change. A new message's first attempt waits
   * until the save that holds it settles; a failed save is reported by the store and the message
   * still sends.
   */
  readonly persist?: (records: ReadonlyArray<GoatBotOutboxRecord<A>>) => Promise<void>;
}

export interface GoatBotSendQueue<A extends GoatBotAttachmentLabel = GoatBotAttachmentLabel> {
  /** Queues a message, with any files to send along, and returns its key. */
  readonly submit: (
    text: string,
    bot: GoatBotRef,
    attachments?: ReadonlyArray<A>,
    taskId?: ChannelTaskId,
    questionId?: ChannelQuestionId,
  ) => string;
  /** Sends a failed message again under the same key. Ignored while it is in flight. */
  readonly retry: (clientKey: string) => void;
  readonly discard: (clientKey: string) => void;
  /** Sends again every message held while the bot could not take it, in order, under the same keys. */
  readonly resume: () => void;
  /**
   * Adds messages a store kept across a restart. Keys already held, accepted or shown by the
   * server are skipped; none is sent until `resume` or Retry.
   */
  readonly restore: (records: ReadonlyArray<GoatBotOutboxRecord<A>>) => void;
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
  const acceptedKeys = new Set<string>();
  const persist = options.persist;

  const records = (): ReadonlyArray<GoatBotOutboxRecord<A>> =>
    entries.flatMap((entry): ReadonlyArray<GoatBotOutboxRecord<A>> => {
      if (entry.state === "accepted") return [];
      const status =
        entry.rejectionReason !== null
          ? "rejected"
          : entry.state === "queued" || (entry.state === "failed" && entry.waiting)
            ? "waiting"
            : // A send in flight when the app stops has an unknown outcome: Retry, never by itself.
              "failed";
      return [
        {
          clientKey: entry.clientKey,
          text: entry.text,
          attachments: entry.attachments,
          createdAt: entry.createdAt,
          bot: entry.bot,
          ...(entry.taskId === undefined ? {} : { taskId: entry.taskId }),
          ...(entry.questionId === undefined ? {} : { questionId: entry.questionId }),
          status,
          ...(entry.rejectionReason === null ? {} : { rejectionReason: entry.rejectionReason }),
        },
      ];
    });

  // The last save started; an attempt waits for the one that records it as attempted.
  let lastSave: Promise<void> = Promise.resolve();
  const save = () => {
    if (persist === undefined || disposed) return;
    const saving = entries.filter((entry) => !entry.durable);
    const settle = () => {
      let unblocked = false;
      for (const entry of saving) {
        if (!entry.durable) {
          entry.durable = true;
          unblocked = true;
        }
      }
      if (unblocked) pump();
    };
    const stored = records();
    lastSave = Promise.resolve()
      .then(() => persist(stored))
      .then(settle, settle);
  };

  const changed = () => {
    snapshot = entries.map((entry) => ({
      clientKey: entry.clientKey,
      threadId: entry.bot.threadId,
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
      ...(entry.state === "failed" && entry.waiting ? { waitingForConnection: true as const } : {}),
    }));
    save();
    options.onChange();
  };

  const rememberAccepted = (clientKey: string) => {
    acceptedKeys.add(clientKey);
    if (acceptedKeys.size > MAX_REMEMBERED_ACCEPTED_KEYS) {
      const oldest = acceptedKeys.values().next().value;
      if (oldest !== undefined) acceptedKeys.delete(oldest);
    }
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
              entry.durable &&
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
            ) {
              entry.state = "failed";
              entry.waiting = true;
            }
          }
          changed();
          continue;
        }
        busy.add(botKey);
        next.state = "sending";
        next.waiting = false;
        changed();
        if (disposed) {
          busy.delete(botKey);
          break;
        }
        const message = {
            clientKey: next.clientKey,
            text: next.text,
            attachments: next.attachments,
            receivedAt: next.createdAt,
            bot: next.bot,
            ...(next.taskId === undefined ? {} : { taskId: next.taskId }),
            ...(next.questionId === undefined ? {} : { questionId: next.questionId }),
        };
        // With a store, the attempt starts once it is saved as attempted (`failed`, never `waiting`), so an
        // app killed right after the server took it can never send it again by itself.
        const attempted = lastSave;
        (persist === undefined
          ? (async () => options.send(message))()
          : attempted.then(() => {
              if (disposed) throw new Error("GOAT Bot send queue is disposed");
              return options.send(message);
            }))
          .then(
            (result) => {
              next.state = result.rejected === undefined ? "accepted" : "failed";
              next.rejectionReason = result.rejected ?? null;
              next.requestKey = result.requestKey;
              if (result.rejected === undefined) rememberAccepted(next.clientKey);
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
    submit: (text, bot, attachments = [], taskId, questionId) => {
      if (disposed) throw new Error("GOAT Bot send queue is disposed");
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
          state: "queued",
          waiting: false,
          durable: persist === undefined,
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
      entry.waiting = false;
      entry.queuedOrder = queuedOrder++;
      changed();
      pump();
    },
    resume: () => {
      if (disposed) return;
      let resumed = false;
      for (const entry of [...entries].sort((a, b) => a.queuedOrder - b.queuedOrder)) {
        if (entry.state !== "failed" || !entry.waiting || entry.rejectionReason !== null) continue;
        entry.state = "queued";
        entry.waiting = false;
        entry.queuedOrder = queuedOrder++;
        resumed = true;
      }
      if (!resumed) return;
      changed();
      pump();
    },
    restore: (stored) => {
      if (disposed) return;
      const held = new Set(entries.map((entry) => entry.clientKey));
      const added: Entry<A>[] = [];
      for (const record of stored) {
        if (
          held.has(record.clientKey) ||
          acceptedKeys.has(record.clientKey) ||
          projectedKeys.has(record.clientKey)
        )
          continue;
        held.add(record.clientKey);
        added.push({
          clientKey: record.clientKey,
          text: record.text,
          attachments: record.attachments,
          createdAt: record.createdAt,
          bot: { environmentId: record.bot.environmentId, threadId: record.bot.threadId },
          ...(record.taskId === undefined ? {} : { taskId: record.taskId }),
          ...(record.taskId === undefined || record.questionId === undefined
            ? {}
            : { questionId: record.questionId }),
          state: "failed",
          waiting: record.status === "waiting",
          durable: true,
          queuedOrder: queuedOrder++,
          requestKey: null,
          rejectionReason:
            record.status === "rejected" ? (record.rejectionReason ?? GOAT_BOT_NOT_ACCEPTED) : null,
        });
      }
      if (added.length === 0) return;
      // Restored messages were written before anything typed since; they keep their place first.
      const firstOrder = Math.min(...entries.map((entry) => entry.queuedOrder), Infinity);
      added.forEach((entry, index) => {
        entry.queuedOrder = Number.isFinite(firstOrder) ? firstOrder - added.length + index : entry.queuedOrder;
      });
      entries = [...added, ...entries];
      for (const entry of added) options.onSubmit?.(entry.clientKey, entry.attachments);
      changed();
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

import type { ChannelQuestionId, ChannelTaskId } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";

import type { GoatBotRef } from "./availability.ts";
import { GOAT_BOT_NOT_ACCEPTED } from "./labels.ts";
import type { GoatBotAttachmentLabel, GoatBotPendingInput } from "./rows.ts";

export type GoatBotSendFailureCategory = "connection" | "preparing" | "provider" | "rejected" | "unknown_delivery";

/** Only locally assigned, closed categories can become visible text. */
export function goatBotSendFailureReason(error: unknown): GoatBotSendFailureCategory | null {
  if (typeof error !== "object" || error === null || !("sendFailureCategory" in error)) return null;
  switch (error.sendFailureCategory) {
    case "connection": case "preparing": case "provider": case "rejected": case "unknown_delivery":
      return error.sendFailureCategory;
    default: return null;
  }
}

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
  /** Held while the bot could not take it; sends by itself on resume (never attempted, or retried by the person). */
  waiting: boolean;
  /** Saved by `persist` (or no store); the first attempt waits for it so an app kill cannot lose it. */
  durable: boolean;
  /** What the last save that succeeded holds for it; null while nothing is known to be on disk. */
  stored: GoatBotOutboxRecord["status"] | null;
  queuedOrder: number;
  requestKey: string | null;
  rejectionReason: string | null;
  failureReason: GoatBotSendFailureCategory | null;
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
  /** Set when the message is addressed to another bot (#5890); a restored one still goes there. */
  readonly routeTo?: GoatBotRouteTo;
  readonly status: "waiting" | "failed" | "rejected";
  readonly rejectionReason?: string;
}

const MAX_REMEMBERED_ACCEPTED_KEYS = 512;
const FIRST_SAVE_RETRY_MS = 1_000;
const MAX_SAVE_RETRY_MS = 30_000;

/** An attempt refused because the disk still says the message waits, which a restart would send again. */
class GoatBotOutboxUnsavedError extends Error {
  constructor() {
    super("The message could not be saved as sent; Retry sends it.");
  }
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
    routeTo?: GoatBotRouteTo,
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

  const storedStatus = (entry: Entry<A>): GoatBotOutboxRecord["status"] =>
    entry.rejectionReason !== null
      ? "rejected"
      : entry.state === "queued" || (entry.state === "failed" && entry.waiting)
        ? "waiting"
        : // A send in flight when the app stops has an unknown outcome: Retry, never by itself.
          "failed";

  const records = (kept: ReadonlyArray<Entry<A>>): ReadonlyArray<GoatBotOutboxRecord<A>> =>
    kept.map(
      (entry): GoatBotOutboxRecord<A> => (
        {
          clientKey: entry.clientKey,
          text: entry.text,
          attachments: entry.attachments,
          createdAt: entry.createdAt,
          bot: entry.bot,
          ...(entry.taskId === undefined ? {} : { taskId: entry.taskId }),
          ...(entry.questionId === undefined ? {} : { questionId: entry.questionId }),
          ...(entry.routeTo === undefined ? {} : { routeTo: entry.routeTo }),
          status: storedStatus(entry),
          ...(entry.rejectionReason === null ? {} : { rejectionReason: entry.rejectionReason }),
        }
      ),
    );

  // The last save started; an attempt waits for the one that records it as attempted.
  let lastSave: Promise<void> = Promise.resolve();
  // A failed save is tried again with backoff, so a message kept while storage failed is saved once it works.
  let saveRetryMs = FIRST_SAVE_RETRY_MS;
  let saveRetry: ReturnType<typeof setTimeout> | null = null;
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
    const kept = entries.filter((entry) => entry.state !== "accepted");
    const written = kept.map((entry) => [entry, storedStatus(entry)] as const);
    const stored = records(kept);
    lastSave = Promise.resolve()
      .then(() => persist(stored))
      .then(
        () => {
          for (const [entry, status] of written) entry.stored = status;
          saveRetryMs = FIRST_SAVE_RETRY_MS;
          settle();
        },
        () => {
          if (!disposed && saveRetry === null) {
            saveRetry = setTimeout(() => {
              saveRetry = null;
              save();
            }, saveRetryMs);
            saveRetryMs = Math.min(saveRetryMs * 2, MAX_SAVE_RETRY_MS);
          }
          settle();
        },
      );
  };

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
      ...(entry.state === "failed" && entry.rejectionReason === null && entry.failureReason !== null
        ? { failureReason: entry.failureReason }
        : {}),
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
            ...(next.routeTo === undefined ? {} : { routeTo: next.routeTo }),
        };
        // With a store, the attempt starts once it is saved as attempted (`failed`, never `waiting`), so an
        // app killed right after the server took it can never send it again by itself. While the disk still
        // says it waits (that save failed), it does not go: it fails with Retry instead.
        const attempted = lastSave;
        (persist === undefined
          ? (async () => options.send(message))()
          : attempted.then(() => {
              if (disposed) throw new Error("GOAT Bot send queue is disposed");
              if (next.stored === "waiting") throw new GoatBotOutboxUnsavedError();
              return options.send(message);
            }))
          .then(
            (result) => {
              next.state = result.rejected === undefined ? "accepted" : "failed";
              next.rejectionReason = result.rejected ?? null;
              next.failureReason = null;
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
              next.failureReason =
                next.rejectionReason === null ? goatBotSendFailureReason(error) : null;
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
          waiting: false,
          durable: persist === undefined,
          stored: null,
          queuedOrder: queuedOrder++,
          requestKey: null,
          rejectionReason: null,
          failureReason: null,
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
      entry.failureReason = null;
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
        entry.failureReason = null;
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
          ...(record.routeTo === undefined || record.taskId !== undefined
            ? {}
            : { routeTo: { botId: record.routeTo.botId, threadId: record.routeTo.threadId } }),
          state: "failed",
          waiting: record.status === "waiting",
          durable: true,
          stored: record.status,
          queuedOrder: queuedOrder++,
          requestKey: null,
          failureReason: null,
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
      if (saveRetry !== null) clearTimeout(saveRetry);
      saveRetry = null;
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

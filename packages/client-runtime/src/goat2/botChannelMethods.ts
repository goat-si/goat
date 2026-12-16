import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import {
  AuthOrchestrationOperateScope,
  CHANNEL_GATEWAY_WS_METHODS,
  CHANNEL_LIST_TASKS_MAX_LIMIT,
  ChannelGatewayError,
  ChannelIngestResult,
  ChannelListBotThreadsResult,
  ChannelListTasksResult,
  ChannelTask,
  type ChannelIngestInput,
  type ChannelListBotThreadsInput,
  type ChannelListTasksRpcInput,
  type ChannelTaskStatus,
} from "@goat2/contracts";
import type { BotProfile as Goat2BotProfile, ThreadCard } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import {
  BotRosterError,
  currentRefreshedRoster,
  ensureGoat2BotsSnapshot,
  getGoat2CachedBots,
  goat2BotsShellSynced,
  mapBotError,
  readGoat2BotRoster,
} from "./botMethods.ts";
import type { GoatBotSendFailureCategory } from "../goatBot/sendQueue.ts";
import { Goat2CommandError, Goat2ResultUnknownError, Goat2WireClosedError, Goat2WireError } from "./wire.ts";
import { mapChatAttachments } from "./commandMethod.ts";
import { isTaskScopedChannelInput } from "./phonePolicy.ts";
import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";
import {
  getGoat2CardMap,
  goat2CardKey,
  recordGoat2AttachmentThread,
  selectGoat2ChildCards,
  type Goat2CardMap,
  type Goat2Wire,
} from "./threadRegistry.ts";

/**
 * GOAT Bot chat and work on a GOAT 2 host. GOAT 2 has no channel ledger: a message to a bot is a
 * `send_input` on that bot's session thread, and a bot's work is the threads its session thread
 * started (its child cards, local or delegated to another machine).
 */

const CARDS_READ_WAIT_MS = 3_000;
const DEFAULT_LIST_LIMIT = 50;

const isLiveBot = (bot: Goat2BotProfile) =>
  !(typeof bot.archivedAt === "string" && bot.archivedAt.trim().length > 0);

const iso = (value: string | null | undefined): string | undefined => {
  if (typeof value !== "string" || value.trim().length === 0) return undefined;
  const ms = Date.parse(value);
  return Number.isNaN(ms) ? undefined : new Date(ms).toISOString();
};

/**
 * One read of the host's cards (remote machines' included) when no shell keeps the registry
 * current. Only a read that reached `cards_caught_up` answers: a refused subscription fails with
 * its error and a read that did not catch up in time fails, so a list never claims work is absent
 * from a partial snapshot.
 */
function readGoat2CardsOnce(wire: Goat2Wire): Effect.Effect<Goat2CardMap, unknown> {
  return Effect.suspend(() => {
    const cards = new Map<string, ThreadCard>();
    let caughtUp = false;
    const read = wire.subscribe({ type: "subscribe_cards", after: null, includeRemote: true }).pipe(
      Stream.takeUntil((frame) => frame.type === "cards_caught_up"),
      Stream.runForEach((frame) =>
        Effect.sync(() => {
          if (frame.type === "cards_caught_up") {
            caughtUp = true;
          } else if (frame.type === "card_changed") {
            cards.set(goat2CardKey(frame.card.id, frame.card.machine), frame.card);
          } else if (frame.type === "cards_changed") {
            for (const card of frame.cards) cards.set(goat2CardKey(card.id, card.machine), card);
          } else if (frame.type === "card_removed") {
            cards.delete(goat2CardKey(frame.threadId, frame.machine));
          } else if (frame.type === "cards_reset") {
            for (const [key, card] of cards) {
              if ((card.machine?.nodeId ?? null) === (frame.machine?.nodeId ?? null)) cards.delete(key);
            }
          }
        }),
      ),
    );
    return Effect.raceFirst(read, Effect.sleep(`${CARDS_READ_WAIT_MS} millis`)).pipe(
      Effect.flatMap(() =>
        caughtUp
          ? Effect.succeed(cards as Goat2CardMap)
          : Effect.fail(new ChannelGatewayError({ reason: "delivery_failed" })),
      ),
    );
  });
}

/** The live shell's registry when one runs, else one read of the cards. */
function goat2BotCards(wire: Goat2Wire): Effect.Effect<Goat2CardMap, unknown> {
  return Effect.gen(function* () {
    yield* ensureGoat2BotsSnapshot(wire);
    if (goat2BotsShellSynced(wire)) return getGoat2CardMap(wire);
    return yield* readGoat2CardsOnce(wire);
  });
}

interface BotWorkCard {
  readonly bot: Goat2BotProfile;
  readonly card: ThreadCard;
  /** The id this client opens the thread by (remote cards carry their machine). */
  readonly threadId: string;
  readonly lastActivityAt: string;
}

/** The threads a bot's session thread started, newest activity first; archived ones are left out. */
function botWorkCards(
  cards: Goat2CardMap,
  bots: ReadonlyArray<Goat2BotProfile>,
  hostNodeId: string | undefined,
): ReadonlyArray<BotWorkCard> {
  // A bot's chats: its session thread and its chat tabs (#4246), each starting its own work.
  const chatsOf = (bot: Goat2BotProfile) => [bot.sessionThreadId, ...(bot.chatTabs ?? []).map((tab) => tab.threadId)];
  const sessionThreads = new Set(bots.flatMap(chatsOf));
  const work: Array<BotWorkCard> = [];
  for (const bot of bots) {
    for (const card of chatsOf(bot).flatMap((chat) => selectGoat2ChildCards(cards, chat, hostNodeId))) {
      if (card.archivedAt !== null || card.sideChatOf !== undefined) continue;
      if (!card.machine && sessionThreads.has(card.id)) continue;
      const updatedAt = iso(card.updatedAt) ?? new Date(0).toISOString();
      work.push({
        bot,
        card,
        threadId: card.machine ? encodeRemoteMachineThreadId(card.machine.nodeId, card.id) : card.id,
        lastActivityAt: iso(card.lastActivityAt) ?? updatedAt,
      });
    }
  }
  return work.sort(
    (a, b) => b.lastActivityAt.localeCompare(a.lastActivityAt) || a.threadId.localeCompare(b.threadId),
  );
}

/**
 * A thread's state as a task status: an active run is running (or waiting on the person); with
 * none, the last finished run says how it ended, and a thread that never ran has only been received.
 */
export function goat2CardTaskStatus(card: ThreadCard): ChannelTaskStatus {
  const waiting = card.status === "needs_you" || (card.openAsks ?? 0) > 0;
  if (card.activeRunId !== undefined) return waiting ? "waiting_input" : "running";
  if (card.status === "queued") return "dispatching";
  if (card.status === "needs_you") return "waiting_input";
  if (card.status === "running") return "running";
  if (card.status === "failed") return "failed";
  switch (card.latestRunOutcome) {
    case "failed":
      return "failed";
    case "interrupted":
    case "stopped_by_person":
      return "cancelled";
    case null:
    case undefined:
      return card.latestRunCompletedAt ? "completed" : "received";
    default:
      return "completed";
  }
}

const TERMINAL = new Set<ChannelTaskStatus>(["completed", "failed", "cancelled"]);

/** The host's `botWorkKind` as GOAT 1's work kind: general work is a chore; absent stays unknown. */
const workKindOf = (card: ThreadCard): "coding" | "chore" | undefined =>
  card.botWorkKind === "coding" ? "coding" : card.botWorkKind === "general" ? "chore" : undefined;

const childWorkState = (status: ChannelTaskStatus) =>
  status === "completed" || status === "failed" || status === "cancelled" ? status : "bound";

const taskTitle = (card: ThreadCard) => card.title.trim() || "Untitled task";

function toChannelTask(work: BotWorkCard, environmentId: string): ChannelTask | null {
  const { bot, card } = work;
  const status = goat2CardTaskStatus(card);
  const updatedAt = iso(card.updatedAt) ?? work.lastActivityAt;
  const preview = TERMINAL.has(status) ? goatBotPreviewText(card.latestAnswerExcerpt) : "";
  const completedAt = TERMINAL.has(status) ? iso(card.latestRunCompletedAt) : undefined;
  const host = card.machine?.name.trim() || undefined;
  try {
    return Schema.decodeUnknownSync(ChannelTask)({
      taskId: work.threadId,
      kind: "work",
      conversationId: bot.sessionThreadId,
      originBindingId: `goat2-bot:${bot.botId}`,
      originAddress: { kind: "goat", environmentId, threadId: bot.sessionThreadId },
      originInputId: work.threadId,
      requester: {
        ownerId: environmentId,
        principalId: bot.botId,
        displayName: bot.name.trim() || "GOAT Bot",
        originKind: "goat",
        runtimeModeCeiling: card.engine.runtimeMode,
        grantedScopes: [],
      },
      title: taskTitle(card),
      instruction: "",
      status,
      version: Math.max(1, Math.trunc(card.cardSeq)),
      generation: 1,
      ...(card.projectId !== null ? { projectId: card.projectId } : {}),
      ...(host !== undefined ? { host } : {}),
      worker: {
        environmentId,
        threadId: work.threadId,
        generation: 1,
        ...(card.activeRunId !== undefined ? { runId: card.activeRunId } : {}),
        ...(host !== undefined ? { host } : {}),
      },
      ...(preview ? { resultSummary: preview } : {}),
      openQuestions: [],
      createdAt: iso(card.createdAt) ?? updatedAt,
      updatedAt,
      ...(completedAt !== undefined ? { completedAt } : {}),
    });
  } catch {
    return null;
  }
}

function botsFor(botId: string | undefined): (bots: ReadonlyArray<Goat2BotProfile>) => ReadonlyArray<Goat2BotProfile> {
  return (bots) => bots.filter((bot) => isLiveBot(bot) && (botId === undefined || bot.botId === botId));
}

/** `channel.listTasks`: a bot's work (or every bot's, without a bot id), newest activity first. */
export function listGoat2BotTasks(
  wire: Goat2Wire,
  input: ChannelListTasksRpcInput,
): Effect.Effect<ChannelListTasksResult, ChannelGatewayError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const cards = yield* goat2BotCards(wire);
    const bots = botsFor(input.botId)(getGoat2CachedBots(wire));
    const statuses = input.status === undefined ? null : new Set<string>(input.status);
    const tasks = botWorkCards(cards, bots, wire.hostNodeId)
      .map((work) => toChannelTask(work, hello.environmentId))
      .filter((task): task is ChannelTask => task !== null && (statuses === null || statuses.has(task.status)));
    const limit = Math.min(input.limit ?? DEFAULT_LIST_LIMIT, CHANNEL_LIST_TASKS_MAX_LIMIT);
    const offset = input.cursor === undefined ? 0 : Number.parseInt(input.cursor, 10);
    if (!Number.isSafeInteger(offset) || offset < 0) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "invalid_input" }));
    }
    const page = tasks.slice(offset, offset + limit);
    const next = offset + page.length;
    return Schema.decodeUnknownSync(ChannelListTasksResult)({
      tasks: page,
      ...(next < tasks.length ? { nextCursor: String(next) } : {}),
    });
  }).pipe(Effect.mapError(mapBotError));
}

/**
 * `channel.listBotThreads`: Home's current list for one bot (the main bot without an id). Each
 * thread the bot started is a task row with the thread as its coding row, so the row opens it;
 * the thread stays in Threads. History, snoozes and follows are not served (none is advertised).
 */
export function listGoat2BotThreads(
  wire: Goat2Wire,
  input: ChannelListBotThreadsInput,
): Effect.Effect<ChannelListBotThreadsResult, ChannelGatewayError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const cards = yield* goat2BotCards(wire);
    // The main bot without an id: by role, since a GOAT 2 host names it "goat", not v1's "main".
    const bots =
      input.botId === undefined
        ? getGoat2CachedBots(wire).filter((bot) => isLiveBot(bot) && bot.role === "main")
        : botsFor(input.botId)(getGoat2CachedBots(wire));
    const rows = botWorkCards(cards, bots, wire.hostNodeId).flatMap((work) => {
      const status = goat2CardTaskStatus(work.card);
      const updatedAt = iso(work.card.updatedAt) ?? work.lastActivityAt;
      const completedAt = TERMINAL.has(status) ? iso(work.card.latestRunCompletedAt) : undefined;
      const title = taskTitle(work.card);
      return [
        {
          kind: "task" as const,
          task: {
            taskId: work.threadId,
            title,
            status,
            version: Math.max(1, Math.trunc(work.card.cardSeq)),
            updatedAt,
            ...(completedAt !== undefined ? { completedAt } : {}),
          },
          view: { taskId: work.threadId, pinnedAt: null, doneAt: null, readThrough: null },
          lastActivityAt: work.lastActivityAt,
          unread: false,
          mainMessagesSinceQuiet: 0,
        },
        {
          kind: "coding" as const,
          taskId: work.threadId,
          environmentId: hello.environmentId,
          threadId: work.threadId,
          title,
          state: childWorkState(status),
          lastActivityAt: work.lastActivityAt,
          ...(workKindOf(work.card) !== undefined ? { workKind: workKindOf(work.card) } : {}),
        },
      ];
    });
    return Schema.decodeUnknownSync(ChannelListBotThreadsResult)({
      rows,
      mainMessageCount: 0,
      ...(input.checkSnoozes !== undefined ? { activeSnoozes: [] } : {}),
    });
  }).pipe(Effect.mapError(mapBotError));
}

/**
 * `channel.ingest` for the GOAT bot: the message goes to the bot whose session thread the reply
 * address names, as `send_input` keyed by the idempotency key (a resend returns the first
 * receipt). The receipt's input id is the host's, which the timeline's user message carries.
 * Input tied to a task or question is refused before anything is sent: GOAT 2 has no ledger
 * tasks, so the context would be lost (phones hide that input: `isGoat2PhoneLocalOnlyRpcMethod`).
 */
export function ingestGoat2BotMessage(
  wire: Goat2Wire,
  input: ChannelIngestInput,
): Effect.Effect<ChannelIngestResult, ChannelGatewayError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const address = input.replyAddress;
    if (input.kind !== "goat" || address.kind !== "goat" || isTaskScopedChannelInput(input)) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "invalid_input" }));
    }
    // A message addressed to another bot is a new message to that bot, never a task's answer.
    if (input.targetBotId !== undefined && input.taskId !== undefined) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "invalid_input" }));
    }
    if (address.environmentId !== hello.environmentId) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "not_found" }));
    }
    const remote = decodeRemoteMachineThreadId(address.threadId);
    const owner = input.expectedPoolOwner;
    const remoteNode = owner && owner.nodeId !== hello.environmentId ? owner.nodeId : undefined;
    if (remote?.nodeId !== remoteNode) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "not_found" }));
    }
    const bots = yield* readGoat2BotRoster(wire, owner);
    const bot = bots.find(
      (candidate) => isLiveBot(candidate) && (candidate.sessionThreadId === address.threadId ||
        candidate.chatTabs?.some((tab) => tab.threadId === address.threadId && !tab.closedAt)),
    );
    if (bot === undefined) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "not_found" }));
    }
    const attachments = yield* mapChatAttachments(
      input.attachments,
      () => new ChannelGatewayError({ reason: "invalid_input" }),
    );
    // The host routes a message addressed to another bot to that bot's session thread (composer `bot` record,
    // crates/goat2-host-core/src/core/commands/bot_target.rs) and refuses one whose bot cannot take it.
    const target =
      input.targetBotId === undefined
        ? undefined
        : bots.find((candidate) => candidate.botId === input.targetBotId);
    const contextRecords =
      input.targetBotId === undefined
        ? undefined
        : [
            {
              kind: "bot" as const,
              mentionId: "bot-target",
              botId: input.targetBotId,
              ...(target?.name.trim() ? { name: target.name.trim() } : {}),
            },
          ];
    // Attachment preparation can yield to owner, profile or grant invalidation.
    if (!remoteNode) {
      const current = currentRefreshedRoster(wire, owner);
      if (current !== undefined) {
        if (hello.scopes !== undefined && !hello.scopes.includes(AuthOrchestrationOperateScope)) {
          return yield* Effect.fail(new ChannelGatewayError({ reason: "forbidden" }));
        }
        if (!current?.includes(bot) || (input.targetBotId !== undefined && (!target || !current.includes(target)))) {
          return yield* Effect.fail(new ChannelGatewayError({ reason: "delivery_failed" }));
        }
      }
    }
    const value = yield* wire.command(
      {
        type: "send_input",
        threadId: address.threadId,
        ...(input.expectedPoolOwner ? { expectedPoolOwner: input.expectedPoolOwner } : {}),
        text: input.text,
        mode: "followup",
        ...(attachments !== undefined ? { attachments } : {}),
        ...(contextRecords !== undefined ? { contextRecords } : {}),
      },
      { clientRequestId: input.idempotencyKey },
    );
    // The thread the message landed in: the addressed bot's chat when the host routed it.
    const landed =
      typeof value?.threadId === "string" && value.threadId.length > 0
        ? remote ? encodeRemoteMachineThreadId(remote.nodeId, value.threadId) : value.threadId
        : address.threadId;
    if (attachments !== undefined) {
      for (const att of attachments) {
        recordGoat2AttachmentThread(wire, att.id, landed);
      }
    }
    const inputId = value?.inputId;
    if (typeof inputId !== "string" || inputId.trim().length === 0) {
      // The host took the message but named no input: the timeline cannot match it.
      return yield* Effect.fail(
        new ChannelGatewayError({ reason: "delivery_failed", deliveryOutcome: "unknown" }),
      );
    }
    return Schema.decodeUnknownSync(ChannelIngestResult)({
      inputId,
      conversationId: landed,
      bindingId: `goat2-bot:${landed === address.threadId ? bot.botId : (target?.botId ?? input.targetBotId)}`,
      duplicate: false,
      state: "accepted",
      acceptedAt: new Date().toISOString(),
      taskIds: [],
    });
  }).pipe(Effect.mapError((error) => {
    const mapped = mapBotError(error);
    let category: GoatBotSendFailureCategory | undefined;
    if (error instanceof BotRosterError) {
      category = error.rosterProblem === "unreachable" ? "connection" : "preparing";
    } else if (error instanceof Goat2CommandError) {
      if (error.reason === "brain_fenced" || error.reason === "pool_brain_unavailable") category = "preparing";
      else if (error.reason === "provider_unavailable" || error.reason === "provider_not_available") category = "provider";
      else if (mapped.reason === "delivery_failed" && mapped.deliverableProblem === undefined) category = "rejected";
    } else if (error instanceof Goat2ResultUnknownError) category = "unknown_delivery";
    else if (error instanceof Goat2WireClosedError || error instanceof Goat2WireError) category = "connection";
    else if (error instanceof ChannelGatewayError && error.deliveryOutcome === "unknown") category = "unknown_delivery";
    return category === undefined ? mapped : Object.assign(mapped, { sendFailureCategory: category });
  }));
}

export const registerGoat2BotChannelMethods = () => ({
  [CHANNEL_GATEWAY_WS_METHODS.ingest]: (wire: Goat2Wire, input: unknown) =>
    ingestGoat2BotMessage(wire, input as ChannelIngestInput),
  [CHANNEL_GATEWAY_WS_METHODS.listTasks]: (wire: Goat2Wire, input: unknown) =>
    listGoat2BotTasks(wire, (input ?? {}) as ChannelListTasksRpcInput),
  [CHANNEL_GATEWAY_WS_METHODS.listBotThreads]: (wire: Goat2Wire, input: unknown) =>
    listGoat2BotThreads(wire, (input ?? {}) as ChannelListBotThreadsInput),
});

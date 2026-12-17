import {
  CHANNEL_GATEWAY_WS_METHODS,
  CHANNEL_BOT_THREADS_SNOOZE_CHECK_LIMIT,
  type ChannelBotRef,
  type BotId,
  type ChannelIngestInput,
  type ChannelListBotsInput,
  type ChannelListBotThreadsInput,
  type ChannelQuestionId,
  type ChannelSubscribeTaskChangesInput,
  type ChannelTaskId,
  type ChatAttachment,
  type EnvironmentId,
  isChannelChildWorkActive,
  SLACK_CHANNEL_WS_METHODS,
} from "@goat2/contracts";
import { AsyncResult, Atom, type AtomRegistry } from "effect/reactivity";
import * as Effect from "effect/Effect";
import * as Arr from "effect/Array";
import * as Option from "effect/Option";

import type { EnvironmentRegistry } from "../connection/registry.ts";
import { botRowListedUntil, botRowRetiresAt } from "../goatBot/taskVisibility.ts";
import { sameBotColor } from "../goatBot/botColor.ts";
import { selectHomeCurrentOpenableWork } from "../goatBot/homeCurrentOpenableWork.ts";
import { goatBotListedWork, type GoatBotWorkRef } from "../goatBot/visibility.ts";
import {
  currentSession,
  EnvironmentRpcUnavailableError,
  requestInSession,
  subscribeOrUnavailable,
} from "../rpc/client.ts";
import {
  createEnvironmentRpcCommand,
  createEnvironmentRpcQueryAtomFamily,
  createEnvironmentRpcSubscriptionAtomFamily,
  createEnvironmentSubscriptionAtomFamily,
} from "./runtime.ts";
import { createCommandPermissions } from "./commandPermissions.ts";
import { createEnvironmentSessionAtoms } from "./session.ts";
import { environmentConnectionAtoms } from "./environmentConnections.ts";

const NO_WORK: ReadonlyArray<GoatBotWorkRef> = Object.freeze([]);
// setTimeout's longest delay; a later expiry re-arms when this one fires.
const MAX_TIMER_MS = 2_147_483_647;
const CUTOFF_MARGIN_MS = 1_000;
const CUTOFF_RETRY_MS = 60_000;
const CUTOFF_RETRY_WINDOW_MS = 10 * 60_000;
// A remote launch can be listed before its destination identity is saved; re-read briefly.
const PENDING_REMOTE_RETRY_MS = 5_000;
const PENDING_REMOTE_WINDOW_MS = 2 * 60_000;

/**
 * Commands and queries for the GOAT bot, the channel ledger, and Slack settings. Bot messages
 * go through `ingest`, which returns once the server stored the message; the reply arrives on
 * the bot thread. Sends are not serialized: the bot takes a new message while work runs.
 */
/** How long the task change stream stays open after its last view unmounts. */
const TASK_CHANGES_IDLE_TTL_MS = 2_000;

export function createChannelEnvironmentAtoms<R, E>(
  runtime: Atom.AtomRuntime<EnvironmentRegistry | R, E>,
) {
  const sessions = createEnvironmentSessionAtoms(runtime);
  const taskChanges = createEnvironmentSubscriptionAtomFamily(runtime, {
    label: "environment-data:channel:task-changes",
    idleTtlMs: TASK_CHANGES_IDLE_TTL_MS,
    subscribe: (input: ChannelSubscribeTaskChangesInput) =>
      subscribeOrUnavailable(CHANNEL_GATEWAY_WS_METHODS.subscribeTaskChanges, input),
  });
  const taskChangesPermission = createCommandPermissions(
    runtime,
    CHANNEL_GATEWAY_WS_METHODS.subscribeTaskChanges,
  ).permissionAtom;
  const alertTaskChanges = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get) => {
      if (
        !get(taskChangesPermission(environmentId)) ||
        get(sessions.initialConfigValueAtom(environmentId))?.environment.capabilities
          .goatBotTaskChanges !== true
      )
        return null;
      return Option.getOrNull(AsyncResult.value(get(taskChanges({ environmentId, input: {} }))));
    }),
  );
  // Bumped when this client changes a task's view, or a listed row's retention ends, so every
  // reader of that environment's bot rows reads them again.
  const botThreadsRevision = Atom.family((environmentId: EnvironmentId) =>
    Atom.make(0).pipe(
      Atom.keepAlive,
      Atom.withLabel(`environment-data:channel:bot-threads-revision:${environmentId}`),
    ),
  );
  const bumpBotThreads = (
    { environmentId }: { readonly environmentId: EnvironmentId },
    registry: AtomRegistry.AtomRegistry,
  ) => Effect.sync(() => registry.update(botThreadsRevision(environmentId), (n) => n + 1));
  const snoozeExpiryRevision = Atom.family((_key: string) => Atom.make(0).pipe(Atom.keepAlive));
  const snoozeRevisionFor = (environmentId: EnvironmentId, botId: BotId | undefined) =>
    snoozeExpiryRevision(JSON.stringify([environmentId, botId ?? "main"]));
  // The thread shell's work signal, installed by `listedBotWork` when the shell is built.
  let shellWorkSignal: ((environmentId: EnvironmentId) => Atom.Atom<string>) | undefined;
  const botTaskSignal = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get) => {
      const config = get(sessions.initialConfigValueAtom(environmentId));
      const revised =
        config?.environment.capabilities.goatBotTaskSnooze === true &&
        config.environment.capabilities.goatBotTaskChanges === true &&
        get(taskChangesPermission(environmentId))
          ? Option.getOrNull(AsyncResult.value(get(taskChanges({ environmentId, input: {} }))))
          : null;
      const position =
        revised !== null && "value" in revised
          ? `${revised.subscription}:${revised.value.revision}`
          : "";
      return `${get(botThreadsRevision(environmentId))}|${position}`;
    }).pipe(Atom.withLabel(`environment-data:channel:bot-task-signal:${environmentId}`)),
  );
  const botListSignal = Atom.family((key: string) => {
    const [environmentId, botId, includeShell] = JSON.parse(key) as [
      EnvironmentId,
      BotId | null,
      boolean,
    ];
    return Atom.make(
      (get) =>
        `${get(botTaskSignal(environmentId))}|${get(snoozeRevisionFor(environmentId, botId ?? undefined))}|${
          includeShell && shellWorkSignal !== undefined ? get(shellWorkSignal(environmentId)) : ""
        }`,
    );
  });
  // The bot's rows and the thread lists that hide its work read this one query, so a row the
  // bot can no longer show stops hiding its thread on the same answer.
  const listBotThreads = createEnvironmentRpcQueryAtomFamily(runtime, {
    label: "environment-data:channel:list-bot-threads",
    tag: CHANNEL_GATEWAY_WS_METHODS.listBotThreads,
    staleTimeMs: 2_000,
    refreshTrigger: ({ environmentId, input }) =>
      botListSignal(JSON.stringify([environmentId, input.botId ?? null, true])),
  });
  const checkBotSnoozeBatch = createEnvironmentRpcQueryAtomFamily(runtime, {
    label: "environment-data:channel:check-bot-snoozes",
    tag: CHANNEL_GATEWAY_WS_METHODS.listBotThreads,
    idleTtlMs: 2_000,
    refreshTrigger: ({ environmentId, input }) =>
      botListSignal(JSON.stringify([environmentId, input.botId ?? null, false])),
  });
  type SnoozeCheckInput = {
    readonly environmentId: EnvironmentId;
    readonly input: Pick<ChannelListBotThreadsInput, "botId"> & {
      readonly checkSnoozes: ReadonlyArray<ChannelTaskId>;
    };
  };
  const checkBotSnoozeBatches = Atom.family((key: string) => {
    const { environmentId, input }: SnoozeCheckInput = JSON.parse(key);
    const batches = Arr.chunksOf(input.checkSnoozes, CHANNEL_BOT_THREADS_SNOOZE_CHECK_LIMIT).map(
      (checkSnoozes) => checkBotSnoozeBatch({ environmentId, input: { ...input, checkSnoozes } }),
    );
    return Atom.readable(
      (get) =>
        AsyncResult.map(AsyncResult.all(batches.map((batch) => get(batch))), (answers) => ({
          rows: [],
          mainMessageCount: 0,
          ...(answers.every((answer) => answer.activeSnoozes !== undefined)
            ? { activeSnoozes: answers.flatMap((answer) => answer.activeSnoozes ?? []) }
            : {}),
        })),
      (refresh) => batches.forEach(refresh),
    ).pipe(Atom.setIdleTTL("2 seconds"));
  });
  const checkBotSnoozes = (request: SnoozeCheckInput) =>
    request.input.checkSnoozes.length <= CHANNEL_BOT_THREADS_SNOOZE_CHECK_LIMIT
      ? checkBotSnoozeBatch(request)
      : checkBotSnoozeBatches(JSON.stringify(request));
  // The GOAT 2 adapter distinguishes profile changes from task traffic on the same stream.
  // Older sessions expose only the shared revision. A new subscription starts its own sequence.
  const rosterSignal = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get) => {
      const change = get(alertTaskChanges(environmentId));
      if (!change || !("value" in change)) return null;
      const event = change.value;
      const revision = "rosterRevision" in event ? event.rosterRevision : event.revision;
      return `${change.subscription}:${revision}`;
    }),
  );
  const listBots = createEnvironmentRpcQueryAtomFamily(runtime, {
    label: "environment-data:channel:list-bots",
    tag: CHANNEL_GATEWAY_WS_METHODS.listBots,
    staleTimeMs: 2_000,
    refreshTrigger: ({ environmentId, input }) =>
      input.expectedPoolOwner && input.expectedPoolOwner.nodeId !== environmentId
        ? undefined
        : rosterSignal(environmentId),
  });
  // The roster lists deleted members too; settings list only the others.
  const refreshBots = (
    { environmentId, input }: { readonly environmentId: EnvironmentId; readonly input?: unknown },
    registry: AtomRegistry.AtomRegistry,
  ) =>
    Effect.sync(() => {
      registry.refresh(listBots({ environmentId, input: {} }));
      registry.refresh(listBots({ environmentId, input: { includeDeleted: true } }));
      // A Hub bot changed through this host: the Pool roster read keyed by the owner the client saw.
      const owner = (input as { readonly expectedPoolOwner?: ChannelListBotsInput["expectedPoolOwner"] } | undefined)
        ?.expectedPoolOwner;
      if (owner) {
        const { clusterId, generation, rosterRevision, nodeId } = owner;
        const expectedPoolOwner = { clusterId, generation, rosterRevision, nodeId };
        registry.refresh(listBots({ environmentId, input: { expectedPoolOwner } }));
        registry.refresh(listBots({ environmentId, input: { includeDeleted: true, expectedPoolOwner } }));
      }
    });
  const childWorkQuery = createEnvironmentRpcQueryAtomFamily(runtime, {
    label: "environment-data:channel:list-child-work",
    tag: CHANNEL_GATEWAY_WS_METHODS.listChildWork,
    staleTimeMs: 2_000,
  });
  const childWorkFamily = Atom.family((key: string) => {
    const target = JSON.parse(key) as Parameters<typeof childWorkQuery>[0];
    return Atom.readable(
      (get) =>
        get(sessions.initialConfigValueAtom(target.environmentId))?.environment.capabilities
          .goatBotChildWork === true
          ? get(childWorkQuery(target))
          : AsyncResult.success({ groups: [] }),
      (refresh) => refresh(childWorkQuery(target)),
    );
  });
  /**
   * Whether this client holds a live session to exactly this environment: the one test that
   * lets the bot's work on another machine be opened, and so hidden from thread lists. A
   * disabled or disconnected entry has no session, and a session that reports another identity
   * does not count.
   */
  const remoteWorkOpenable = Atom.family((environmentId: EnvironmentId) =>
    Atom.make(
      (get) =>
        get(sessions.initialConfigValueAtom(environmentId))?.environment.environmentId ===
        environmentId,
    ).pipe(Atom.withLabel(`environment-data:channel:remote-work-openable:${environmentId}`)),
  );
  const connections = environmentConnectionAtoms(runtime);
  const listPermission = createCommandPermissions(
    runtime,
    CHANNEL_GATEWAY_WS_METHODS.listBotThreads,
  );
  const currentOpenableFamily = Atom.family((key: string) => {
    const [environmentId, botId] = JSON.parse(key) as [EnvironmentId, BotId];
    const input = botId === "main" ? {} : { botId };
    return Atom.make((get) => {
      const config = get(sessions.initialConfigValueAtom(environmentId));
      const connection = Option.getOrNull(AsyncResult.value(get(connections(environmentId))));
      const eligible =
        connection?.[0].phase === "connected" &&
        Option.isSome(connection[1]) &&
        config?.environment.environmentId === environmentId &&
        // Home lists a bot's work only with goatBotTaskThreads; the flags vary independently.
        config.environment.capabilities.goatBotTaskThreads === true &&
        config.environment.capabilities.goatBotTaskThreadsPaged === true &&
        config.environment.capabilities.goatBotTaskLookupSearch === true &&
        get(listPermission.permissionAtom(environmentId, input));
      // An ineligible bot reads no list: an older server's sidebar and Threads make no new reads.
      const result = eligible ? get(listBotThreads({ environmentId, input })) : null;
      const filtered = eligible ? get(retainedFor(environmentId, input)) : null;
      return selectHomeCurrentOpenableWork({
        sourceEnvironmentId: environmentId,
        botId,
        eligible,
        list:
          result === null
            ? "pending"
            : AsyncResult.isSuccess(result)
              ? "ready"
              : result._tag === "Failure"
                ? "failed"
                : "pending",
        current:
          result !== null && AsyncResult.isSuccess(result) ? (filtered ?? result.value) : null,
        isOpenable: (destination) => get(remoteWorkOpenable(destination)),
      });
    });
  });
  const homeCurrentOpenableWorkAtom = (key: readonly [EnvironmentId, BotId]) =>
    currentOpenableFamily(JSON.stringify(key));
  // A bot row's unread signal, derived once per work value so a row re-renders only when it moves.
  const currentUnreadFamily = Atom.family((key: string) =>
    Atom.make((get): number | "pending" | "unavailable" => {
      const { eligible, list, work } = get(currentOpenableFamily(key));
      if (!eligible || list === "failed") return "unavailable";
      if (list === "pending") return "pending";
      return [...work.running, ...work.waiting, ...work.finished].filter((task) => task.row.unread)
        .length;
    }).pipe(Atom.withLabel(`environment-data:channel:home-current-unread:${key}`)),
  );
  const homeCurrentUnreadAtom = (key: readonly [EnvironmentId, BotId]) =>
    currentUnreadFamily(JSON.stringify(key));
  const retained = Atom.family((key: string) => {
    const [environmentId, input] = JSON.parse(key) as [EnvironmentId, ChannelListBotThreadsInput];
    const pendingSince = new Map<string, number>();
    let failingSince: number | null = null;
    let refreshedSnoozeAt: number | undefined;
    return Atom.make((get) => {
      // @effect-diagnostics-next-line globalDate:off - Retention is wall-clock, as the bot's lists read it.
      const now = Date.now();
      let nextExpiry = Infinity;
      let nextSnooze = Infinity;
      let listReadAt: number | undefined;
      const stillPending = new Set<string>();
      let everyListRead = true;
      let filtered = null;
      {
        const result = get(listBotThreads({ environmentId, input }));
        if (!AsyncResult.isSuccess(result)) {
          everyListRead = false;
          // A failed list re-reads itself for a bounded while from the first failure in a row.
          const connection = Option.getOrNull(AsyncResult.value(get(connections(environmentId))));
          if (
            result._tag === "Failure" &&
            !result.waiting &&
            connection?.[0].phase === "connected"
          ) {
            failingSince ??= now;
            if (now - failingSince < CUTOFF_RETRY_WINDOW_MS)
              nextExpiry = Math.min(nextExpiry, now + CUTOFF_RETRY_MS);
          }
        } else {
          failingSince = null;
          const snoozeExpiry = result.value.nextSnoozeExpiry;
          if (
            !result.waiting &&
            snoozeExpiry !== undefined &&
            result.timestamp !== refreshedSnoozeAt
          ) {
            const expiry = Date.parse(snoozeExpiry);
            const readAt = result.value.readAt;
            const remaining =
              expiry - (readAt === undefined ? result.timestamp : Date.parse(readAt));
            if (remaining > 0) nextSnooze = result.timestamp + remaining + CUTOFF_MARGIN_MS;
            listReadAt = result.timestamp;
          }
          const shown = [];
          const retiredTasks = new Set<string>();
          for (const row of result.value.rows) {
            const retiresAt = botRowRetiresAt(row);
            const listedUntil = botRowListedUntil(row);
            // The server still lists a task at its cutoff, and its clock may trail ours: re-read
            // just after the cutoff, and again for a bounded while if the row is still there.
            if (listedUntil >= now)
              nextExpiry = Math.min(nextExpiry, listedUntil + CUTOFF_MARGIN_MS);
            else if (now - listedUntil < CUTOFF_RETRY_WINDOW_MS)
              nextExpiry = Math.min(nextExpiry, now + CUTOFF_RETRY_MS);
            if (now >= retiresAt) {
              if (row.kind === "task") retiredTasks.add(row.task.taskId);
              continue;
            }
            nextExpiry = Math.min(nextExpiry, retiresAt);
            shown.push(row);
          }
          for (const item of result.value.remoteWork ?? []) {
            if (item.threadId !== undefined && item.environmentId !== undefined) continue;
            if (!isChannelChildWorkActive(item.state)) continue;
            stillPending.add(item.childWorkId);
            const since = pendingSince.get(item.childWorkId) ?? now;
            pendingSince.set(item.childWorkId, since);
            if (now - since < PENDING_REMOTE_WINDOW_MS)
              nextExpiry = Math.min(nextExpiry, now + PENDING_REMOTE_RETRY_MS);
          }
          filtered = {
            ...result.value,
            rows: shown,
            remoteWork: (result.value.remoteWork ?? []).filter(
              (item) => !retiredTasks.has(item.taskId),
            ),
          };
        }
      }
      // A failed read proves nothing about a pending launch, so it keeps its window.
      for (const [key, since] of pendingSince) {
        if (stillPending.has(key)) continue;
        if (everyListRead) pendingSince.delete(key);
        else if (now - since < PENDING_REMOTE_WINDOW_MS)
          nextExpiry = Math.min(nextExpiry, now + PENDING_REMOTE_RETRY_MS);
      }
      const deadline = Math.min(nextExpiry, nextSnooze);
      if (Number.isFinite(deadline)) {
        const delay = Math.max(0, Math.min(deadline - now, MAX_TIMER_MS));
        // @effect-diagnostics-next-line globalTimers:off - One bounded timer per read, cleared on the next.
        const handle = setTimeout(() => {
          if (deadline === nextSnooze && deadline - now <= MAX_TIMER_MS) {
            refreshedSnoozeAt = listReadAt;
            get.registry.update(snoozeRevisionFor(environmentId, input.botId), (n) => n + 1);
          } else if (deadline === nextExpiry) {
            get.registry.refresh(listBotThreads({ environmentId, input }));
          }
          get.refreshSelf();
        }, delay);
        get.addFinalizer(() => clearTimeout(handle));
      }
      return filtered;
    }).pipe(Atom.withLabel(`environment-data:channel:bot-work-retained:${environmentId}`));
  });
  const retainedFor = (environmentId: EnvironmentId, input: ChannelListBotThreadsInput) =>
    retained(JSON.stringify([environmentId, input]));
  const botInputs = (get: Atom.AtomContext, environmentId: EnvironmentId) => {
    const capabilities = get(sessions.initialConfigValueAtom(environmentId))?.environment
      .capabilities;
    const inputs: ChannelListBotThreadsInput[] = [{}];
    let rosterKnown = true;
    if (capabilities?.goatBotMembers === true && capabilities.goatBotProfiles === true) {
      const bots = get(listBots({ environmentId, input: { includeDeleted: true } }));
      rosterKnown = AsyncResult.isSuccess(bots);
      for (const bot of AsyncResult.isSuccess(bots) ? bots.value.bots : []) {
        if (bot.role === "member" && bot.state !== "deleted") inputs.push({ botId: bot.botId });
      }
    }
    return { inputs, rosterKnown };
  };
  const homeCurrentOpenableWorkByEnvironment = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get) => {
      const { inputs, rosterKnown } = botInputs(get, environmentId);
      const byBot = inputs.map((input) => {
        const botId = input.botId ?? ("main" as BotId);
        const value = get(homeCurrentOpenableWorkAtom([environmentId, botId]));
        return { botId, eligible: value.eligible, list: value.list };
      });
      return {
        rosterKnown,
        byBot,
        links: inputs.flatMap(
          (input) =>
            get(homeCurrentOpenableWorkAtom([environmentId, input.botId ?? ("main" as BotId)]))
              .links,
        ),
      };
    }).pipe(
      Atom.withLabel(`environment-data:channel:home-openable-by-environment:${environmentId}`),
    ),
  );
  const listedBotWork = (source: {
    readonly environmentIdsAtom: Atom.Atom<ReadonlyArray<EnvironmentId>>;
    readonly signal: (environmentId: EnvironmentId) => Atom.Atom<string>;
  }) => {
    shellWorkSignal = source.signal;
    return Atom.make((get) =>
      get(source.environmentIdsAtom).flatMap((environmentId) => {
        if (
          get(sessions.initialConfigValueAtom(environmentId))?.environment.capabilities
            .goatBotTaskThreads !== true
        )
          return NO_WORK;
        return botInputs(get, environmentId).inputs.flatMap((input) => {
          const value = get(retainedFor(environmentId, input));
          return value === null ? [] : goatBotListedWork(value.rows);
        });
      }),
    ).pipe(Atom.withLabel("environment-data:channel:goat-bot-listed-work"));
  };
  return {
    ensureBot: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:ensure-bot",
      tag: CHANNEL_GATEWAY_WS_METHODS.ensureBot,
    }),
    listBots,
    readBotRoster: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:read-bot-roster",
      tag: CHANNEL_GATEWAY_WS_METHODS.listBots,
    }),
    listedBotWork,
    homeCurrentOpenableWorkAtom,
    homeCurrentUnreadAtom,
    homeCurrentOpenableWorkByEnvironment,
    remoteWorkOpenable,
    /** Edits a bot's name, avatar or purpose; the roster and settings re-read the list after. */
    updateBot: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:update-bot",
      tag: CHANNEL_GATEWAY_WS_METHODS.updateBot,
      onSuccess: refreshBots,
    }),
    /** A member bot with its own conversation; a retry with the same clientRequestId returns it. */
    createBot: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:create-bot",
      tag: CHANNEL_GATEWAY_WS_METHODS.createBot,
      execute: Effect.fn("ChannelEnvironment.createBot")(function* (input, _, environmentId) {
        const session = yield* currentSession();
        if (input.templateId !== undefined) {
          const unavailable = new EnvironmentRpcUnavailableError({
            environmentId,
            message: "This computer does not support bot templates.",
          });
          const config = yield* session.initialConfig.pipe(Effect.mapError(() => unavailable));
          if (config.environment.capabilities.goatBotTemplates !== true) return yield* unavailable;
        }
        return yield* requestInSession(session, CHANNEL_GATEWAY_WS_METHODS.createBot, input);
      }),
      onSuccess: refreshBots,
    }),
    exportBotPackage: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:export-bot-package",
      tag: CHANNEL_GATEWAY_WS_METHODS.exportBotPackage,
    }),
    reviewBotPackage: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:review-bot-package",
      tag: CHANNEL_GATEWAY_WS_METHODS.reviewBotPackage,
    }),
    importBotPackage: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:import-bot-package",
      tag: CHANNEL_GATEWAY_WS_METHODS.importBotPackage,
      onSuccess: refreshBots,
    }),
    resolveBotProposal: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:resolve-bot-proposal",
      tag: CHANNEL_GATEWAY_WS_METHODS.resolveBotProposal,
      onSuccess: refreshBots,
    }),
    setBotHidden: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:set-bot-hidden",
      tag: CHANNEL_GATEWAY_WS_METHODS.setBotHidden,
      onSuccess: refreshBots,
    }),
    /** Refused with bot_busy while the bot has open work. */
    deleteBot: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:delete-bot",
      tag: CHANNEL_GATEWAY_WS_METHODS.deleteBot,
      onSuccess: refreshBots,
    }),
    restoreBot: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:restore-bot",
      tag: CHANNEL_GATEWAY_WS_METHODS.restoreBot,
      onSuccess: refreshBots,
    }),
    botChatTab: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:bot-chat-tab",
      tag: CHANNEL_GATEWAY_WS_METHODS.botChatTab,
      onSuccess: refreshBots,
    }),
    /** One bot's waiting count; member rows read it, main keeps its own observer. */
    botStatus: createEnvironmentRpcQueryAtomFamily(runtime, {
      label: "environment-data:channel:bot-status",
      tag: CHANNEL_GATEWAY_WS_METHODS.getBotStatus,
      staleTimeMs: 2_000,
    }),
    listBotThreads,
    checkBotSnoozes,
    followThread: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:followThread",
      tag: CHANNEL_GATEWAY_WS_METHODS.followThread,
      onSuccess: bumpBotThreads,
    }),
    stopFollowingThread: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:stopFollowingThread",
      tag: CHANNEL_GATEWAY_WS_METHODS.stopFollowingThread,
      onSuccess: bumpBotThreads,
    }),
    listFollowedThreads: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:listFollowedThreads",
      tag: CHANNEL_GATEWAY_WS_METHODS.listFollowedThreads,
    }),
    getBotTask: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:get-bot-task",
      tag: CHANNEL_GATEWAY_WS_METHODS.getBotTask,
    }),
    searchBotTasks: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:search-bot-tasks",
      tag: CHANNEL_GATEWAY_WS_METHODS.searchBotTasks,
    }),
    /** One page of a bot's task history, read on request rather than kept live. */
    listBotThreadsPage: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:list-bot-threads-page",
      tag: CHANNEL_GATEWAY_WS_METHODS.listBotThreads,
    }),
    listBotAttention: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:list-bot-attention",
      tag: CHANNEL_GATEWAY_WS_METHODS.listBotAttention,
    }),
    readAttentionTask: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:read-attention-task",
      tag: CHANNEL_GATEWAY_WS_METHODS.getTask,
    }),
    listOpenAsks: createEnvironmentRpcQueryAtomFamily(runtime, {
      label: "environment-data:channel:list-open-asks",
      tag: CHANNEL_GATEWAY_WS_METHODS.listOpenAsks,
      staleTimeMs: 2_000,
    }),
    /** Whether this client may read open asks; without it the strip shows nothing. */
    listOpenAsksPermission: createCommandPermissions(
      runtime,
      CHANNEL_GATEWAY_WS_METHODS.listOpenAsks,
    ).permissionAtom,
    /**
     * "Read again" for the owner's channel tasks, one stream per environment however many views
     * use it. It closes soon after the last one unmounts: the server allows few per connection.
     * A session without the stream says so, and the next session asks again.
     */
    taskChanges,
    taskChangesPermission,
    listBotNotes: createEnvironmentRpcQueryAtomFamily(runtime, {
      label: "environment-data:channel:list-bot-notes",
      tag: CHANNEL_GATEWAY_WS_METHODS.listBotNotes,
      staleTimeMs: 2_000,
    }),
    listBotArtifacts: createEnvironmentRpcQueryAtomFamily(runtime, {
      label: "environment-data:channel:list-bot-artifacts",
      tag: CHANNEL_GATEWAY_WS_METHODS.listBotArtifacts,
      staleTimeMs: 2_000,
    }),
    /** One chunk of a Library file; callers read a file one chunk at a time. */
    readBotArtifact: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:read-bot-artifact",
      tag: CHANNEL_GATEWAY_WS_METHODS.readBotArtifact,
    }),
    listChildWork: (target: Parameters<typeof childWorkQuery>[0]) =>
      childWorkFamily(JSON.stringify(target)),
    updateTaskView: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:update-task-view",
      tag: CHANNEL_GATEWAY_WS_METHODS.updateTaskView,
      onSuccess: bumpBotThreads,
    }),
    /** A person runs failed or stopped work again; a resent clientRequestId returns the first result. */
    snoozeBotTask: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:snooze-bot-task",
      tag: CHANNEL_GATEWAY_WS_METHODS.snoozeBotTask,
      onSuccess: bumpBotThreads,
    }),
    unsnoozeBotTask: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:unsnooze-bot-task",
      tag: CHANNEL_GATEWAY_WS_METHODS.unsnoozeBotTask,
      onSuccess: bumpBotThreads,
    }),
    retryTask: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:retry-task",
      tag: CHANNEL_GATEWAY_WS_METHODS.retryTask,
    }),
    ingest: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:ingest",
      tag: CHANNEL_GATEWAY_WS_METHODS.ingest,
    }),
    getTask: createEnvironmentRpcQueryAtomFamily(runtime, {
      label: "environment-data:channel:get-task",
      tag: CHANNEL_GATEWAY_WS_METHODS.getTask,
      staleTimeMs: 0,
      idleTtlMs: 0,
      refreshTrigger: ({ environmentId }) => alertTaskChanges(environmentId),
    }),
    listTasks: createEnvironmentRpcQueryAtomFamily(runtime, {
      label: "environment-data:channel:list-tasks",
      tag: CHANNEL_GATEWAY_WS_METHODS.listTasks,
      staleTimeMs: 2_000,
    }),
    getInput: createEnvironmentRpcQueryAtomFamily(runtime, {
      label: "environment-data:channel:get-input",
      tag: CHANNEL_GATEWAY_WS_METHODS.getInput,
      staleTimeMs: 1_000,
    }),
    createIdentityLink: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:create-identity-link",
      tag: CHANNEL_GATEWAY_WS_METHODS.createIdentityLink,
    }),
    unlinkIdentity: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:channel:unlink-identity",
      tag: CHANNEL_GATEWAY_WS_METHODS.unlinkIdentity,
    }),
    slackSettings: createEnvironmentRpcQueryAtomFamily(runtime, {
      label: "environment-data:slack-channel:get-settings",
      tag: SLACK_CHANNEL_WS_METHODS.getSettings,
      staleTimeMs: 5_000,
    }),
    slackConfigure: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:slack-channel:configure",
      tag: SLACK_CHANNEL_WS_METHODS.configure,
    }),
    slackDisconnect: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:slack-channel:disconnect",
      tag: SLACK_CHANNEL_WS_METHODS.disconnect,
    }),
    slackStatus: createEnvironmentRpcSubscriptionAtomFamily(runtime, {
      label: "environment-data:slack-channel:status",
      tag: SLACK_CHANNEL_WS_METHODS.subscribeStatus,
    }),
  };
}

/**
 * The channel input for a message typed into the GOAT bot. `clientMessageId` is the client's own
 * id for the message; resending it after a dropped connection returns the stored receipt
 * instead of a second message.
 */
export function goatBotIngestInput(input: {
  readonly bot: Pick<ChannelBotRef, "environmentId" | "threadId">;
  readonly text: string;
  /** Uploads this server already holds; the gateway refuses any other file. */
  readonly attachments?: ReadonlyArray<ChatAttachment>;
  readonly clientMessageId: string;
  readonly receivedAt: string;
  readonly taskId?: ChannelTaskId;
  /** With taskId: the card's question this answers, sent as an answer the server checks. */
  readonly questionId?: ChannelQuestionId;
  /** The bot this message is addressed to when it is not the chat's own bot (composer `@` target). */
  readonly targetBotId?: BotId;
}): ChannelIngestInput {
  return {
    kind: "goat",
    connectionId: "goat",
    conversationKey: input.bot.threadId,
    externalMessageId: input.clientMessageId,
    idempotencyKey: input.clientMessageId,
    actor: {},
    replyAddress: {
      kind: "goat",
      environmentId: input.bot.environmentId,
      threadId: input.bot.threadId,
    },
    text: input.text,
    attachments: input.attachments ?? [],
    receivedAt: input.receivedAt,
    ...(input.taskId === undefined
      ? { intent: "message" as const }
      : input.questionId === undefined
        ? { intent: "message" as const, taskId: input.taskId }
        : { intent: "answer" as const, taskId: input.taskId, questionId: input.questionId }),
    ...(input.targetBotId === undefined ? {} : { targetBotId: input.targetBotId }),
  };
}

/** A bot's editable profile fields, as a person sees them in a form. */
export interface BotProfileValues {
  readonly defaultWorkMachineId?: string | null;
  readonly name: string;
  readonly avatar: string | null;
  readonly purpose: string;
  readonly instructions?: string;
  readonly runtimeMode?: import("@goat2/contracts").RuntimeMode;
  readonly finalConfirm?: boolean;
  /** A member's accent; null is the theme's neutral. Absent where the server cannot store one. */
  readonly color?: string | null;
  /** Optional host-stored custom avatar image path. */
  readonly avatarImageUrl?: string | null;
  readonly avatarCrop?: "circle" | "rounded" | "square" | null;
}

/**
 * What to send for a bot's profile: every field when creating, else only what changed, trimmed as
 * stored. A color goes only where the form offers one: a chosen one on create, a change on edit.
 */
export function botProfileChanges(
  mode: "edit" | "create",
  initial: BotProfileValues,
  draft: {
    readonly defaultWorkMachineId?: string | null;
    readonly name: string;
    readonly avatar: string;
    readonly purpose: string;
    readonly instructions?: string;
    readonly color?: string | null;
    readonly avatarImageUrl?: string | null;
    readonly avatarCrop?: "circle" | "rounded" | "square" | null;
  },
): Partial<BotProfileValues> {
  const next = {
    name: draft.name.trim(),
    avatar: draft.avatar.trim() === "" ? null : draft.avatar.trim(),
    purpose: draft.purpose.trim(),
  };
  const color = draft.color;
  if (mode === "create") {
    return {
      ...next,
      ...(color == null ? {} : { color }),
      ...(draft.avatarImageUrl ? { avatarImageUrl: draft.avatarImageUrl } : {}),
      ...(draft.avatarImageUrl && draft.avatarCrop ? { avatarCrop: draft.avatarCrop } : {}),
    };
  }
  const initialImg = initial.avatarImageUrl ?? null;
  const draftImg = draft.avatarImageUrl === undefined ? initialImg : (draft.avatarImageUrl ?? null);
  const initialCrop = initial.avatarCrop ?? null;
  const draftCrop = draft.avatarCrop === undefined ? initialCrop : (draft.avatarCrop ?? null);
  return {
    ...(next.name === initial.name ? {} : { name: next.name }),
    ...(next.avatar === initial.avatar ? {} : { avatar: next.avatar }),
    ...(next.purpose === initial.purpose ? {} : { purpose: next.purpose }),
    ...(draft.defaultWorkMachineId === undefined || draft.defaultWorkMachineId === (initial.defaultWorkMachineId ?? null)
      ? {}
      : { defaultWorkMachineId: draft.defaultWorkMachineId }),
    ...(draft.instructions === undefined || draft.instructions === (initial.instructions ?? "")
      ? {}
      : { instructions: draft.instructions }),
    ...(color === undefined || sameBotColor(color, initial.color) ? {} : { color }),
    ...(draftImg === initialImg ? {} : { avatarImageUrl: draftImg }),
    ...(draftCrop === initialCrop ? {} : { avatarCrop: draftCrop }),
  };
}

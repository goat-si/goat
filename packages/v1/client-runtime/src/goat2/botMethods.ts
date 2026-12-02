import {
  BotProfile,
  CHANNEL_GATEWAY_WS_METHODS,
  ChannelBotResult,
  ChannelGatewayError,
  ChannelListBotNotesResult,
  EnvironmentId,
  MAIN_BOT_ID,
  ProjectId,
  ThreadId,
  type BotProfile as V1BotProfile,
  type ChannelBotRef,
  type ChannelCreateBotInput,
  type ChannelEnsureBotInput,
  type ChannelGetBotStatusInput,
  type ChannelGetBotStatusResult,
  type ChannelListBotNotesInput,
  type ChannelListBotsInput,
  type ChannelListBotsResult,
  type ChannelTaskChangesEvent,
  type ChannelUpdateBotInput,
  type ChannelUpdateBotResult,
} from "@goat/contracts";
import type {
  BotFace,
  BotProfile as Goat2BotProfile,
  ChannelBotNote as Goat2ChannelBotNote,
  ModelSelection as Goat2ModelSelection,
} from "@goat2/contracts-rs";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { getGoat2ThreadOpenAsks, type Goat2Wire } from "./threadRegistry.ts";
import {
  Goat2CommandError,
  Goat2ResultUnknownError,
  Goat2WireClosedError,
  Goat2WireError,
} from "./wire.ts";

const DEFAULT_FACE_COLOR = "#64748B";
const HEX_COLOR_RE = /^#[0-9A-Fa-f]{6}$/;
const EPOCH_ISO = "1970-01-01T00:00:00.000Z";

interface BotStoreState {
  readonly bots: Map<string, Goat2BotProfile>;
  revision: number;
  readonly listeners: Set<(revision: number) => void>;
}

const wireBotStores = new WeakMap<Goat2Wire, BotStoreState>();

function botStoreFor(wire: Goat2Wire): BotStoreState {
  let store = wireBotStores.get(wire);
  if (store === undefined) {
    store = { bots: new Map(), revision: 0, listeners: new Set() };
    wireBotStores.set(wire, store);
  }
  return store;
}

function notifyBotListeners(store: BotStoreState): void {
  store.revision += 1;
  const rev = store.revision;
  for (const listener of [...store.listeners]) {
    listener(rev);
  }
}

export function applyGoat2BotChanged(wire: Goat2Wire, bot: Goat2BotProfile): void {
  const store = botStoreFor(wire);
  store.bots.set(bot.botId, bot);
  notifyBotListeners(store);
}

export function applyGoat2BotRemoved(wire: Goat2Wire, botId: string): void {
  const store = botStoreFor(wire);
  if (!store.bots.delete(botId)) return;
  notifyBotListeners(store);
}

export function clearGoat2Bots(wire: Goat2Wire): void {
  const store = botStoreFor(wire);
  if (store.bots.size === 0) return;
  store.bots.clear();
  notifyBotListeners(store);
}

export function notifyGoat2BotTaskChange(wire: Goat2Wire): void {
  const store = wireBotStores.get(wire);
  if (store === undefined || store.listeners.size === 0) return;
  notifyBotListeners(store);
}

export function getGoat2CachedBots(wire: Goat2Wire): ReadonlyArray<Goat2BotProfile> {
  const store = wireBotStores.get(wire);
  return store ? [...store.bots.values()] : [];
}

function mapBotError(error: unknown): ChannelGatewayError {
  if (error instanceof ChannelGatewayError) return error;
  if (error instanceof Goat2CommandError) {
    if (error.code === "not_found") return new ChannelGatewayError({ reason: "not_found" });
    if (error.code === "invalid_request") return new ChannelGatewayError({ reason: "invalid_input" });
    if (error.code === "permission_denied") return new ChannelGatewayError({ reason: "forbidden" });
    if (error.code === "conflict") return new ChannelGatewayError({ reason: "idempotency_conflict" });
    if (error.reason === "bot_limit") return new ChannelGatewayError({ reason: "bot_limit" });
    if (error.reason === "bot_busy") return new ChannelGatewayError({ reason: "bot_busy" });
    return new ChannelGatewayError({ reason: "delivery_failed" });
  }
  if (error instanceof Goat2ResultUnknownError) {
    return new ChannelGatewayError({ reason: "delivery_failed", deliveryOutcome: "unknown" });
  }
  if (error instanceof Goat2WireClosedError || error instanceof Goat2WireError) {
    return new ChannelGatewayError({ reason: "adapter_unavailable" });
  }
  return new ChannelGatewayError({ reason: "delivery_failed" });
}

function toGoat2Face(input: {
  readonly avatar?: string | null | undefined;
  readonly color?: string | null | undefined;
  readonly existing?: BotFace | undefined;
}): BotFace {
  const shape =
    typeof input.avatar === "string" && input.avatar.trim().length > 0
      ? input.avatar.trim()
      : input.existing?.shape ?? "circle";
  const color =
    typeof input.color === "string" && HEX_COLOR_RE.test(input.color)
      ? input.color
      : input.existing?.color ?? DEFAULT_FACE_COLOR;
  return {
    shape,
    color,
    goat: input.existing?.goat ?? false,
  };
}

function toGoat2ModelSelection(selection: NonNullable<V1BotProfile["defaultModelSelection"]>): Goat2ModelSelection {
  return {
    instanceId: selection.instanceId,
    model: selection.model,
    ...(selection.options !== undefined
      ? { options: selection.options.map((opt) => ({ id: opt.id, value: opt.value })) }
      : {}),
  };
}

export function toV1BotProfile(bot: Goat2BotProfile, environmentId: string): V1BotProfile {
  const now = new Date().toISOString();
  const avatar = bot.face.shape.trim().length > 0 && !bot.face.goat ? bot.face.shape.slice(0, 16) : null;
  const color = bot.role === "member" && HEX_COLOR_RE.test(bot.face.color) ? bot.face.color : undefined;
  return Schema.decodeUnknownSync(BotProfile)({
    botId: bot.botId,
    role: bot.role === "main" ? "main" : "member",
    name: bot.name.trim().slice(0, 64) || "Bot",
    avatar,
    purpose: bot.purpose.slice(0, 4000),
    ...(bot.instructions !== undefined ? { instructions: bot.instructions } : {}),
    defaultModelSelection: {
      instanceId: bot.defaultModelSelection.instanceId,
      model: bot.defaultModelSelection.model,
      ...(bot.defaultModelSelection.options !== undefined
        ? { options: bot.defaultModelSelection.options }
        : {}),
    },
    defaultProjectId: null,
    environmentId,
    sessionThreadId: bot.sessionThreadId,
    createdAt: EPOCH_ISO,
    updatedAt: now,
    ...(color !== undefined ? { color } : {}),
  });
}

function sortBotsMainFirst(bots: ReadonlyArray<V1BotProfile>): Array<V1BotProfile> {
  return [...bots].sort((left, right) => {
    if (left.role === "main" && right.role !== "main") return -1;
    if (right.role === "main" && left.role !== "main") return 1;
    return left.name.localeCompare(right.name);
  });
}

export function listGoat2Bots(
  wire: Goat2Wire,
  _input: ChannelListBotsInput,
): Effect.Effect<ChannelListBotsResult, ChannelGatewayError> {
  return wire.hello.pipe(
    Effect.map((hello): ChannelListBotsResult => {
      const store = botStoreFor(wire);
      const projected: Array<V1BotProfile> = [];
      for (const bot of store.bots.values()) {
        try {
          projected.push(toV1BotProfile(bot, hello.environmentId));
        } catch {
          // Ignore malformed bot profile rather than failing the roster read.
        }
      }
      return { bots: sortBotsMainFirst(projected) };
    }),
    Effect.mapError(mapBotError),
  );
}

export function createGoat2Bot(
  wire: Goat2Wire,
  input: ChannelCreateBotInput,
): Effect.Effect<ChannelBotResult, ChannelGatewayError> {
  if (!input.defaultModelSelection) {
    return Effect.fail(new ChannelGatewayError({ reason: "invalid_input" }));
  }
  const selection = toGoat2ModelSelection(input.defaultModelSelection);
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const value = yield* wire.command(
      {
        type: "create_bot",
        name: input.name,
        purpose: input.purpose,
        face: toGoat2Face({ avatar: input.avatar, color: input.color }),
        modelSelection: selection,
      },
      { clientRequestId: input.clientRequestId },
    );
    const bot = value?.bot;
    if (!bot) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "delivery_failed" }));
    }
    applyGoat2BotChanged(wire, bot);
    return Schema.decodeUnknownSync(ChannelBotResult)({
      bot: toV1BotProfile(bot, hello.environmentId),
    });
  }).pipe(Effect.mapError(mapBotError));
}

export function updateGoat2Bot(
  wire: Goat2Wire,
  input: ChannelUpdateBotInput,
): Effect.Effect<ChannelUpdateBotResult, ChannelGatewayError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const existing = botStoreFor(wire).bots.get(input.botId);
    const face =
      input.avatar !== undefined || input.color !== undefined
        ? toGoat2Face({ avatar: input.avatar, color: input.color, existing: existing?.face })
        : undefined;
    if (input.defaultModelSelection === null) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "invalid_input" }));
    }
    const defaultModelSelection =
      input.defaultModelSelection !== undefined
        ? toGoat2ModelSelection(input.defaultModelSelection)
        : undefined;
    const value = yield* wire.command({
      type: "update_bot",
      botId: input.botId,
      ...(input.name !== undefined ? { name: input.name } : {}),
      ...(input.purpose !== undefined ? { purpose: input.purpose } : {}),
      ...(face !== undefined ? { face } : {}),
      ...(defaultModelSelection !== undefined ? { defaultModelSelection } : {}),
      ...(input.instructions !== undefined ? { instructions: input.instructions } : {}),
    });
    const bot = value?.bot;
    if (!bot) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "not_found" }));
    }
    applyGoat2BotChanged(wire, bot);
    return { bot: toV1BotProfile(bot, hello.environmentId) };
  }).pipe(Effect.mapError(mapBotError));
}

function mapBotNote(note: Goat2ChannelBotNote) {
  return {
    index: note.index,
    date: note.date,
    text: note.text,
    ...(note.replaces !== undefined ? { replaces: note.replaces } : {}),
    ...(note.replacedBy !== undefined ? { replacedBy: note.replacedBy } : {}),
  };
}

export function listGoat2BotNotes(
  wire: Goat2Wire,
  input: ChannelListBotNotesInput,
): Effect.Effect<ChannelListBotNotesResult, ChannelGatewayError> {
  const botId = input.botId ?? MAIN_BOT_ID;
  return wire.command({ type: "list_bot_notes", botId }).pipe(
    Effect.flatMap((value) => {
      const notes = value?.notes;
      if (!notes) {
        return Effect.succeed<ChannelListBotNotesResult>({
          revision: null,
          notes: [],
          truncated: false,
        });
      }
      return Effect.sync(() =>
        Schema.decodeUnknownSync(ChannelListBotNotesResult)({
          revision: notes.revision,
          notes: notes.notes.map(mapBotNote),
          truncated: notes.truncated,
        }),
      );
    }),
    Effect.mapError(mapBotError),
  );
}

export function writeGoat2BotNotes(
  wire: Goat2Wire,
  input: { readonly botId: string; readonly text: string; readonly expectedRevision?: string },
): Effect.Effect<ChannelListBotNotesResult, ChannelGatewayError> {
  return wire
    .command({
      type: "write_bot_notes",
      botId: input.botId,
      text: input.text,
      ...(input.expectedRevision !== undefined ? { expectedRevision: input.expectedRevision } : {}),
    })
    .pipe(
      Effect.map((value): ChannelListBotNotesResult => {
        const notes = value?.notes;
        if (!notes) return { revision: null, notes: [], truncated: false };
        return Schema.decodeUnknownSync(ChannelListBotNotesResult)({
          revision: notes.revision,
          notes: notes.notes.map(mapBotNote),
          truncated: notes.truncated,
        });
      }),
      Effect.mapError(mapBotError),
    );
}

function findTargetBot(wire: Goat2Wire, botId?: string): Goat2BotProfile | undefined {
  const store = wireBotStores.get(wire);
  if (!store) return undefined;
  if (botId !== undefined) return store.bots.get(botId);
  const main = store.bots.get(MAIN_BOT_ID);
  if (main) return main;
  for (const bot of store.bots.values()) {
    if (bot.role === "main") return bot;
  }
  return store.bots.values().next().value;
}

function botRefFor(bot: Goat2BotProfile, environmentId: string): ChannelBotRef {
  return {
    environmentId: EnvironmentId.make(environmentId),
    projectId: ProjectId.make("goat2-folder:"),
    threadId: ThreadId.make(bot.sessionThreadId),
  };
}

export function ensureGoat2Bot(
  wire: Goat2Wire,
  _input: ChannelEnsureBotInput,
): Effect.Effect<ChannelBotRef, ChannelGatewayError> {
  return wire.hello.pipe(
    Effect.flatMap((hello) => {
      const bot = findTargetBot(wire);
      if (!bot) return Effect.fail(new ChannelGatewayError({ reason: "not_found" }));
      return Effect.succeed(botRefFor(bot, hello.environmentId));
    }),
    Effect.mapError(mapBotError),
  );
}

export function getGoat2BotStatus(
  wire: Goat2Wire,
  input: ChannelGetBotStatusInput,
): Effect.Effect<ChannelGetBotStatusResult, ChannelGatewayError> {
  return wire.hello.pipe(
    Effect.map((hello): ChannelGetBotStatusResult => {
      const bot = findTargetBot(wire, input.botId);
      if (!bot) return { bot: null, waitingCount: 0 };
      return {
        bot: botRefFor(bot, hello.environmentId),
        waitingCount: getGoat2ThreadOpenAsks(wire, bot.sessionThreadId),
      };
    }),
    Effect.mapError(mapBotError),
  );
}

export function subscribeGoat2BotTaskChanges(
  wire: Goat2Wire,
): Stream.Stream<ChannelTaskChangesEvent, ChannelGatewayError> {
  return Stream.callback<ChannelTaskChangesEvent, ChannelGatewayError>(
    (queue) =>
      Effect.gen(function* () {
        yield* wire.hello.pipe(Effect.mapError(mapBotError));
        const store = botStoreFor(wire);
        Queue.offerUnsafe(queue, { revision: store.revision });
        const listener = (revision: number) => {
          Queue.offerUnsafe(queue, { revision });
        };
        yield* Effect.acquireRelease(
          Effect.sync(() => {
            store.listeners.add(listener);
            return () => {
              store.listeners.delete(listener);
            };
          }),
          (release) => Effect.sync(release),
        );
        yield* Effect.forkScoped(
          wire.closed.pipe(
            Effect.catch((error) =>
              Effect.sync(() => {
                store.listeners.delete(listener);
                Queue.failCauseUnsafe(queue, Cause.fail(mapBotError(error)));
              }),
            ),
          ),
        );
      }),
    { bufferSize: Infinity },
  );
}

export const registerGoat2BotMethods = () => ({
  [CHANNEL_GATEWAY_WS_METHODS.listBots]: (wire: Goat2Wire, input: unknown) =>
    listGoat2Bots(wire, (input ?? {}) as ChannelListBotsInput),
  [CHANNEL_GATEWAY_WS_METHODS.createBot]: (wire: Goat2Wire, input: unknown) =>
    createGoat2Bot(wire, input as ChannelCreateBotInput),
  [CHANNEL_GATEWAY_WS_METHODS.updateBot]: (wire: Goat2Wire, input: unknown) =>
    updateGoat2Bot(wire, input as ChannelUpdateBotInput),
  [CHANNEL_GATEWAY_WS_METHODS.listBotNotes]: (wire: Goat2Wire, input: unknown) =>
    listGoat2BotNotes(wire, (input ?? {}) as ChannelListBotNotesInput),
  [CHANNEL_GATEWAY_WS_METHODS.ensureBot]: (wire: Goat2Wire, input: unknown) =>
    ensureGoat2Bot(wire, (input ?? {}) as ChannelEnsureBotInput),
  [CHANNEL_GATEWAY_WS_METHODS.getBotStatus]: (wire: Goat2Wire, input: unknown) =>
    getGoat2BotStatus(wire, (input ?? {}) as ChannelGetBotStatusInput),
  [CHANNEL_GATEWAY_WS_METHODS.subscribeTaskChanges]: (wire: Goat2Wire) =>
    subscribeGoat2BotTaskChanges(wire),
});

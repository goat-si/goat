import {
  AuthOrchestrationReadScope,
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
  type ChannelDeleteBotInput,
  type ChannelEnsureBotInput,
  type ChannelGetBotStatusInput,
  type ChannelGetBotStatusResult,
  type ChannelListBotNotesInput,
  type ChannelListBotsInput,
  type ChannelListBotsResult,
  type ChannelRestoreBotInput,
  type ChannelBotChatTabInput,
  type ChannelBotChatTabResult,
  type ChannelTaskChangesEvent,
  type ChannelUpdateBotInput,
  type ChannelUpdateBotResult,
} from "@goat2/contracts";
import type {
  BotFace,
  HostFrame,
  PoolOwner,
  BotProfile as Goat2BotProfile,
  ChannelBotNote as Goat2ChannelBotNote,
  ModelSelection as Goat2ModelSelection,
} from "@goat2/contracts-rs";
import * as Cause from "effect/Cause";
import * as Clock from "effect/Clock";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { readyPoolOwner } from "@goat2/client";
import { valuesEqual } from "./shellLive.ts";
import { encodeRemoteMachineThreadId, REMOTE_MACHINE_ID_PREFIX } from "./remoteThreadIdentity.ts";
import {
  getGoat2ThreadOpenAsks,
  getGoat2ThreadProjectId,
  recordGoat2ThreadCardMeta,
  type Goat2Wire,
} from "./threadRegistry.ts";
import {
  CardsBotAnswer,
  Goat2CommandError,
  Goat2ResultUnknownError,
  Goat2SubscriptionError,
  Goat2WireClosedError,
  Goat2WireError,
} from "./wire.ts";

export class BotRosterError extends ChannelGatewayError {
  readonly rosterProblem: "timeout" | "syncing" | "unreachable" | "unavailable";
  constructor(rosterProblem: "timeout" | "syncing" | "unreachable" | "unavailable") {
    super({ reason: rosterProblem === "unreachable" ? "adapter_unavailable" : "delivery_failed" });
    this.rosterProblem = rosterProblem;
  }
  override get message(): string {
    switch (this.rosterProblem) {
      case "timeout": return "The bot roster did not answer in time.";
      case "syncing": return "The bot roster is still syncing.";
      case "unreachable": return "Could not reach the bot roster.";
      case "unavailable": return "Could not load the bot roster.";
    }
  }
}

const DEFAULT_FACE_COLOR = "#64748B";
const HEX_COLOR_RE = /^#[0-9A-Fa-f]{6}$/;
const EPOCH_ISO = "1970-01-01T00:00:00.000Z";
const DEFAULT_BOTS_SNAPSHOT_WAIT_MS = 3_000;
// The roster screen's own list read (channel listBots). A cold card catch-up over a relayed link
// (Pen on cellular) can take longer than three seconds, so a platform with slow links sets a longer
// budget once at startup. Commands, sends and owner checks keep DEFAULT_BOTS_SNAPSHOT_WAIT_MS.
let botRosterListWaitMs = DEFAULT_BOTS_SNAPSHOT_WAIT_MS;

/** The budget of one bot roster read through the listBots method; three seconds unless a platform set one. */
export function goat2BotRosterListWaitMs(): number {
  return botRosterListWaitMs;
}

/** Sets the listBots read budget for every later read; an invalid value restores the default. */
export function setGoat2BotRosterListWaitMs(ms: number): void {
  botRosterListWaitMs = Number.isFinite(ms) && ms > 0 ? ms : DEFAULT_BOTS_SNAPSHOT_WAIT_MS;
}
// Up to 1,024 profiles plus their work frames and a bounded window of resumed card deltas.
const MAX_REFRESH_FRAMES = 4096;

type ExpectedPoolOwner = NonNullable<ChannelListBotsInput["expectedPoolOwner"]>;
export const sameOwner = (a: ExpectedPoolOwner | undefined, b: ExpectedPoolOwner | undefined) =>
  a === b || (!!a && !!b && a.clusterId === b.clusterId && a.nodeId === b.nodeId &&
    a.generation === b.generation && a.rosterRevision === b.rosterRevision);

const localThread = (id: string) =>
  typeof id === "string" && id.length > 0 && id.trim() === id && !id.startsWith(REMOTE_MACHINE_ID_PREFIX);

interface RosterRetry {
  readonly writeRevision: number;
  readonly invalidated: Deferred.Deferred<void>;
  request?: Fiber.Fiber<void, ChannelGatewayError>;
  readers: number;
  // Begun by a first list on an empty resumed catch-up: it resumes from the applied cards cursor,
  // before the shell synchronizes. A retry armed by an expired read needs the whole live shell.
  readonly early: boolean;
}

const denied = (code: string) => code === "not_authorized" || code === "permission_denied";

// Status belongs to the wire. A list must be proven by a single cards answer.
class HubRoster {
  private owner: PoolOwner | undefined;
  private lastReady: PoolOwner | undefined;
  private pooled = false;
  private legacy = false;
  private ids: string[] = [];
  private readonly shells = new Set<CardsBotAnswer>();
  private readonly received = new WeakSet<Goat2BotProfile>();
  current: CardsBotAnswer | undefined;
  bootstrap: {
    answer: CardsBotAnswer;
    done: Deferred.Deferred<void>;
    claimed: Deferred.Deferred<void>;
  } | undefined;
  epoch = 0;
  readonly waiters = new Set<() => void>();
  private retry: RosterRetry | undefined;
  readonly refusal = Deferred.makeUnsafe<void>();
  refreshed = false;

  get refused() {
    return Deferred.isDoneUnsafe(this.refusal);
  }

  observeRefusal(frame: HostFrame | null) {
    if (frame?.type !== "error" || !denied(frame.code)) return;
    Deferred.doneUnsafe(this.refusal, Effect.void);
    this.invalidatePreview();
    this.invalidateRetry();
    for (const wake of this.waiters) wake();
  }

  invalidateRetry() {
    const retry = this.retry;
    this.retry = undefined;
    if (retry) Deferred.doneUnsafe(retry.invalidated, Effect.void);
  }

  // A caller without an arm reason can only join or validate an existing attempt.
  retryFor(wire: Goat2Wire, expected: ExpectedPoolOwner, arm?: "empty-resume" | "after-timeout") {
    if (!arm && !this.retry) return;
    const early = arm === "empty-resume";
    const writeRevision = wire.botWriteRevision;
    if (this.retry && this.retry.writeRevision !== writeRevision) this.invalidateRetry();
    if (writeRevision === null || !this.settledShell(expected, this.retry?.early ?? early)) return;
    if (arm) this.retry ??= { writeRevision, invalidated: Deferred.makeUnsafe<void>(), readers: 0, early };
    return this.retry;
  }

  // Every cards answer lists each current bot before its catch-up, so a resumed shell whose
  // catch-up had none while the owner maps some cannot be completed by a later status. Cold,
  // reset, partial and since-changed shells keep the live wait.
  emptyResume(wire: Goat2Wire, expected: ExpectedPoolOwner) {
    const shell = wire.botWriteRevision === null ? undefined : this.settledShell(expected, true);
    return shell?.rows.size === 0;
  }

  cursorOf(shell: CardsBotAnswer, early: boolean) {
    // Recheck the queue immediately before handover too. The old shell can receive a newer
    // cursor after the replacement's catch-up arrived but before either consumer runs.
    if (!early) return shell.resume?.();
    return shell.unapplied === 0 ? shell.cardsResume?.() : undefined;
  }

  private settledShell(expected: ExpectedPoolOwner, early: boolean) {
    const shell = this.current;
    if (this.refused || this.shells.size !== 1 || !shell?.live || shell.pending || !this.cursorOf(shell, early) ||
      !this.owner || !sameOwner(this.owner, expected) || !this.ids.some(id => !shell.rows.has(id))) return;
    return shell;
  }

  readonly status = (frame: HostFrame | null) => {
    this.observeRefusal(frame);
    const status = frame?.type === "host_status" ? frame : undefined;
    this.pooled ||= !!status && ("poolOwner" in status || "poolMain" in status);
    this.legacy = !!status && !this.pooled;
    const value = status && !("poolMain" in status) && readyPoolOwner(status);
    const next = value && value !== "waiting" ? value : undefined;
    const previous = this.lastReady;
    const ids = next ? Object.values(next.roster) : [];
    if (this.owner && next && sameOwner(this.owner, next) && this.ids.length === ids.length &&
      Object.entries(next.roster).every(([key, id]) => this.owner?.roster[key] === id)) return;

    this.invalidateRetry();
    // Status does not replay cards. Invalidate early evidence across an owner change,
    // but retain this shell's complete answer for recovery once the same IDs are ready.
    if (previous || !next) {
      for (const shell of this.shells) shell.early = new WeakSet();
    }
    if (previous && next) {
      for (const [key, id] of Object.entries(previous.roster)) {
        // An unmap or remap can overtake bot_removed, even across a preparing phase.
        if (next.roster[key] === id) continue;
        for (const shell of this.shells) shell.rows.delete(id);
        this.bootstrap?.answer.rows.delete(id);
      }
    }
    if (next) this.lastReady = next;
    this.owner = next;
    this.ids = ids;
    this.notify();
  };

  open() {
    this.invalidateRetry();
    const answer = new CardsBotAnswer(stream => {
      if (stream.closed) {
        this.invalidateRetry();
        this.shells.delete(stream);
        if (this.current === stream) this.current = [...this.shells].at(-1);
        if (!this.current) this.epoch++;
      }
      this.notify();
    });
    this.shells.add(answer);
    this.current ??= answer;
    const cards = (frame: HostFrame | null) => {
      if (answer.closed) return;
      this.observeRefusal(frame);
      if (this.retry?.request && (frame?.type === "card_changed" || frame?.type === "cards_changed" ||
        frame?.type === "card_removed" || frame?.type === "cards_reset")) this.invalidateRetry();
      // The most recent bot signal selects one stream. Never union incomplete answers.
      if (frame?.type === "bot_changed" || frame?.type === "bot_removed" ||
        (frame?.type === "cards_reset" && !frame.machine)) {
        this.invalidateRetry();
        this.current = answer;
        if (frame.type === "bot_changed" && frame.bot) this.received.add(frame.bot);
        const removed = frame.type === "bot_removed" ? frame.botId :
          frame.type === "bot_changed" && frame.bot?.archivedAt !== undefined ? frame.bot.botId : undefined;
        if (removed) for (const shell of this.shells) shell.rows.delete(removed);
      }
      answer.cards(frame);
    };
    return { answer, cards };
  }

  // A display snapshot never settles a list request. Compute only while a reader
  // needs it, after ingress and the shell have both applied a profile.
  private readonly previewListeners = new Set<() => void>();
  private previewValue: { owner: PoolOwner; bots: readonly V1BotProfile[] } | null = null;

  private invalidatePreview() {
    this.previewValue = null;
    for (const listener of this.previewListeners) listener();
  }

  preview(environmentId: string, bots: ReadonlyMap<string, Goat2BotProfile>) {
    return {
      subscribe: (listener: () => void) => {
        this.previewListeners.add(listener);
        return () => { this.previewListeners.delete(listener); };
      },
      getSnapshot: () => {
        const { current, owner } = this;
        if (!owner || owner.nodeId !== environmentId || this.refused || !current ||
            current.closed || current.retired?.() || current.pending) return null;
        if (this.previewValue) return this.previewValue;
        const rows: V1BotProfile[] = [];
        for (const id of this.ids) {
          const bot = current.rows.get(id);
          if (!bot || bots.get(id) !== bot || (!current.live && !current.early.has(bot)) ||
            bot.archivedAt !== undefined || !localThread(bot.sessionThreadId) ||
            (bot.role !== "main" && bot.role !== "member")) continue;
          try {
            rows.push(toV1BotProfile(bot, environmentId));
          } catch {
            // A malformed profile cannot be shown or establish membership.
          }
        }
        this.previewValue = { owner, bots: rows };
        return this.previewValue;
      },
    };
  }

  private notify() {
    this.invalidatePreview();
    const current = this.current;
    if (!current || (!current.pending && (current.live || this.ids.every(id => current.rows.has(id))))) {
      for (const wake of this.waiters) wake();
    }
  }

  read(expected: ExpectedPoolOwner, bots: ReadonlyMap<string, Goat2BotProfile>, answer = this.current) {
    if (!answer || answer.closed || answer.pending || answer.retired?.()) return;
    // A legacy status can only use the ordinary complete answer. Once this wire
    // advertised a pool, a missing owner is status loss, never a legacy fallback.
    const legacy = answer.live && this.legacy;
    if (!legacy && (!this.owner || !sameOwner(this.owner, expected) ||
      !this.ids.every(id => answer.rows.has(id)))) return;
    const result: Goat2BotProfile[] = [];
    const sessions = new Set<string>();
    let mains = 0;
    for (const id of legacy ? answer.rows.keys() : this.ids) {
      const bot = answer.rows.get(id);
      // A peer shell can overwrite the shared row. An RPC cannot prove a stream row.
      const shared = bots.get(id);
      if (!shared || (shared !== bot && !this.received.has(shared))) return;
      // Contract decoding trims identifiers. It must never change the validated set.
      if (!bot || id.trim() !== id || (!answer.live && !answer.early.has(bot)) || bot.archivedAt !== undefined ||
        !localThread(bot.sessionThreadId) || sessions.has(bot.sessionThreadId) ||
        (bot.chatTabs !== undefined && (!Array.isArray(bot.chatTabs) || bot.chatTabs.some(t => !t || !localThread(t.threadId))))) return;
      if (bot.role === "main") mains++;
      else if (bot.role !== "member") return;
      sessions.add(bot.sessionThreadId);
      result.push(bot);
    }
    return mains === 1 ? result : undefined;
  }
}

interface BotStoreState {
  readonly hub: HubRoster;
  readonly bots: Map<string, Goat2BotProfile>;
  revision: number;
  rosterRevision: number;
  readonly listeners: Set<(revision: number) => void>;
  snapshotReady: boolean;
  priorRows?: WeakSet<Goat2BotProfile>;
  shellSubscribers: number;
  readonly snapshotWaiters: Set<() => void>;
}

const wireBotStores = new WeakMap<Goat2Wire, BotStoreState>();

function botStoreFor(wire: Goat2Wire): BotStoreState {
  let store = wireBotStores.get(wire);
  if (store === undefined) {
    store = {
      hub: new HubRoster(),
      bots: new Map(),
      revision: 0,
      rosterRevision: 0,
      listeners: new Set(),
      snapshotReady: false,
      shellSubscribers: 0,
      snapshotWaiters: new Set(),
    };
    wireBotStores.set(wire, store);
  }
  return store;
}

function wakeSnapshotWaiters(store: BotStoreState): void {
  if (store.snapshotWaiters.size === 0) return;
  for (const wake of [...store.snapshotWaiters]) {
    wake();
  }
  store.snapshotWaiters.clear();
}

function notifyBotListeners(store: BotStoreState, rosterChanged = true): void {
  if (rosterChanged) {
    store.hub.invalidateRetry();
    store.rosterRevision += 1;
  }
  store.revision += 1;
  const rev = store.revision;
  for (const listener of [...store.listeners]) {
    listener(rev);
  }
}

export const goat2HubRoster = (wire: Goat2Wire) => botStoreFor(wire).hub;

export function goat2BotPreview(wire: Goat2Wire, environmentId: string) {
  const { hub, bots } = botStoreFor(wire);
  return hub.preview(environmentId, bots);
}

export function beginGoat2BotsSync(wire: Goat2Wire): void {
  const store = botStoreFor(wire);
  if (!store.shellSubscribers && !store.snapshotReady) store.priorRows = new WeakSet(store.bots.values());
  store.shellSubscribers += 1;
  if (store.hub.bootstrap) Deferred.doneUnsafe(store.hub.bootstrap.claimed, Effect.void);
}

export function endGoat2BotsSync(wire: Goat2Wire): void {
  const store = wireBotStores.get(wire);
  if (store === undefined) return;
  store.shellSubscribers = Math.max(0, store.shellSubscribers - 1);
  if (store.shellSubscribers === 0) {
    wakeSnapshotWaiters(store);
  }
}

export function markGoat2BotsSnapshotReady(wire: Goat2Wire): void {
  const store = botStoreFor(wire);
  // A command may still use a known target after its wait expires. The next
  // snapshot must not inherit those rows unless it actually received them.
  const previousSize = store.bots.size;
  if (store.priorRows) {
    for (const [id, bot] of store.bots) {
      if (store.priorRows.has(bot)) store.bots.delete(id);
    }
    delete store.priorRows;
  }
  store.snapshotReady = true;
  if (store.bots.size !== previousSize) notifyBotListeners(store);
  wakeSnapshotWaiters(store);
}

export function applyGoat2BotsSnapshot(
  wire: Goat2Wire,
  bots: ReadonlyArray<Goat2BotProfile>,
): void {
  const store = botStoreFor(wire);
  delete store.priorRows;
  store.bots.clear();
  for (const bot of bots) {
    store.bots.set(bot.botId, bot);
  }
  store.snapshotReady = true;
  notifyBotListeners(store);
  wakeSnapshotWaiters(store);
}

export function applyGoat2BotChanged(wire: Goat2Wire, bot: Goat2BotProfile): void {
  const store = botStoreFor(wire);
  // A command may return the exact profile already applied by the live shell,
  // including a no-op tab change with no broadcast. Keep that proven object.
  const live = store.hub.refreshed && store.hub.current?.rows.get(bot.botId);
  if (!live || store.bots.get(bot.botId) !== live || !valuesEqual(live, bot)) {
    store.bots.set(bot.botId, bot);
  }
  notifyBotListeners(store);
}

export function applyGoat2BotRemoved(wire: Goat2Wire, botId: string): void {
  const store = botStoreFor(wire);
  if (!store.bots.delete(botId)) return;
  notifyBotListeners(store);
}

export function clearGoat2Bots(wire: Goat2Wire): void {
  const store = botStoreFor(wire);
  delete store.priorRows;
  store.snapshotReady = false;
  if (store.bots.size === 0) return;
  store.bots.clear();
  notifyBotListeners(store);
}

export function notifyGoat2BotTaskChange(wire: Goat2Wire): void {
  const store = wireBotStores.get(wire);
  if (store === undefined || store.listeners.size === 0) return;
  notifyBotListeners(store, false);
}

export function getGoat2CachedBots(wire: Goat2Wire): ReadonlyArray<Goat2BotProfile> {
  const store = wireBotStores.get(wire);
  return store ? [...store.bots.values()] : [];
}

const MAX_DELIVERABLE_PROBLEM_LENGTH = 512;

function clampDeliverableProblem(message: string): string | undefined {
  const trimmed = message.trim();
  if (trimmed.length === 0) return undefined;
  return trimmed.slice(0, MAX_DELIVERABLE_PROBLEM_LENGTH).trim() || undefined;
}

export function mapBotError(error: unknown): ChannelGatewayError {
  if (error instanceof ChannelGatewayError) return error;
  if (error instanceof Goat2CommandError) {
    if (error.reason === "bot_limit") return new ChannelGatewayError({ reason: "bot_limit" });
    if (error.reason === "bot_busy") return new ChannelGatewayError({ reason: "bot_busy" });
    // A message addressed to a bot that cannot take it: the host's words name the bot and the reachable ones.
    if (error.reason === "bot_target_unavailable") {
      const problem = error.message.trim().slice(0, 512);
      return new ChannelGatewayError({
        reason: "not_found",
        ...(problem.length > 0 ? { deliverableProblem: problem } : {}),
      });
    }
    if (error.reason === "payload_too_large" || error.code === "payload_too_large") {
      return new ChannelGatewayError({
        reason: "delivery_failed",
        deliveryOutcome: "not_sent",
        deliverableProblem: clampDeliverableProblem(error.message) ?? "message is larger than 64 KB",
      });
    }
    if (error.code === "not_found") return new ChannelGatewayError({ reason: "not_found" });
    if (error.code === "invalid_request") return new ChannelGatewayError({ reason: "invalid_input" });
    if (error.code === "permission_denied") return new ChannelGatewayError({ reason: "forbidden" });
    if (error.code === "conflict") return new ChannelGatewayError({ reason: "idempotency_conflict" });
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
  readonly avatarImageUrl?: string | null | undefined;
  readonly avatarCrop?: "circle" | "rounded" | "square" | null | undefined;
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
  const imageUrl =
    input.avatarImageUrl === null
      ? undefined
      : typeof input.avatarImageUrl === "string" && input.avatarImageUrl.trim().length > 0
        ? input.avatarImageUrl.trim()
        : input.existing?.imageUrl;
  const imageCrop =
    input.avatarImageUrl === null
      ? undefined
      : input.avatarCrop === null
        ? undefined
        : input.avatarCrop ?? input.existing?.imageCrop;
  return {
    shape,
    color,
    goat: input.avatar === undefined ? (input.existing?.goat ?? false) : shape === "goat",
    ...(imageUrl !== undefined ? { imageUrl } : {}),
    ...(imageCrop !== undefined ? { imageCrop } : {}),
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
  const color = HEX_COLOR_RE.test(bot.face.color) ? bot.face.color : undefined;
  const avatarImageUrl =
    typeof bot.face.imageUrl === "string" && bot.face.imageUrl.trim().length > 0
      ? bot.face.imageUrl.trim()
      : undefined;
  const avatarCrop =
    bot.face.imageCrop === "circle" || bot.face.imageCrop === "rounded" || bot.face.imageCrop === "square"
      ? bot.face.imageCrop
      : undefined;
  const archived = typeof bot.archivedAt === "string" && bot.archivedAt.trim().length > 0;
  return Schema.decodeUnknownSync(BotProfile)({
    botId: bot.botId,
    role: bot.role === "main" ? "main" : "member",
    name: bot.name.trim().slice(0, 64) || "Bot",
    avatar,
    purpose: bot.purpose.slice(0, 4000),
    ...(bot.instructions !== undefined ? { instructions: bot.instructions } : {}),
    ...(bot.runtimeMode !== undefined ? { runtimeMode: bot.runtimeMode } : {}),
    defaultModelSelection: {
      instanceId: bot.defaultModelSelection.instanceId,
      model: bot.defaultModelSelection.model,
      ...(bot.defaultModelSelection.options !== undefined
        ? { options: bot.defaultModelSelection.options }
        : {}),
    },
    defaultProjectId: null,
    ...(bot.defaultWorkMachineId !== undefined ? { defaultWorkMachineId: bot.defaultWorkMachineId } : {}),
    environmentId,
    sessionThreadId: bot.sessionThreadId,
    ...(bot.chatTabs !== undefined ? { chatTabs: bot.chatTabs } : {}),
    createdAt: EPOCH_ISO,
    updatedAt: now,
    state: archived ? "deleted" : "active",
    ...(color !== undefined && bot.role === "member" ? { color } : {}),
    ...(avatarImageUrl !== undefined ? { avatarImageUrl } : {}),
    ...(avatarCrop !== undefined ? { avatarCrop } : {}),
    // The host leaves the key out while the bot shares memory or follows through by default.
    ...(bot.excludeSharedMemory === true ? { excludeSharedMemory: true } : {}),
    ...(bot.finalConfirm === true ? { finalConfirm: true } : {}),
  });
}

function sortBotsMainFirst(bots: ReadonlyArray<V1BotProfile>): Array<V1BotProfile> {
  return [...bots].sort((left, right) => {
    if (left.role === "main" && right.role !== "main") return -1;
    if (right.role === "main" && left.role !== "main") return 1;
    return left.name.localeCompare(right.name);
  });
}

function waitForStoreSnapshotWake(
  wire: Goat2Wire,
  store: BotStoreState,
  timeoutMs: number,
): Effect.Effect<void, Goat2WireClosedError> {
  const waiter = Effect.callback<void>((resume) => {
    if (store.snapshotReady || (store.shellSubscribers === 0 && !store.hub.bootstrap)) {
      resume(Effect.void);
      return;
    }
    const wake = () => {
      store.snapshotWaiters.delete(wake);
      resume(Effect.void);
    };
    store.snapshotWaiters.add(wake);
    return Effect.sync(() => {
      store.snapshotWaiters.delete(wake);
    });
  });
  return Effect.raceFirst(
    Effect.raceFirst(waiter, Effect.sleep(`${timeoutMs} millis`)),
    wire.closed,
  );
}

function bootstrapGoat2BotsSnapshot(
  wire: Goat2Wire,
  store: BotStoreState,
  timeoutMs: number,
): Effect.Effect<CardsBotAnswer, Goat2WireClosedError | Goat2WireError> {
  return Effect.acquireUseRelease(
    Effect.sync(() => {
      const answer = new CardsBotAnswer();
      // An owner-keyed one-shot can run with a completed ordinary snapshot.
      // Keep that snapshot intact until its replacement catches up.
      const staged = store.snapshotReady ? new Map<string, Goat2BotProfile>() : undefined;
      if (!staged) store.priorRows = new WeakSet(store.bots.values());
      store.hub.bootstrap = { answer, done: Deferred.makeUnsafe<void>(), claimed: Deferred.makeUnsafe<void>() };
      return { ...store.hub.bootstrap, staged, revision: store.rosterRevision };
    }),
    ({ answer, claimed, staged, revision }) => {
      let appliedRevision = revision;
      return Effect.raceFirst(
        // Coalesce readers first, then check the shell claim again just before subscribing.
        Stream.unwrap(Effect.map(Effect.yieldNow, () => {
          if (store.shellSubscribers) return Stream.empty;
          return wire.subscribe({ type: "subscribe_cards", after: null, includeRemote: false }, frame => {
            // A successful one-shot unsubscribes before callers consume its answer.
            store.hub.observeRefusal(frame);
            if (frame) answer.cards(frame);
          });
        }))
          .pipe(
            Stream.takeUntil((frame) => answer.closed || frame.type === "cards_caught_up"),
            Stream.runForEach((frame) =>
              Effect.sync(() => {
                if (store.shellSubscribers || answer.closed) return;
                // A command reply can overtake even the first bot frame. From
                // then on this subscription cannot overwrite or prove the list.
                if (store.rosterRevision !== appliedRevision) return answer.close();
                if (frame.type === "bot_changed") {
                  if (staged) staged.set(frame.bot.botId, frame.bot);
                  else applyGoat2BotChanged(wire, frame.bot);
                  answer.applied(frame.bot);
                } else if (frame.type === "bot_removed") {
                  if (staged) staged.delete(frame.botId);
                  else applyGoat2BotRemoved(wire, frame.botId);
                } else if (frame.type === "cards_reset" && !frame.machine) {
                  if (staged) staged.clear();
                  else clearGoat2Bots(wire);
                } else if (frame.type === "card_changed" && !frame.card.machine) {
                  recordGoat2ThreadCardMeta(wire, {
                    threadId: frame.card.id,
                    appliedSeq: frame.card.appliedSeq,
                    cwd: frame.card.engine.cwd,
                    projectId: frame.card.projectId,
                    ...(frame.card.openAsks !== undefined ? { openAsks: frame.card.openAsks } : {}),
                  });
                } else if (frame.type === "cards_caught_up") {
                  answer.caughtUp(frame);
                  if (!answer.live || store.hub.refused) return;
                  if (staged) applyGoat2BotsSnapshot(wire, [...staged.values()]);
                  else markGoat2BotsSnapshotReady(wire);
                }
                appliedRevision = store.rosterRevision;
              }),
            ),
            Effect.catch((error) =>
              error instanceof Goat2SubscriptionError ? Effect.void : Effect.fail(error),
            ),
          ),
        Effect.raceFirst(Deferred.await(claimed), Effect.sleep(`${timeoutMs} millis`)),
      ).pipe(Effect.as(answer));
    },
    ({ done }) =>
      Effect.sync(() => {
        store.hub.bootstrap = undefined;
        Deferred.doneUnsafe(done, Effect.void);
        if (!store.shellSubscribers) wakeSnapshotWaiters(store);
      }),
  );
}

/** Whether a live shell keeps this wire's bots and cards current (the registry is up to date). */
export function goat2BotsShellSynced(wire: Goat2Wire): boolean {
  const store = wireBotStores.get(wire);
  return store !== undefined && store.shellSubscribers > 0 && store.snapshotReady;
}

export function ensureGoat2BotsSnapshot(
  wire: Goat2Wire,
  timeoutMs: number = DEFAULT_BOTS_SNAPSHOT_WAIT_MS,
): Effect.Effect<void, Goat2WireClosedError | Goat2WireError> {
  return ensureBotsSnapshot(wire, "command", timeoutMs);
}

function ensureBotsSnapshot(
  wire: Goat2Wire,
  purpose: "command" | "list",
  timeoutMs = DEFAULT_BOTS_SNAPSHOT_WAIT_MS,
) {
  return Effect.gen(function* () {
    const store = botStoreFor(wire);
    if (store.snapshotReady) return;
    if (store.shellSubscribers > 0 || store.hub.bootstrap) {
      yield* waitForStoreSnapshotWake(wire, store, timeoutMs);
      return;
    }
    // Commands may already know their target from a previous command result.
    if (purpose === "command" && store.bots.size > 0) return;
    // A shell that claims the store mid-bootstrap gets only what is left of the same budget.
    const start = yield* Clock.currentTimeMillis;
    yield* bootstrapGoat2BotsSnapshot(wire, store, timeoutMs);
    const remaining = timeoutMs - ((yield* Clock.currentTimeMillis) - start);
    if (store.shellSubscribers && !store.snapshotReady && remaining > 0) {
      yield* waitForStoreSnapshotWake(wire, store, remaining);
    }
  });
}

// A shell replacement can make a previously missing chat addressable. Status and
// dispatch must still have the same complete live proof, including during ingress
// before a removal or reset has reached the shared map.
export function currentRefreshedRoster(wire: Goat2Wire, owner: ExpectedPoolOwner | undefined) {
  const { hub, bots } = botStoreFor(wire);
  if (hub.refused) return null;
  if (!hub.refreshed) return undefined;
  if (!owner || !hub.current?.live || wire.botWriteRevision === null) return null;
  const rows = hub.read(owner, bots);
  return rows && rows.every(bot => bots.get(bot.botId) === bot) ? rows : null;
}

/** A Hub's profile with the runtime's machine-scoped thread ids for history, live streams and input. */
function remoteBotProfile(nodeId: string, bot: Goat2BotProfile): Goat2BotProfile {
  return {
    ...bot,
    sessionThreadId: encodeRemoteMachineThreadId(nodeId, bot.sessionThreadId),
    ...(bot.chatTabs ? {
      chatTabs: bot.chatTabs.map((tab) => ({
        ...tab, threadId: encodeRemoteMachineThreadId(nodeId, tab.threadId),
      })),
    } : {}),
  };
}

/** Remote profiles belong to this read only. Never merge them into the paired host's bot map. */
export function readGoat2BotRoster(
  wire: Goat2Wire,
  owner: ChannelListBotsInput["expectedPoolOwner"],
  snapshotWaitMs?: number,
) {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    if (!owner || owner.nodeId === hello.environmentId) {
      yield* ensureGoat2BotsSnapshot(wire, snapshotWaitMs);
      const current = owner && currentRefreshedRoster(wire, owner);
      if (current === null) return yield* Effect.fail(new BotRosterError("syncing"));
      return current ?? getGoat2CachedBots(wire);
    }
    const { nodeId } = owner;
    // Other traffic can keep the relay alive after the Hub has stopped responding.
    // Interrupt this read on expiry so a late reply cannot settle a subsequent request.
    const value = yield* wire.command({ type: "list_bots", machine: { nodeId, name: nodeId } }).pipe(
      // Closing during this read cannot make the outcome of a later send ambiguous.
      Effect.mapError(error => {
        if (error instanceof Goat2ResultUnknownError || error instanceof Goat2WireClosedError ||
            error instanceof Goat2WireError) return new BotRosterError("unreachable");
        return denied(error.code) ? new ChannelGatewayError({ reason: "forbidden" }) : new BotRosterError("unavailable");
      }),
      Effect.timeoutOrElse({
        duration: snapshotWaitMs ?? DEFAULT_BOTS_SNAPSHOT_WAIT_MS,
        orElse: () => Effect.fail(new BotRosterError("timeout")),
      }),
    );
    if (!Array.isArray(value?.bots)) {
      return yield* Effect.fail(new BotRosterError("unavailable"));
    }
    // Use the runtime's existing machine-scoped identity for history, live streams and input.
    return value.bots.map((bot) => remoteBotProfile(nodeId, bot));
  });
}

// A resume while the Hub is installing its roster can catch up with zero profiles.
// Keep the original shell until a fresh subscription proves a complete successor.
// Only the live shell consumer may apply those frames or satisfy a list or send.
function refreshShell(
  wire: Goat2Wire, hub: HubRoster, retry: RosterRetry, owner: ExpectedPoolOwner, deadline: number,
  valid: (answer: CardsBotAnswer, applied: Map<string, Goat2BotProfile>) => boolean,
) {
  const live = hub.current;
  const resume = live && hub.cursorOf(live, retry.early);
  if (!live || !resume) return Effect.void;
  const answer = new CardsBotAnswer();
  const applied = new Map<string, Goat2BotProfile>();
  const frames: HostFrame[] = [];
  let sealed = false;
  const snapshot = wire.subscribe({ type: "subscribe_cards", ...resume }, frame => {
    if (!frame) return;
    hub.observeRefusal(frame);
    if (answer.closed) return;
    if (sealed || frames.length >= MAX_REFRESH_FRAMES || frame.type === "cards_reset" || frame.type === "bot_removed" ||
      (frame.type === "bot_changed" && answer.rows.has(frame.bot?.botId))) {
      answer.close();
      return;
    }
    if (frame.type === "cards_caught_up") sealed = true;
    frames.push(frame);
    answer.cards(frame);
  }, answer).pipe(
    Stream.takeUntil(frame => answer.closed || frame.type === "cards_caught_up"),
    Stream.runForEach(frame => Effect.gen(function* () {
      if (answer.closed) return;
      if (frame.type === "bot_changed") {
        applied.set(frame.bot.botId, frame.bot);
        answer.applied(frame.bot);
      }
      if (frame.type !== "cards_caught_up") return;
      answer.caughtUp(frame);
      yield* Effect.yieldNow;
      const now = yield* Clock.currentTimeMillis;
      if (now >= deadline || !answer.live || !retry.readers || hub.cursorOf(live, retry.early)?.after !== resume.after ||
        frame.cursor?.epoch !== resume.after.epoch || !Number.isSafeInteger(frame.cursor.cardSeq) ||
        frame.cursor.cardSeq < resume.after.cardSeq ||
        hub.retryFor(wire, owner) !== retry || !valid(answer, applied)) return;
      live.binding?.replace(answer, frames);
    })),
  );
  return Effect.raceFirst(snapshot, Deferred.await(retry.invalidated))
    .pipe(Effect.mapError(error => error instanceof Goat2SubscriptionError && denied(error.code)
      ? new ChannelGatewayError({ reason: "forbidden" }) : mapBotError(error)));
}

// The subscription belongs to all current readers. Cancel it when the last one
// leaves, including when the reader that started it is interrupted first.
function shareRosterRetry(
  retry: RosterRetry, remaining: number, refresh: Effect.Effect<void, ChannelGatewayError>,
) {
  return Effect.acquireUseRelease(
    Effect.gen(function* () {
      const run = Effect.runForkWith(yield* Effect.context<never>());
      retry.readers++;
      return retry.request ??= run(Effect.raceFirst(refresh, Effect.sleep(`${remaining} millis`)));
    }),
    request => Effect.raceFirst(Fiber.join(request), Effect.sleep(`${remaining} millis`)),
    request => Effect.suspend(() => {
      if (--retry.readers) return Effect.void;
      delete retry.request;
      return Fiber.interrupt(request);
    }),
  );
}

// This wait belongs to the owner-keyed list alone. Status and sends still wait for cards.
function directHubList(
  wire: Goat2Wire,
  owner: ExpectedPoolOwner,
  timeoutMs = DEFAULT_BOTS_SNAPSHOT_WAIT_MS,
) {
  const store = botStoreFor(wire);
  const { hub, bots } = store;
  const epoch = hub.epoch;
  const read = (answer = hub.current, applied = bots) => {
    if (hub.refused || epoch !== hub.epoch) return;
    const profiles = hub.read(owner, applied, answer);
    if (!profiles) return;
    try {
      return profiles.map(bot => toV1BotProfile(bot, owner.nodeId));
    } catch {
      // A single failed projection makes the whole initial answer unusable.
      return undefined;
    }
  };
  // One refresh per call: an armed retry, or the first settled empty shell seen within the deadline.
  let probe = false;
  const ready = Effect.callback<void>(resume => {
    const wake = () => {
      if (!hub.refused && hub.epoch === epoch && !read() && !(probe && hub.emptyResume(wire, owner))) return;
      hub.waiters.delete(wake);
      // Let synchronous ingress finish before the final check (e.g. status then reset).
      resume(Effect.yieldNow);
    };
    hub.waiters.add(wake);
    wake();
    return Effect.sync(() => { hub.waiters.delete(wake); });
  });
  return Effect.gen(function* () {
    const deadline = (yield* Clock.currentTimeMillis) + timeoutMs;
    if (hub.refused) return yield* Effect.fail(new ChannelGatewayError({ reason: "forbidden" }));
    // Give a concurrently starting shell its pre-persistence claim before a one-shot read.
    if (!store.shellSubscribers && !store.hub.bootstrap) yield* Effect.yieldNow;
    if (!store.shellSubscribers) {
      const running = store.hub.bootstrap;
      const answer = yield* (running
        ? Effect.raceFirst(
            Deferred.await(running.done).pipe(Effect.as(running.answer)),
            Effect.sleep(`${timeoutMs} millis`).pipe(Effect.as(undefined)),
          )
        : bootstrapGoat2BotsSnapshot(wire, store, timeoutMs));
      if (!store.shellSubscribers) {
        if (hub.refused) return yield* Effect.fail(new ChannelGatewayError({ reason: "forbidden" }));
        const result = answer?.live && read(answer);
        if (!result) return yield* Effect.fail(new BotRosterError(
          (yield* Clock.currentTimeMillis) >= deadline ? "timeout" : "syncing",
        ));
        return { bots: sortBotsMainFirst(result) };
      }
    }
    let retry = hub.retryFor(wire, owner);
    const { scopes } = yield* wire.hello;
    const readable = scopes === undefined || scopes.includes(AuthOrchestrationReadScope);
    if (retry && !readable) return yield* Effect.fail(new ChannelGatewayError({ reason: "forbidden" }));
    probe = readable && !retry;
    // Catch-up does not drain later bot frames or synchronize the owner status stream.
    // A reset or another frame can invalidate a wake before this fiber resumes. In that
    // case wait for fresh proof, keeping the original budget even after shell takeover.
    while (!hub.refused && hub.epoch === epoch) {
      if (probe && hub.emptyResume(wire, owner)) {
        probe = false;
        retry = hub.retryFor(wire, owner, "empty-resume");
      }
      const remaining = deadline - (yield* Clock.currentTimeMillis);
      if (remaining <= 0) break;
      if (retry) {
        const attempt = retry;
        retry = undefined;
        if (hub.retryFor(wire, owner) !== attempt) continue;
        yield* shareRosterRetry(attempt, remaining, refreshShell(
          wire, hub, attempt, owner, deadline, (answer, applied) => read(answer, applied) !== undefined,
        ));
        if (hub.refused) return yield* Effect.fail(new ChannelGatewayError({ reason: "forbidden" }));
        if (!attempt.early && hub.retryFor(wire, owner) === attempt) {
          return yield* Effect.fail(new BotRosterError(
            (yield* Clock.currentTimeMillis) >= deadline ? "timeout" : "syncing",
          ));
        }
        // A live change or the replacement invalidated this attempt, or an early attempt
        // failed. Wait only on the original shell's application path, within the same deadline.
        continue;
      }
      const woke = yield* Effect.raceAllFirst([
        Effect.as(ready, true),
        Effect.as(Effect.sleep(`${remaining} millis`), false),
        wire.closed,
      ]);
      if (!woke) break;
      const result = read();
      if (result) return { bots: sortBotsMainFirst(result) };
    }
    if (hub.refused) return yield* Effect.fail(new ChannelGatewayError({ reason: "forbidden" }));
    if (hub.epoch === epoch) {
      // A later Retry takes the existing full-shell path. A peer still reading keeps its early attempt.
      const left = hub.retryFor(wire, owner);
      if (left?.early && !left.readers) hub.invalidateRetry();
      hub.retryFor(wire, owner, "after-timeout");
    }
    return yield* Effect.fail(new BotRosterError("timeout"));
  });
}

/** Read on the sending session, even when the bot screen has never mounted. */
export function verifiedBotChatOwner(
  wire: Goat2Wire,
  chat: import("../operations/commands.ts").BotChatTarget["botChat"],
) {
  if (!chat) return Effect.succeed(chat);
  const { expectedPoolOwner } = chat;
  return listGoat2Bots(wire, { expectedPoolOwner, includeDeleted: true }).pipe(
    Effect.map(({ bots }) => chat.accepts(bots) ? expectedPoolOwner : null),
    Effect.catch(() => Effect.succeed(null)),
  );
}

export function listGoat2Bots(
  wire: Goat2Wire,
  input: ChannelListBotsInput,
  options?: { readonly snapshotWaitMs?: number },
): Effect.Effect<ChannelListBotsResult, ChannelGatewayError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    if (input.expectedPoolOwner?.nodeId === hello.environmentId) {
      return yield* directHubList(wire, input.expectedPoolOwner, options?.snapshotWaitMs);
    }
    const store = botStoreFor(wire);
    if (store.hub.refused) return yield* Effect.fail(new ChannelGatewayError({ reason: "forbidden" }));
    let bots: ReadonlyArray<Goat2BotProfile>;
    if (input.expectedPoolOwner) {
      bots = yield* readGoat2BotRoster(wire, input.expectedPoolOwner, options?.snapshotWaitMs);
    } else {
      if (!store.snapshotReady) {
        yield* Effect.raceFirst(
          ensureBotsSnapshot(wire, "list", options?.snapshotWaitMs),
          Deferred.await(store.hub.refusal),
        );
      }
      bots = getGoat2CachedBots(wire);
    }
    if (store.hub.refused) return yield* Effect.fail(new ChannelGatewayError({ reason: "forbidden" }));
    if (!input.expectedPoolOwner && !store.snapshotReady) {
      return yield* Effect.fail(new BotRosterError("timeout"));
    }
    const projected = yield* Effect.try({
      try: () => bots.map(bot => toV1BotProfile(bot, hello.environmentId)),
      catch: mapBotError,
    });
    return { bots: sortBotsMainFirst(projected) };
  }).pipe(Effect.mapError(error => {
    if (error instanceof Goat2WireClosedError || error instanceof Goat2WireError) return new BotRosterError("unreachable");
    const mapped = mapBotError(error);
    return mapped.reason === "delivery_failed" && !(mapped instanceof BotRosterError)
      ? new BotRosterError("unavailable") : mapped;
  }));
}

// create_bot can return just the two ids. The local cards feed carries the stored profile
// and may arrive on either side of the command result. Never repeat the create to read it.
function readCreatedBot(wire: Goat2Wire, botId: string, threadId: string) {
  return Effect.gen(function* () {
    const store = botStoreFor(wire);
    const current = () => {
      const bot = store.bots.get(botId);
      return !store.hub.refused && bot?.sessionThreadId === threadId ? bot : undefined;
    };
    const cached = current();
    if (cached) return cached;
    // A one-shot roster started before creation may be stale. Let it finish before refreshing.
    if (store.hub.bootstrap) yield* Deferred.await(store.hub.bootstrap.done);
    if (!current() && !store.shellSubscribers && !store.hub.refused) {
      yield* bootstrapGoat2BotsSnapshot(wire, store, DEFAULT_BOTS_SNAPSHOT_WAIT_MS);
    }
    if (!current() && store.shellSubscribers && !store.hub.refused) {
      yield* subscribeGoat2BotTaskChanges(wire).pipe(
        Stream.filter(() => current() !== undefined || store.hub.refused),
        Stream.runHead,
      );
    }
    return current();
  }).pipe(Effect.timeoutOrElse({
    duration: DEFAULT_BOTS_SNAPSHOT_WAIT_MS,
    orElse: () => Effect.fail(new BotRosterError("timeout")),
  }));
}

export function createGoat2Bot(
  wire: Goat2Wire,
  input: ChannelCreateBotInput,
): Effect.Effect<ChannelBotResult, ChannelGatewayError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    if (!input.defaultModelSelection) yield* ensureGoat2BotsSnapshot(wire);
    const bots = [...botStoreFor(wire).bots.values()];
    const selection = input.defaultModelSelection
      ? toGoat2ModelSelection(input.defaultModelSelection)
      : (bots.find((bot) => bot.role === "main") ?? bots[0])?.defaultModelSelection;
    if (!selection) return yield* Effect.fail(new ChannelGatewayError({ reason: "invalid_input" }));
    const value = yield* wire.command(
      {
        type: "create_bot",
        name: input.name,
        purpose: input.purpose,
        face: toGoat2Face({
          avatar: input.avatar,
          color: input.color,
          avatarImageUrl: input.avatarImageUrl,
          avatarCrop: input.avatarCrop,
        }),
        modelSelection: selection,
        ...(input.finalConfirm !== undefined ? { finalConfirm: input.finalConfirm } : {}),
      },
      { clientRequestId: input.clientRequestId },
    );
    let bot = value?.bot;
    if (bot) applyGoat2BotChanged(wire, bot);
    else if (value?.botId && value.threadId) bot = yield* readCreatedBot(wire, value.botId, value.threadId);
    if (!bot) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "delivery_failed" }));
    }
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
      input.avatar !== undefined ||
      input.color !== undefined ||
      input.avatarImageUrl !== undefined ||
      input.avatarCrop !== undefined
        ? toGoat2Face({
            avatar: input.avatar,
            color: input.color,
            avatarImageUrl: input.avatarImageUrl,
            avatarCrop: input.avatarCrop,
            existing: existing?.face,
          })
        : undefined;
    if (input.defaultModelSelection === null) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "invalid_input" }));
    }
    const defaultModelSelection =
      input.defaultModelSelection !== undefined
        ? toGoat2ModelSelection(input.defaultModelSelection)
        : undefined;
    const owner = input.expectedPoolOwner;
    // A Hub reached through the paired host: only the model travels, and the Hub's answer never
    // enters the paired host's own bot map.
    if (owner && owner.nodeId !== hello.environmentId) {
      const otherChanges = Object.entries(input).filter(
        ([key, value]) =>
          value !== undefined && key !== "botId" && key !== "defaultModelSelection" && key !== "expectedPoolOwner",
      );
      if (defaultModelSelection === undefined || otherChanges.length > 0) {
        return yield* Effect.fail(new ChannelGatewayError({ reason: "invalid_input" }));
      }
      const { clusterId, nodeId, generation, rosterRevision } = owner;
      const value = yield* wire.command({
        type: "update_bot",
        botId: input.botId,
        defaultModelSelection,
        machine: { nodeId, name: nodeId },
        expectedPoolOwner: { clusterId, nodeId, generation, rosterRevision },
      }).pipe(
        // Keep the paired host's words (an older Hub, the Hub offline, the Pool moved on) for the person.
        Effect.mapError((error) => {
          if (!(error instanceof Goat2CommandError) || error.code === "permission_denied") return error;
          const problem = clampDeliverableProblem(error.message);
          return new ChannelGatewayError({
            reason: "delivery_failed",
            ...(problem !== undefined ? { deliverableProblem: problem } : {}),
          });
        }),
      );
      const bot = value?.bot;
      if (!bot) {
        return yield* Effect.fail(new ChannelGatewayError({ reason: "not_found" }));
      }
      return { bot: toV1BotProfile(remoteBotProfile(nodeId, bot), hello.environmentId) };
    }
    const value = yield* wire.command({
      type: "update_bot",
      botId: input.botId,
      ...(input.name !== undefined ? { name: input.name } : {}),
      ...(input.purpose !== undefined ? { purpose: input.purpose } : {}),
      ...(face !== undefined ? { face } : {}),
      ...(defaultModelSelection !== undefined ? { defaultModelSelection } : {}),
      ...(input.defaultWorkMachineId !== undefined ? { defaultWorkMachineId: input.defaultWorkMachineId } : {}),
      ...(input.runtimeMode !== undefined ? { runtimeMode: input.runtimeMode } : {}),
      ...(input.instructions !== undefined ? { instructions: input.instructions } : {}),
      ...(input.excludeSharedMemory !== undefined
        ? { excludeSharedMemory: input.excludeSharedMemory }
        : {}),
      ...(input.finalConfirm !== undefined ? { finalConfirm: input.finalConfirm } : {}),
    });
    const bot = value?.bot;
    if (!bot) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "not_found" }));
    }
    applyGoat2BotChanged(wire, bot);
    if (input.defaultWorkMachineId !== undefined && (bot.defaultWorkMachineId ?? null) !== input.defaultWorkMachineId) {
      return yield* Effect.fail(new ChannelGatewayError({
        reason: "delivery_failed",
        deliverableProblem: `Update ${hello.label} to choose this bot's default work machine.`,
      }));
    }
    return { bot: toV1BotProfile(bot, hello.environmentId) };
  }).pipe(Effect.mapError(mapBotError));
}

export function archiveGoat2Bot(
  wire: Goat2Wire,
  input: ChannelDeleteBotInput,
): Effect.Effect<ChannelBotResult, ChannelGatewayError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const value = yield* wire.command({
      type: "archive_bot",
      botId: input.botId,
    });
    const bot = value?.bot;
    if (!bot) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "not_found" }));
    }
    applyGoat2BotChanged(wire, bot);
    return Schema.decodeUnknownSync(ChannelBotResult)({
      bot: toV1BotProfile(bot, hello.environmentId),
    });
  }).pipe(Effect.mapError(mapBotError));
}

export function restoreGoat2Bot(
  wire: Goat2Wire,
  input: ChannelRestoreBotInput,
): Effect.Effect<ChannelBotResult, ChannelGatewayError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const value = yield* wire.command({
      type: "restore_bot",
      botId: input.botId,
    });
    const bot = value?.bot;
    if (!bot) {
      return yield* Effect.fail(new ChannelGatewayError({ reason: "not_found" }));
    }
    applyGoat2BotChanged(wire, bot);
    return Schema.decodeUnknownSync(ChannelBotResult)({
      bot: toV1BotProfile(bot, hello.environmentId),
    });
  }).pipe(Effect.mapError(mapBotError));
}

export function botChatTab(wire: Goat2Wire, input: ChannelBotChatTabInput): Effect.Effect<ChannelBotChatTabResult, ChannelGatewayError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const action = input.action.op === "open"
      ? { op: "open" as const, ...(input.action.title !== undefined ? { title: input.action.title } : {}), ...(input.action.modelSelection ? { modelSelection: toGoat2ModelSelection(input.action.modelSelection) } : {}) }
      : input.action;
    const value = yield* wire.command({ type: "bot_chat_tab", botId: input.botId, action }, { clientRequestId: input.clientRequestId });
    if (!value?.bot || !value.threadId || !value.botId) return yield* Effect.fail(new ChannelGatewayError({ reason: "delivery_failed" }));
    applyGoat2BotChanged(wire, value.bot);
    return { botId: input.botId, threadId: ThreadId.make(value.threadId), bot: toV1BotProfile(value.bot, hello.environmentId) };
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
  return Effect.gen(function* () {
    // Without an id (Library > Memory, the main bot's home) the notes are the main bot's. A GOAT 2 host names its
    // main bot "goat", not v1's "main": asking for "main" answers bot_not_found, which the phone showed as
    // "Couldn't load GOAT Bot's notes".
    const botId = input.botId ?? (yield* goat2MainBotId(wire));
    return yield* wire.command({ type: "list_bot_notes", botId });
  }).pipe(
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

/** The host's main bot id, from its bot list (v1's "main" only while the host lists no bots at all). */
function goat2MainBotId(wire: Goat2Wire) {
  return Effect.gen(function* () {
    yield* ensureGoat2BotsSnapshot(wire);
    const store = wireBotStores.get(wire);
    for (const bot of store?.bots.values() ?? []) {
      const archived = typeof bot.archivedAt === "string" && bot.archivedAt.trim().length > 0;
      if (bot.role === "main" && !archived) return bot.botId;
    }
    return MAIN_BOT_ID;
  });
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

function botRefFor(wire: Goat2Wire, bot: Goat2BotProfile, environmentId: string): ChannelBotRef {
  const projectId = getGoat2ThreadProjectId(wire, bot.sessionThreadId) ?? "goat2-folder:/";
  return {
    environmentId: EnvironmentId.make(environmentId),
    projectId: ProjectId.make(projectId),
    threadId: ThreadId.make(bot.sessionThreadId),
  };
}

export function ensureGoat2Bot(
  wire: Goat2Wire,
  _input: ChannelEnsureBotInput,
  options?: { readonly snapshotWaitMs?: number },
): Effect.Effect<ChannelBotRef, ChannelGatewayError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    yield* ensureGoat2BotsSnapshot(wire, options?.snapshotWaitMs);
    const bot = findTargetBot(wire);
    if (!bot) return yield* Effect.fail(new ChannelGatewayError({ reason: "not_found" }));
    return botRefFor(wire, bot, hello.environmentId);
  }).pipe(Effect.mapError(mapBotError));
}

export function getGoat2BotStatus(
  wire: Goat2Wire,
  input: ChannelGetBotStatusInput,
  options?: { readonly snapshotWaitMs?: number },
): Effect.Effect<ChannelGetBotStatusResult, ChannelGatewayError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const owner = input.expectedPoolOwner;
    const bots = yield* readGoat2BotRoster(wire, owner, options?.snapshotWaitMs);
    const bot = owner
      ? bots.find((candidate) => !candidate.archivedAt && candidate.botId === input.botId)
      : findTargetBot(wire, input.botId);
    if (!bot) return { bot: null, waitingCount: 0 };
    return {
      bot: botRefFor(wire, bot, hello.environmentId),
      waitingCount: getGoat2ThreadOpenAsks(wire, bot.sessionThreadId),
    };
  }).pipe(Effect.mapError(mapBotError));
}

export function subscribeGoat2BotTaskChanges(
  wire: Goat2Wire,
): Stream.Stream<ChannelTaskChangesEvent, ChannelGatewayError> {
  return Stream.callback<ChannelTaskChangesEvent, ChannelGatewayError>(
    (queue) =>
      Effect.gen(function* () {
        yield* wire.hello.pipe(Effect.mapError(mapBotError));
        const store = botStoreFor(wire);
        // Local adapter metadata only. A task card can change many times without a profile edit.
        const listener = (revision: number) => {
          const event = { revision, rosterRevision: store.rosterRevision };
          Queue.offerUnsafe(queue, event);
        };
        listener(store.revision);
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
    listGoat2Bots(wire, (input ?? {}) as ChannelListBotsInput, { snapshotWaitMs: botRosterListWaitMs }),
  [CHANNEL_GATEWAY_WS_METHODS.createBot]: (wire: Goat2Wire, input: unknown) =>
    createGoat2Bot(wire, input as ChannelCreateBotInput),
  [CHANNEL_GATEWAY_WS_METHODS.updateBot]: (wire: Goat2Wire, input: unknown) =>
    updateGoat2Bot(wire, input as ChannelUpdateBotInput),
  [CHANNEL_GATEWAY_WS_METHODS.deleteBot]: (wire: Goat2Wire, input: unknown) =>
    archiveGoat2Bot(wire, input as ChannelDeleteBotInput),
  [CHANNEL_GATEWAY_WS_METHODS.restoreBot]: (wire: Goat2Wire, input: unknown) =>
    restoreGoat2Bot(wire, input as ChannelRestoreBotInput),
  [CHANNEL_GATEWAY_WS_METHODS.botChatTab]: (wire: Goat2Wire, input: unknown) =>
    botChatTab(wire, input as ChannelBotChatTabInput),
  [CHANNEL_GATEWAY_WS_METHODS.listBotNotes]: (wire: Goat2Wire, input: unknown) =>
    listGoat2BotNotes(wire, (input ?? {}) as ChannelListBotNotesInput),
  [CHANNEL_GATEWAY_WS_METHODS.ensureBot]: (wire: Goat2Wire, input: unknown) =>
    ensureGoat2Bot(wire, (input ?? {}) as ChannelEnsureBotInput),
  [CHANNEL_GATEWAY_WS_METHODS.getBotStatus]: (wire: Goat2Wire, input: unknown) =>
    getGoat2BotStatus(wire, (input ?? {}) as ChannelGetBotStatusInput),
  [CHANNEL_GATEWAY_WS_METHODS.subscribeTaskChanges]: (wire: Goat2Wire) =>
    subscribeGoat2BotTaskChanges(wire),
});

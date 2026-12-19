import { Cause, Data, Effect, Queue, Stream } from "effect";
import type * as Socket from "effect/socket/Socket";
import {
  remoteThreadOp,
  remoteThreadOpRefusal,
  type BotProfile,
  type CardCursor,
  type LiveViewInputAck,
  type LiveViewInputEvent,
  type MachineRef,
  type PreviewFrameSurface,
  type UsageLedgerSnapshot,
} from "@goat2/contracts-rs";
import { ConnectionTransientError } from "../connection/model.ts";
import {
  HOST_SILENCE_TIMEOUT_MS,
  HOST_TYPES,
  PHONE_WIRE_PROTOCOL_VERSION,
  createPhoneHandshake,
  createSilenceWatchdog,
  exceedsClientFrameLimit,
  exceedsHostFrameLimit,
  UNKNOWN_HOST_STATUS_FLAGS,
  parseInboundFrame,
  parseUsageLedgerSnapshot,
  readHostStatusFlags,
  threadKey,
  readLanConnections,
  type HostStatusFlags,
  type InboundFrameRejection,
  type PhoneHandshakeStep,
  type RemoteHostCapabilities,
} from "@goat2/client";
import { decodeRemoteMachineThreadId, wireThread } from "./remoteThreadIdentity.ts";
import type { LanConnectionsStatus } from "@goat2/contracts-rs";
import type { ClientFrame, HostFrame, DecodedPhoneHello as PhoneHello, CommandBody, ReadBody, SubscribeBody } from "./frames.ts";

export {
  HOST_SILENCE_TIMEOUT_MS,
  HOST_TYPES,
  PHONE_WIRE_PROTOCOL_VERSION,
  exceedsHostFrameLimit,
};
export class Goat2WireClosedError extends Data.TaggedError("Goat2WireClosedError")<{ code: number; reason: string }> {}
export class Goat2WireError extends Data.TaggedError("Goat2WireError")<{ message: string; kind?: "protocol" | "server_too_old" | "server_too_new" }> {}
export class Goat2CommandError extends Data.TaggedError("Goat2CommandError")<{ code: string; reason: string; message: string }> {}
export class Goat2ResultUnknownError extends Data.TaggedError("Goat2ResultUnknownError")<{ code: number; reason: string }> {}
export class Goat2SubscriptionError extends Data.TaggedError("Goat2SubscriptionError")<{ code: string; message: string }> {}
export class Goat2ReadError extends Data.TaggedError("Goat2ReadError")<{ code: string; message: string }> {}
export class Goat2HostStatusTimeoutError extends ConnectionTransientError {
  readonly retryable = true;
  constructor() {
    super({ reason: "session-pending", detail: "Host status has not arrived yet. Try again." });
  }
}

export type ComputerUseStateFrame = Extract<HostFrame, { type: "computer_use_state" }>;
export type LiveViewControlChangedFrame = Extract<HostFrame, { type: "live_view_control_changed" }>;
export type NotificationDismissedFrame = Extract<HostFrame, { type: "notification_dismissed" }>;
/** An alert the host let through for this phone (capability phone_alerts/1): the host decides, the phone shows. */
export type PhoneAlertFrame = Extract<HostFrame, { type: "phone_alert" }>;
type Failure = Goat2WireError | Goat2WireClosedError;
type Request = { receive: (frame: HostFrame) => void; close: (error: Goat2WireClosedError) => void };
type Subscriber = { receive: (frame: HostFrame) => void; close: (error: Goat2WireClosedError) => void };
export type AppearanceUpdatedFrame = Extract<HostFrame, { type: "appearance_updated" }>;
type AppearanceWatcher = { receive: (frame: AppearanceUpdatedFrame) => void; close: (error: Goat2WireClosedError) => void };
type ComputerUseStateWatcher = { receive: (frame: ComputerUseStateFrame) => void; close: (error: Goat2WireClosedError) => void };
type LiveViewControlWatcher = { receive: (frame: LiveViewControlChangedFrame) => void; close: (error: Goat2WireClosedError) => void };
type NotificationDismissedWatcher = { receive: (frame: NotificationDismissedFrame) => void; close: (error: Goat2WireClosedError) => void };
type PhoneAlertWatcher = { receive: (frame: PhoneAlertFrame) => void; close: (error: Goat2WireClosedError) => void };
/**
 * A socket that also reports inbound frames native code kept from "message" (the phone's PenSocket with the Rust client
 * core, PRD Part 12 P12-9): a coalesced "activity" event, only ever for that socket's own frames. Other sockets never
 * emit it.
 */
type ActivityEvents = {
  addEventListener(type: "activity", listener: () => void): void;
  removeEventListener(type: "activity", listener: () => void): void;
};
const MAX_EARLY_NOTIFICATION_DISMISSALS = 32;
const INBOUND_REJECTION: Record<InboundFrameRejection, string> = {
  not_text: "Expected text frame",
  too_large: "Inbound frame exceeds 8 MiB",
  invalid_json: "Invalid JSON frame",
  not_object: "Invalid frame object",
};
const HANDSHAKE_REFUSAL: Record<Extract<PhoneHandshakeStep, { kind: "refused" }>["reason"], string> = {
  not_phone_hello: "Expected phone_hello as first frame",
  server_too_old: "This host is too old. Update GOAT on the host.",
  server_too_new: "This host requires a newer app. Update this app.",
  duplicate_hello: "Duplicate phone_hello",
};
// Hermes has no global crypto; the mobile session passes expo-crypto's randomUUID as newId.
const uuid = () => {
  if (typeof globalThis.crypto?.randomUUID === "function") return globalThis.crypto.randomUUID();
  const b = globalThis.crypto.getRandomValues(new Uint8Array(16));
  b[6] = (b[6]! & 15) | 64; b[8] = (b[8]! & 63) | 128;
  const s = Array.from(b, x => x.toString(16).padStart(2, "0")).join("");
  return `${s.slice(0,8)}-${s.slice(8,12)}-${s.slice(12,16)}-${s.slice(16,20)}-${s.slice(20)}`;
};

/** Bot provenance for one cards subscription. Concurrent answers can interleave on
 * the socket. Keep only references to that stream's active rows until it closes. */
export class CardsBotAnswer {
  retired?: () => boolean;
  onReplace?: () => void;
  resume?: () => { after: CardCursor; includeRemote: boolean } | undefined;
  // Only a saved cursor with no profile event can recover before the whole shell synchronizes.
  cardsResume?: () => { after: CardCursor; includeRemote: boolean } | undefined;
  binding?: {
    id: string;
    transferred: boolean;
    replace: (next: CardsBotAnswer, frames: readonly HostFrame[]) => boolean;
  };
  readonly rows = new Map<string, BotProfile>();
  early = new WeakSet<BotProfile>();
  private queued = new WeakSet<BotProfile>();
  private catchup: HostFrame | undefined;
  // Track the queue only until the first profile, removal, reset or replacement.
  unapplied = 0;
  pending = 0;
  live = false;
  closed = false;

  private readonly changed?: (answer: CardsBotAnswer) => void;
  constructor(changed?: (answer: CardsBotAnswer) => void) {
    if (changed) this.changed = changed;
  }

  private reset() {
    this.rows.clear();
    this.early = new WeakSet();
    this.queued = new WeakSet();
    this.catchup = undefined;
    delete this.cardsResume;
    this.unapplied = 0;
    this.pending = 0;
    this.live = false;
  }

  // Invalidate at ingress, before independent Effect queues can reorder status and cards.
  readonly cards = (frame: HostFrame | null) => {
    if (this.closed) return;
    if (!frame || frame.type === "error") return this.close();
    if (this.cardsResume) {
      if (frame.type === "bot_changed" || frame.type === "bot_removed" || frame.type === "cards_reset") {
        delete this.cardsResume;
        this.unapplied = 0;
      } else {
        this.unapplied++;
      }
    }
    if (frame.type === "cards_reset" && !frame.machine) {
      this.reset();
    } else if (frame.type === "cards_caught_up" && !this.live) {
      this.catchup ??= frame;
      return;
    } else if (frame.type === "bot_removed") {
      this.rows.delete(frame.botId);
    } else if (frame.type === "bot_changed") {
      const bot = frame.bot;
      if (!bot || typeof bot.botId !== "string" || bot.botId.length > 256 ||
        (!this.rows.has(bot.botId) && this.rows.size >= 1024)) return this.close();
      this.queued.add(bot);
      this.pending++;
      if (bot.archivedAt !== undefined) this.rows.delete(bot.botId);
      else {
        this.rows.set(bot.botId, bot);
        if (!this.live) this.early.add(bot);
      }
    } else return;
    this.changed?.(this);
  };

  beginReplacement() {
    this.reset();
    this.onReplace?.();
  }

  applied(bot: BotProfile) {
    if (!this.queued.delete(bot)) return;
    this.pending--;
    if (!this.pending) this.changed?.(this);
  }

  caughtUp(frame: HostFrame) {
    if (frame !== this.catchup) return;
    this.catchup = undefined;
    this.live = true;
    this.changed?.(this);
  }

  // A waiting list can now see the last applied cursor, even if projects and inbox are late.
  consumed() {
    if (this.unapplied > 0 && --this.unapplied === 0 && this.live) this.changed?.(this);
  }

  close() {
    if (this.closed) return;
    this.closed = true;
    this.reset();
    this.changed?.(this);
  }
}

/** Scoped phone frame session. Correlation follows apps/web/src/host/client.ts; no reconnect or retries. */
export const makeGoat2Wire = (socket: Socket.WebSocketLike, options: { readonly newId?: () => string; readonly silenceTimeoutMs?: number; readonly hostNodeId?: string } = {}) => Effect.acquireRelease(Effect.sync(() => {
  // This wire, once built: remote machine names are remembered per wire (remoteThreadIdentity.ts rememberRemoteMachine).
  let self: object | null = null;
  const newId = options.newId ?? uuid;
  const requests = new Map<string, Request>();
  // An interrupted caller cannot unsend a profile edit. Fence refresh until its
  // terminal reply, even after the command waiter has been removed.
  const activeBotWrites = new Set<string>();
  let botWriteRevision = 0;
  const subscriptions = new Map<string, Subscriber>();
  const boardCapabilities = new Set<(supported: boolean) => void>();
  const remoteBoard = () => flags.remoteCaps?.remoteBoard ?? null;
  const remoteBoardChanges = Stream.callback<boolean>(queue => Effect.acquireRelease(
    Effect.sync(() => {
      const offer = (value: boolean) => { Queue.offerUnsafe(queue, value); };
      boardCapabilities.add(offer);
      offer(remoteBoard() === true);
      return offer;
    }),
    offer => Effect.sync(() => { boardCapabilities.delete(offer); }),
  ));
  const boardWatchers = new Map<string, Set<{ receive: (update: Extract<HostFrame, { type: "board_update" }>["update"]) => void; close: (error: Goat2WireClosedError) => void }>>();
  const computerUseStateWatchers = new Set<ComputerUseStateWatcher>();
  const appearanceWatchers = new Set<AppearanceWatcher>();
  /** host_status.appearanceReview: this host lets a phone read the appearance and answer a review (themeAction). */
  let appearanceReview = false;
  /** Waiters for the first host_status that advertises appearanceReview (or the wire closing). */
  const appearanceReadyWaiters = new Set<() => void>();
  const liveViewControlWatchers = new Set<LiveViewControlWatcher>();
  const notificationDismissedWatchers = new Set<NotificationDismissedWatcher>();
  const earlyNotificationDismissals: Array<NotificationDismissedFrame> = [];
  let earlyNotificationDismissalsOverflowed = false;
  let hadNotificationDismissedWatcher = false;
  // Alerts that arrive before the phone attaches its alert reader wait here (the reader may attach after presence).
  const phoneAlertWatchers = new Set<PhoneAlertWatcher>();
  const earlyPhoneAlerts: Array<PhoneAlertFrame> = [];
  let hadPhoneAlertWatcher = false;
  const pendingSubscriptions = new Set<string>();
  const helloWaiters = new Set<(value: PhoneHello | Failure) => void>();
  const closeWaiters = new Set<(value: Goat2WireClosedError) => void>();
  const statusWaiters = new Set<() => void>();
  const handshake = createPhoneHandshake(PHONE_WIRE_PROTOCOL_VERSION);
  let latestComputerUseState: ComputerUseStateFrame | undefined;
  /** The host_status flags (@goat2/client readHostStatusFlags, shared with the web host client): remote* capabilities
   * (which frames naming another machine the paired host forwards there), pull request methods, softDeleteReceipts,
   * vcsLiveStatus, threadPrTracking, botModelPolicy, slackChannel, fleetUsage. Unknown before a status and after close. */
  let flags: HostStatusFlags = UNKNOWN_HOST_STATUS_FLAGS;
  let botChannelsSupported: boolean | null = null;
  /** host_status.mobileRoutineCrud (W2-B09): owner phones may create, edit, delete and rotate routines; null before a status. */
  let mobileRoutineCrud: boolean | null = null;
  let receivedHostStatus = false;
  /** host_status.lanConnections of the latest status (Part 8 TS-4: the machine's direct mode on the phone); unknown
   * before a status and after close, null from a host without the switch. */
  let lanConnections: { readonly known: false } | { readonly known: true; readonly lan: LanConnectionsStatus | null } = { known: false };
  let closedError: Goat2WireClosedError | undefined;
  let firstError: Goat2WireError | undefined;
  let count = 0;
  const silenceTimeoutMs = options.silenceTimeoutMs ?? HOST_SILENCE_TIMEOUT_MS;
  // Coalesced deadline (@goat2/client silenceWatchdog): inbound frames only record their time.
  const watchdog = createSilenceWatchdog({
    timeoutMs: silenceTimeoutMs,
    timers: { setTimeout: (callback, ms) => setTimeout(callback, ms), clearTimeout: (handle) => clearTimeout(handle) },
    onSilent: () => expireSilent(),
  });
  /**
   * Ends the wire as silent. The watchdog's timer runs it; so does a probe that finds the wire past its silence
   * deadline by the wall clock while that timer has not run yet (Android's JS timers run on a clock that stops in deep
   * sleep, and iOS may report "active" before its timers resume): without it the dead socket stayed open until the
   * timer ran, up to the whole silence timeout after a wake.
   */
  const expireSilent = () => {
    if (closedError) return;
    finish(new Goat2WireClosedError({ code: 4000, reason: "host stopped responding" }));
    socket.close(4000, "host stopped responding");
  };
  const activitySocket = socket as unknown as ActivityEvents;
  // Frames kept natively are inbound traffic too: they keep this wire's host counted as alive, like a message.
  const onActivity = () => {
    if (!closedError) watchdog.touch();
  };
  const finish = (error: Goat2WireClosedError) => {
    if (closedError) return;
    watchdog.stop();
    activitySocket.removeEventListener("activity", onActivity);
    closedError = error;
    // Waiters hear the remote caps and methods gone before the other flags reset, as before the shared reading.
    flags = { ...flags, remoteCaps: null, pullRequestMethods: UNKNOWN_HOST_STATUS_FLAGS.pullRequestMethods };
    for (const waiter of statusWaiters) waiter();
    statusWaiters.clear();
    flags = UNKNOWN_HOST_STATUS_FLAGS;
    botChannelsSupported = null;
    mobileRoutineCrud = null;
    lanConnections = { known: false };
    for (const cb of helloWaiters) cb(firstError ?? error);
    for (const cb of closeWaiters) cb(error);
    for (const p of requests.values()) p.close(error);
    for (const s of subscriptions.values()) s.close(error);
    for (const watchers of boardWatchers.values()) for (const watcher of watchers) watcher.close(error);
    boardWatchers.clear();
    for (const offer of boardCapabilities) offer(false);
    boardCapabilities.clear();
    for (const w of computerUseStateWatchers) w.close(error);
    for (const w of appearanceWatchers) w.close(error);
    appearanceWatchers.clear();
    appearanceReview = false;
    for (const waiter of appearanceReadyWaiters) waiter();
    appearanceReadyWaiters.clear();
    for (const w of liveViewControlWatchers) w.close(error);
    for (const w of notificationDismissedWatchers) w.close(error);
    for (const w of phoneAlertWatchers) w.close(error);
    phoneAlertWatchers.clear(); earlyPhoneAlerts.length = 0;
    activeBotWrites.clear();
    requests.clear(); subscriptions.clear(); pendingSubscriptions.clear(); computerUseStateWatchers.clear(); liveViewControlWatchers.clear(); notificationDismissedWatchers.clear(); earlyNotificationDismissals.length = 0; helloWaiters.clear(); closeWaiters.clear();
  };
  const fail = (message: string, kind: "protocol" | "server_too_old" | "server_too_new" = "protocol") => {
    firstError = new Goat2WireError({ message, kind });
    finish(new Goat2WireClosedError({ code: 4002, reason: message }));
    socket.close(4002, message.slice(0, 120));
  };
  const sendNow = (frame: ClientFrame): Failure | undefined => {
    if (closedError) return closedError;
    let data: string;
    try { data = JSON.stringify(frame); } catch { return new Goat2WireError({ message: "Cannot serialize frame" }); }
    if (exceedsClientFrameLimit(data)) return new Goat2WireError({ message: "Outbound frame exceeds 8 MiB" });
    if (socket.readyState !== 1) return new Goat2WireError({ message: "Socket is not open" });
    try { socket.send(data); } catch { return new Goat2WireError({ message: "Socket send failed" }); }
  };
  const onMessage = (event: Socket.WebSocketEvent) => {
    if (closedError) return;
    watchdog.touch();
    const parsed = parseInboundFrame(event.data);
    if (!parsed.ok) return fail(INBOUND_REJECTION[parsed.reason]);
    count++;
    const step = handshake.receive(parsed.frame);
    if (step.kind === "refused") return fail(HANDSHAKE_REFUSAL[step.reason], step.reason === "server_too_old" || step.reason === "server_too_new" ? step.reason : "protocol");
    if (step.kind === "hello") {
      for (const cb of helloWaiters) cb(step.hello);
      helloWaiters.clear(); return;
    }
    if (step.kind === "unknown") return;
    const frame = parsed.frame as unknown as HostFrame;
    if (frame.type === "board_update") {
      for (const watcher of boardWatchers.get(threadKey(frame.boardId, frame.machine)) ?? []) watcher.receive(frame.update);
      return;
    }
    if (frame.type === "host_status") {
      const next = readHostStatusFlags(frame, "status");
      // Status waiters run with the new remote caps and methods and the previous other flags, as before.
      flags = { ...flags, remoteCaps: next.remoteCaps, pullRequestMethods: next.pullRequestMethods };
      receivedHostStatus = true;
      botChannelsSupported = frame.botChannels === true;
      mobileRoutineCrud = frame.mobileRoutineCrud === true;
      appearanceReview = (frame as { readonly appearanceReview?: unknown }).appearanceReview === true;
      if (appearanceReview) {
        for (const waiter of appearanceReadyWaiters) waiter();
        appearanceReadyWaiters.clear();
      }
      lanConnections = { known: true, lan: readLanConnections(frame) };
      for (const waiter of statusWaiters) waiter();
      statusWaiters.clear();
      flags = next;
      for (const offer of boardCapabilities) offer(next.remoteBoard);
    }
    if (frame.type === "ping") { const error = sendNow({ type: "pong", at: frame.at }); if (error) fail("Could not send pong"); return; }
    if (frame.type === "computer_use_state") {
      latestComputerUseState = frame;
      for (const watcher of computerUseStateWatchers) watcher.receive(frame);
      return;
    }
    if (frame.type === "appearance_updated") {
      // Host pushes (no subId) go to the appearance watchers; a frame with a subId still reaches its subscription below.
      for (const watcher of appearanceWatchers) watcher.receive(frame);
    }
    if (frame.type === "live_view_control_changed") {
      for (const watcher of liveViewControlWatchers) watcher.receive(frame);
      return;
    }
    if (frame.type === "notification_dismissed") {
      if (notificationDismissedWatchers.size > 0) {
        for (const watcher of notificationDismissedWatchers) watcher.receive(frame);
      } else if (!hadNotificationDismissedWatcher) {
        if (earlyNotificationDismissals.length >= MAX_EARLY_NOTIFICATION_DISMISSALS) {
          earlyNotificationDismissals.shift();
          earlyNotificationDismissalsOverflowed = true;
        }
        earlyNotificationDismissals.push(frame);
      }
      return;
    }
    if (frame.type === "phone_alert") {
      if (phoneAlertWatchers.size > 0) {
        for (const watcher of phoneAlertWatchers) watcher.receive(frame);
      } else if (!hadPhoneAlertWatcher) {
        if (earlyPhoneAlerts.length >= MAX_EARLY_NOTIFICATION_DISMISSALS) earlyPhoneAlerts.shift();
        earlyPhoneAlerts.push(frame);
      }
      return;
    }
    if ("reqId" in frame && typeof frame.reqId === "string") {
      if (frame.type === "command_result" || frame.type === "error") activeBotWrites.delete(frame.reqId);
      requests.get(frame.reqId)?.receive(frame);
    }
    if ("subId" in frame && typeof frame.subId === "string") {
      pendingSubscriptions.delete(frame.subId);
      subscriptions.get(frame.subId)?.receive(frame);
    }
  };
  const onClose = (event: Socket.WebSocketEvent) => finish(new Goat2WireClosedError({ code: event.code ?? 1006, reason: event.reason ?? "" }));
  const onError = () => finish(new Goat2WireClosedError({ code: 1006, reason: "Socket error" }));
  socket.addEventListener("message", onMessage); socket.addEventListener("close", onClose); socket.addEventListener("error", onError);
  activitySocket.addEventListener("activity", onActivity);
  watchdog.start();
  if (socket.readyState >= 2) finish(new Goat2WireClosedError({ code: 1006, reason: "Socket already closed" }));
  const hello = Effect.callback<PhoneHello, Failure>(resume => {
    const greeting = handshake.hello();
    if (firstError) resume(Effect.fail(firstError)); else if (greeting) resume(Effect.succeed(greeting)); else if (closedError) resume(Effect.fail(closedError));
    else { const cb = (v: PhoneHello | Failure) => resume(v instanceof Goat2WireError || v instanceof Goat2WireClosedError ? Effect.fail(v) : Effect.succeed(v)); helloWaiters.add(cb); return Effect.sync(() => { helloWaiters.delete(cb); }); }
  });
  const closed = Effect.callback<never, Goat2WireClosedError>(resume => {
    if (closedError) resume(Effect.fail(closedError)); else { const cb = (v: Goat2WireClosedError) => resume(Effect.fail(v)); closeWaiters.add(cb); return Effect.sync(() => { closeWaiters.delete(cb); }); }
  });
  const send = (frame: ClientFrame) => Effect.flatMap(hello, () => Effect.suspend(() => {
    const scoped = scopeRemoteThreadCommand(frame, self ?? undefined);
    if (scoped instanceof Goat2CommandError) return Effect.fail(new Goat2WireError({ message: scoped.message }));
    const e = sendNow(scoped as ClientFrame); return e ? Effect.fail(e) : Effect.void;
  }));
  // Never automatically resend a command whose result is unknown; it may already have taken effect.
  const command = (
    raw: CommandBody | Omit<Extract<ClientFrame, { type: "subscribe_board" | "unsubscribe_board" }>, "reqId">,
    options?: {
      clientRequestId?: string;
      omitClientRequestId?: boolean;
      onProgress?: (frame: Extract<HostFrame, { type: "git_action_progress" }>) => void;
    },
  ) => Effect.flatMap(hello, () => Effect.callback<Extract<HostFrame, { type: "command_result" }>["value"], Failure | Goat2CommandError | Goat2ResultUnknownError>(resume => {
    if ((raw.type === "subscribe_board" || raw.type === "unsubscribe_board" || raw.type === "board_action") && raw.machine && !remoteBoard()) {
      resume(Effect.fail(new Goat2CommandError({ code: "unavailable", reason: "remote_outdated", message: "This host cannot forward boards." })));
      return;
    }
    const scoped = scopeRemoteThreadCommand(raw, self ?? undefined);
    if (scoped instanceof Goat2CommandError) { resume(Effect.fail(scoped)); return; }
    const body = scoped;
    const reqId = newId();
    requests.set(reqId, { receive: frame => {
      if (frame.type === "git_action_progress") { options?.onProgress?.(frame); return; }
      if (frame.type !== "command_result" && frame.type !== "error") return;
      requests.delete(reqId);
      if (frame.type === "error") return resume(Effect.fail(new Goat2CommandError({ code: frame.code, reason: frame.code, message: frame.message })));
      if (frame.ok) resume(Effect.succeed(frame.value));
      else if (frame.error) resume(Effect.fail(new Goat2CommandError(frame.error)));
      else resume(Effect.fail(new Goat2WireError({ message: "Command failure has no error" })));
    }, close: e => resume(Effect.fail(new Goat2ResultUnknownError({ code: e.code, reason: e.reason }))) });
    switch (body.type) {
      case "create_bot": case "update_bot": case "archive_bot": case "restore_bot": case "bot_chat_tab":
        activeBotWrites.add(reqId);
        botWriteRevision++;
    }
    const error = sendNow({ ...body, reqId, ...(options?.omitClientRequestId ? {} : { clientRequestId: options?.clientRequestId ?? newId() }) } as ClientFrame);
    if (error) { activeBotWrites.delete(reqId); requests.delete(reqId); resume(Effect.fail(error)); }
    return Effect.sync(() => { requests.delete(reqId); });
  }));
  const read = (body: ReadBody) => Effect.flatMap(hello, () => Effect.callback<HostFrame, Failure | Goat2ReadError>(resume => {
    const scoped = scopeRemoteThreadCommand(body, self ?? undefined);
    if (scoped instanceof Goat2CommandError) { resume(Effect.fail(new Goat2ReadError({ code: scoped.reason, message: scoped.message }))); return; }
    const reqId = newId();
    requests.set(reqId, { receive: frame => {
      if (frame.type === "error") { requests.delete(reqId); resume(Effect.fail(new Goat2ReadError({ code: frame.code, message: frame.message }))); }
      else if (frame.type === (body.type === "read_page" ? "page" : body.type)) { requests.delete(reqId); resume(Effect.succeed(frame)); }
    }, close: e => resume(Effect.fail(e)) });
    const error = sendNow({ ...scoped, reqId } as ClientFrame);
    if (error) { requests.delete(reqId); resume(Effect.fail(error)); }
    return Effect.sync(() => { requests.delete(reqId); });
  }));
  // query_usage: the connected host's own ledger, or (machine / fleet, only while host_status.remoteUsageLedger is
  // true) another machine's or the fleet's merged ledger with its scope report. Answers with the command value.
  const queryUsageValue = (body: { readonly refresh?: boolean; readonly machine?: MachineRef; readonly fleet?: true }) =>
    Effect.flatMap(hello, () =>
      Effect.callback<unknown, Failure | Goat2CommandError>((resume) => {
        const reqId = newId();
        requests.set(reqId, {
          receive: (frame) => {
            if (frame.type !== "command_result" && frame.type !== "error") return;
            requests.delete(reqId);
            if (frame.type === "error") {
              resume(Effect.fail(new Goat2CommandError({ code: frame.code, reason: frame.code, message: frame.message })));
            } else if (frame.ok) {
              resume(Effect.succeed(frame.value));
            } else if (frame.error) {
              resume(Effect.fail(new Goat2CommandError(frame.error)));
            } else {
              resume(Effect.fail(new Goat2WireError({ message: "Usage query failure has no error" })));
            }
          },
          close: (e) => resume(Effect.fail(e)),
        });
        const error = sendNow({ type: "query_usage", reqId, ...body });
        if (error) {
          requests.delete(reqId);
          resume(Effect.fail(error));
        }
        return Effect.sync(() => {
          requests.delete(reqId);
        });
      }),
    );
  const queryUsage = (options?: { readonly refresh?: boolean }) =>
    Effect.flatMap(
      queryUsageValue(options?.refresh !== undefined ? { refresh: options.refresh } : {}),
      (value) => {
        // No ledger reads as a host without query_usage (the caller falls back to cards); a ledger the Usage
        // page could not read fails the read (@goat2/client usageLedger.ts), so its rows are never summed.
        const raw: unknown = (value as { readonly usageLedger?: unknown } | null | undefined)?.usageLedger;
        const ledger = raw == null ? null : parseUsageLedgerSnapshot(raw);
        return raw != null && ledger === null
          ? Effect.fail(new Goat2WireError({ message: "The host sent a malformed usage ledger." }))
          : Effect.succeed<UsageLedgerSnapshot | null>(ledger);
      },
    );
  /** query_usage with machine or fleet: the raw command value (the caller checks remoteUsageLedger and parses it). */
  const queryScopedUsage = (
    target: { readonly machine: MachineRef } | { readonly fleet: true },
    options?: { readonly refresh?: boolean },
  ) =>
    queryUsageValue({
      ...(options?.refresh === true ? { refresh: true } : {}),
      ...("machine" in target ? { machine: { nodeId: target.machine.nodeId, name: target.machine.name } } : { fleet: true as const }),
    });
  const liveViewInput = (body: {
    readonly threadId: string;
    readonly machine?: MachineRef;
    readonly surface: PreviewFrameSurface;
    readonly tabId?: string;
    readonly event: LiveViewInputEvent;
  }) =>
    Effect.flatMap(hello, () =>
      Effect.callback<LiveViewInputAck | null, Failure | Goat2CommandError>((resume) => {
        const scoped = scopeRemoteThreadCommand(
          { type: "live_view_input", ...body },
          self ?? undefined,
        );
        if (scoped instanceof Goat2CommandError) {
          resume(Effect.fail(scoped));
          return;
        }
        const reqId = newId();
        requests.set(reqId, {
          receive: (frame) => {
            if (frame.type !== "command_result" && frame.type !== "error") return;
            requests.delete(reqId);
            if (frame.type === "error") {
              resume(
                Effect.fail(
                  new Goat2CommandError({
                    code: frame.code,
                    reason: frame.code,
                    message: frame.message,
                  }),
                ),
              );
              return;
            }
            if (frame.ok) {
              resume(Effect.succeed(frame.value?.liveViewInput ?? null));
            } else if (frame.error) {
              resume(Effect.fail(new Goat2CommandError(frame.error)));
            } else {
              resume(
                Effect.fail(new Goat2WireError({ message: "Live view input failure has no error" })),
              );
            }
          },
          close: (e) => resume(Effect.fail(e)),
        });
        const error = sendNow({ ...scoped, reqId } as ClientFrame);
        if (error) {
          requests.delete(reqId);
          resume(Effect.fail(error));
        }
        return Effect.sync(() => {
          requests.delete(reqId);
        });
      }),
    );
  // Optional synchronous observer for ordering across independent subscription queues.
  const subscribe = (
    body: SubscribeBody, observe?: (frame: HostFrame | null) => void, cards?: CardsBotAnswer,
  ) => Stream.callback<HostFrame, Failure | Goat2SubscriptionError>(queue => Effect.gen(function*() {
    yield* hello;
    const scoped = scopeRemoteThreadCommand(body, self ?? undefined);
    if (scoped instanceof Goat2CommandError) return yield* Effect.fail(new Goat2SubscriptionError({ code: scoped.reason, message: scoped.message }));
    let subId = newId();
    yield* Effect.acquireRelease(Effect.sync(() => {
      const subscriber: Subscriber = { receive: frame => {
        observe?.(frame);
        if (cards?.closed && !cards.resume && frame.type !== "error") {
          // Stop ingress immediately even if a rejected burst outruns the consumer.
          subscriptions.delete(subId);
          Queue.endUnsafe(queue);
          return;
        }
        if (frame.type === "error" && !(body.type === "subscribe_thread" && frame.code === "owner_stream_lagged")) { subscriptions.delete(subId); Queue.failCauseUnsafe(queue, Cause.fail(new Goat2SubscriptionError({ code: frame.code, message: frame.message }))); }
        else Queue.offerUnsafe(queue, frame);
      }, close: e => { observe?.(null); Queue.failCauseUnsafe(queue, Cause.fail(e)); } };
      subscriptions.set(subId, subscriber);
      if (cards && body.type === "subscribe_cards") {
        // A validated successor takes over the existing shell's queue and scope.
        // The old id stops routing before any frame from the successor is applied.
        cards.binding = {
          id: subId, transferred: false,
          replace(next, frames) {
            const binding = next.binding;
            if (closedError || !binding || binding.transferred || !subscriptions.has(binding.id) ||
              subscriptions.get(subId) !== subscriber || binding.id === subId) return false;
            const previous = subId;
            subscriptions.delete(previous);
            binding.transferred = true;
            subId = binding.id;
            this.id = subId;
            subscriptions.set(subId, subscriber);
            cards.beginReplacement();
            for (const frame of frames) subscriber.receive(frame);
            sendNow({ type: "unsubscribe", subId: previous });
            return true;
          },
        };
      }
    }), () => Effect.sync(() => {
      if (cards?.binding?.transferred) return;
      if (cards) delete cards.binding;
      observe?.(null);
      pendingSubscriptions.delete(subId);
      subscriptions.delete(subId);
      if (!closedError) sendNow({ type: "unsubscribe", subId });
    }));
    pendingSubscriptions.add(subId);
    const e = sendNow({ ...scoped, subId } as ClientFrame);
    if (e) { pendingSubscriptions.delete(subId); return yield* Effect.fail(e); }
  }), { bufferSize: Infinity });
  /**
   * One round trip to the host: subscribes to host status and settles on the host's first answer
   * for that subscription (the status or an error both prove the host is reading this socket),
   * then unsubscribes. A socket the OS killed in background never answers; callers bound it.
   */
  const probe = Effect.flatMap(hello, () => Effect.callback<void, Failure>(resume => {
    const subId = newId();
    const settle = () => { subscriptions.delete(subId); pendingSubscriptions.delete(subId); };
    subscriptions.set(subId, {
      receive: frame => { settle(); if (frame.type !== "error") sendNow({ type: "unsubscribe", subId }); resume(Effect.void); },
      close: e => { settle(); resume(Effect.fail(e)); },
    });
    pendingSubscriptions.add(subId);
    const error = sendNow({ type: "subscribe_host_status", subId });
    if (error) {
      settle();
      // A socket that reports open but cannot send is dead: close it now so the session ends and
      // reconnects, instead of waiting for the silence watchdog.
      if (!closedError && socket.readyState === 1) {
        finish(new Goat2WireClosedError({ code: 4000, reason: "probe could not be sent" }));
        socket.close(4000, "probe could not be sent");
      }
      resume(Effect.fail(error));
    }
    return Effect.sync(() => { if (subscriptions.delete(subId)) { pendingSubscriptions.delete(subId); if (!closedError) sendNow({ type: "unsubscribe", subId }); } });
  }));
  const onComputerUseState = (listener: (frame: ComputerUseStateFrame) => void): (() => void) => {
    if (latestComputerUseState) listener(latestComputerUseState);
    if (closedError) return () => {};
    const watcher: ComputerUseStateWatcher = { receive: listener, close: () => {} };
    computerUseStateWatchers.add(watcher);
    return () => { computerUseStateWatchers.delete(watcher); };
  };
  const computerUseStates = Stream.callback<ComputerUseStateFrame, Failure>(queue => Effect.gen(function*() {
    yield* hello;
    if (closedError) return yield* Effect.fail(firstError ?? closedError);
    const watcher: ComputerUseStateWatcher = {
      receive: frame => { Queue.offerUnsafe(queue, frame); },
      close: e => { Queue.failCauseUnsafe(queue, Cause.fail(e)); },
    };
    yield* Effect.acquireRelease(
      Effect.sync(() => {
        computerUseStateWatchers.add(watcher);
        if (latestComputerUseState) Queue.offerUnsafe(queue, latestComputerUseState);
      }),
      () => Effect.sync(() => { computerUseStateWatchers.delete(watcher); }),
    );
  }), { bufferSize: Infinity });
  // The host's appearance pushes (appearance_updated) from now on; read the current value with read_appearance.
  const appearanceUpdates = Stream.callback<AppearanceUpdatedFrame, Failure>(queue => Effect.gen(function*() {
    yield* hello;
    if (closedError) return yield* Effect.fail(firstError ?? closedError);
    const watcher: AppearanceWatcher = {
      receive: frame => { Queue.offerUnsafe(queue, frame); },
      close: e => { Queue.failCauseUnsafe(queue, Cause.fail(e)); },
    };
    yield* Effect.acquireRelease(
      Effect.sync(() => { appearanceWatchers.add(watcher); }),
      () => Effect.sync(() => { appearanceWatchers.delete(watcher); }),
    );
  }), { bufferSize: Infinity });
  // Every appearance push to `receive` from now on; `close` hears the wire end. Returns the unsubscribe.
  const onAppearanceUpdate = (
    receive: (frame: AppearanceUpdatedFrame) => void,
    close: (error: Goat2WireClosedError) => void,
  ): (() => void) => {
    if (closedError) {
      close(closedError);
      return () => {};
    }
    const watcher: AppearanceWatcher = { receive, close };
    appearanceWatchers.add(watcher);
    return () => { appearanceWatchers.delete(watcher); };
  };
  // Resolves once a host_status advertises appearanceReview (never times out: an older host simply never does);
  // fails when the wire closes first.
  const appearanceReady = Effect.callback<void, Failure>(resume => {
    if (closedError) return resume(Effect.fail(firstError ?? closedError));
    if (appearanceReview) return resume(Effect.void);
    const waiter = () => resume(closedError ? Effect.fail(firstError ?? closedError) : Effect.void);
    appearanceReadyWaiters.add(waiter);
    return Effect.sync(() => { appearanceReadyWaiters.delete(waiter); });
  });
  const liveViewControlChanges = Stream.callback<LiveViewControlChangedFrame, Failure>(queue => Effect.gen(function*() {
    yield* hello;
    if (closedError) return yield* Effect.fail(firstError ?? closedError);
    const watcher: LiveViewControlWatcher = {
      receive: frame => { Queue.offerUnsafe(queue, frame); },
      close: e => { Queue.failCauseUnsafe(queue, Cause.fail(e)); },
    };
    yield* Effect.acquireRelease(
      Effect.sync(() => { liveViewControlWatchers.add(watcher); }),
      () => Effect.sync(() => { liveViewControlWatchers.delete(watcher); }),
    );
  }), { bufferSize: Infinity });
  const notificationDismissals = Stream.callback<NotificationDismissedFrame, Failure>(queue => Effect.gen(function*() {
    yield* hello;
    if (closedError) return yield* Effect.fail(firstError ?? closedError);
    const watcher: NotificationDismissedWatcher = {
      receive: frame => { Queue.offerUnsafe(queue, frame); },
      close: e => { Queue.failCauseUnsafe(queue, Cause.fail(e)); },
    };
    yield* Effect.acquireRelease(
      Effect.sync(() => {
        hadNotificationDismissedWatcher = true;
        notificationDismissedWatchers.add(watcher);
        if (earlyNotificationDismissals.length > 0) {
          for (const buffered of earlyNotificationDismissals) Queue.offerUnsafe(queue, buffered);
          earlyNotificationDismissals.length = 0;
        }
      }),
      () => Effect.sync(() => { notificationDismissedWatchers.delete(watcher); }),
    );
  }), { bufferSize: Infinity });
  const phoneAlerts = Stream.callback<PhoneAlertFrame, Failure>(queue => Effect.gen(function*() {
    yield* hello;
    if (closedError) return yield* Effect.fail(firstError ?? closedError);
    const watcher: PhoneAlertWatcher = {
      receive: frame => { Queue.offerUnsafe(queue, frame); },
      close: e => { Queue.failCauseUnsafe(queue, Cause.fail(e)); },
    };
    yield* Effect.acquireRelease(
      Effect.sync(() => {
        hadPhoneAlertWatcher = true;
        phoneAlertWatchers.add(watcher);
        for (const buffered of earlyPhoneAlerts) Queue.offerUnsafe(queue, buffered);
        earlyPhoneAlerts.length = 0;
      }),
      () => Effect.sync(() => { phoneAlertWatchers.delete(watcher); }),
    );
  }), { bufferSize: Infinity });
  // host_status.mobileRoutineCrud once this session has a status: a read right after hello waits for
  // the first status (bounded) instead of answering null for good; null on close or no status.
  const awaitMobileRoutineCrud = () => Effect.callback<boolean | null>(resume => {
    if (closedError) return resume(Effect.succeed(null));
    if (receivedHostStatus) return resume(Effect.succeed(mobileRoutineCrud));
    const finishWait = () => {
      clearTimeout(deadline);
      statusWaiters.delete(finishWait);
      resume(Effect.succeed(closedError ? null : mobileRoutineCrud));
    };
    const deadline = setTimeout(finishWait, 10_000);
    statusWaiters.add(finishWait);
    return Effect.sync(() => { clearTimeout(deadline); statusWaiters.delete(finishWait); });
  });
  const awaitPullRequestMethod = (method: string) => Effect.callback<boolean, Failure | Goat2HostStatusTimeoutError>(resume => {
    if (closedError) return resume(Effect.fail(closedError));
    if (receivedHostStatus) return resume(Effect.succeed(flags.pullRequestMethods.has(method)));
    // An unanswered status is unknown, not an unsupported method; retry on this session after
    // the bounded wait. A received old-host status without the list proves non-support.
    const finishWait = () => {
      clearTimeout(deadline);
      statusWaiters.delete(finishWait);
      resume(closedError ? Effect.fail(closedError) : receivedHostStatus
        ? Effect.succeed(flags.pullRequestMethods.has(method))
        : Effect.fail(new Goat2HostStatusTimeoutError()));
    };
    const deadline = setTimeout(finishWait, 2_000);
    statusWaiters.add(finishWait);
    return Effect.sync(() => { clearTimeout(deadline); statusWaiters.delete(finishWait); });
  });
  const consumeNotificationDismissalsOverflow = (): boolean => {
    const overflowed = earlyNotificationDismissalsOverflowed;
    earlyNotificationDismissalsOverflowed = false;
    return overflowed;
  };
  const onBoardUpdate = (id: string, receive: (update: Extract<HostFrame, { type: "board_update" }>["update"]) => void, close: (error: Goat2WireClosedError) => void, machine?: MachineRef) => {
    const boardId = threadKey(id, machine);
    const watcher = { receive, close };
    if (closedError) { close(closedError); return () => false; }
    const watchers = boardWatchers.get(boardId) ?? new Set();
    watchers.add(watcher); boardWatchers.set(boardId, watchers);
    return () => { if (!watchers.delete(watcher)) return false; if (!watchers.size) { boardWatchers.delete(boardId); return true; } return false; };
  };
  const hasBoardWatchers = (boardId: string, machine?: MachineRef) => (boardWatchers.get(threadKey(boardId, machine))?.size ?? 0) > 0;
  const wireObject = { hello, closed, command, read, queryUsage, queryScopedUsage, liveViewInput, subscribe, probe, send, remoteBoard, remoteBoardChanges, onBoardUpdate, hasBoardWatchers, isClosed: () => !!closedError, onComputerUseState, computerUseStates, appearanceUpdates, onAppearanceUpdate, appearanceReady, appearanceReview: () => appearanceReview, liveViewControlChanges, notificationDismissals, phoneAlerts, consumeNotificationDismissalsOverflow, get notificationDismissalsOverflowed() { return earlyNotificationDismissalsOverflowed; }, hostNodeId: options.hostNodeId, remoteMarkRead: () => flags.remoteCaps?.remoteMarkRead ?? null, remoteThreadCommands: () => flags.remoteCaps?.remoteThreadCommands ?? null, remoteThreadWorkspace: () => flags.remoteCaps?.remoteThreadWorkspace ?? null, remoteRemoveWorktree: () => flags.remoteCaps?.remoteRemoveWorktree ?? null, remoteMergeAndReceipts: () => flags.remoteCaps?.remoteMergeAndReceipts ?? null, remoteSecretAnswers: () => flags.remoteCaps?.remoteSecretAnswers ?? null, remoteAssets: () => flags.remoteCaps?.remoteAssets ?? null, remoteSkills: () => flags.remoteCaps?.remoteSkills ?? null, remotePreview: () => flags.remoteCaps?.remotePreview ?? null, remoteSideChatFork: () => flags.remoteCaps?.remoteSideChatFork ?? null, remoteMoreThreadCommands: () => flags.remoteCaps?.remoteMoreThreadCommands ?? null, remoteComputerUse: () => flags.remoteCaps?.remoteComputerUse ?? null, remoteMemory: () => flags.remoteCaps?.remoteMemory ?? null, remoteArtifacts: () => flags.remoteCaps?.remoteArtifacts ?? null, remoteWorktreeScripts: () => flags.remoteCaps?.remoteWorktreeScripts ?? null, botModelPolicy: () => flags.botModelPolicySupported, slackChannel: () => flags.slackChannelSupported, botChannels: () => botChannelsSupported, fleetUsage: () => flags.fleetUsageSupported, remoteDeleteArchive: () => flags.remoteCaps?.remoteDeleteArchive ?? null, remotePanels: () => flags.remoteCaps?.remotePanels ?? null, remoteCapabilities: () => flags.remoteCaps, softDeleteReceipts: () => flags.softDeleteReceipts, mobileRoutineCrud: () => mobileRoutineCrud, awaitMobileRoutineCrud, lanConnections: () => lanConnections, vcsLiveStatus: () => flags.vcsLiveStatusSupported, threadPrTracking: () => flags.threadPrTrackingSupported, supportsPullRequestMethod: (method: string) => flags.pullRequestMethods.has(method), awaitPullRequestMethod, get computerUseState() { return latestComputerUseState; }, get inboundFrames() { return count; }, get awaitingReply() { return !closedError && (requests.size > 0 || pendingSubscriptions.size > 0); }, get responsive() { return !closedError && watchdog.responsive(); }, expireIfSilent: () => { if (!closedError && !watchdog.responsive()) expireSilent(); }, dispose: () => {
    finish(new Goat2WireClosedError({ code: 1000, reason: "Scope closed" }));
    socket.removeEventListener("message", onMessage); socket.removeEventListener("close", onClose); socket.removeEventListener("error", onError);
    activitySocket.removeEventListener("activity", onActivity); socket.close(1000);
  }, get botWriteRevision() { return activeBotWrites.size ? null : botWriteRevision; } };
  self = wireObject;
  return wireObject;
}), wire => Effect.sync(wire.dispose));

/**
 * Every command naming a remote thread ('goat2-remote:<node>:<thread>') goes through REMOTE_THREAD_OPS, shared with the
 * web client: a frame the host forwards leaves with the thread's own id and machine (whatever method built it), any
 * other one is refused here with the reason, so it never reaches the paired host as a foreign id (which refuses it, or
 * for a cwd-scoped frame acts on the paired host's own folder).
 */
const REMOTE_PANEL_TYPES = new Set([
  "workspace_list_entries", "workspace_read_file", "workspace_write_file", "workspace_create_directory", "workspace_git_status",
  "workspace_search_entries", "workspace_search_contents", "subscribe_workspace", "terminal_open",
  "terminal_list", "terminal_close", "terminal_clear", "terminal_restart", "terminal_input", "terminal_resize",
  "subscribe_terminal", "vcs_commits", "vcs_diff", "vcs_patch", "list_refs", "git_status", "git_run_action", "git_pull",
  "git_create_branch", "git_checkout_branch", "git_delete_branch", "forge_providers", "pull_request_list",
  "pull_request_run_action",
  "pull_request_update",
  "pull_request_comment",
  "pull_request_update_comment",
  "pull_request_submit_review",
  "pull_request_reply_thread",
  "pull_request_set_thread_resolution",
  "pull_request_set_reaction",
  "pull_request_request_reviewers",
  "pull_request_set_labels",
  "pull_request_capabilities",
  "pull_request_reviewer_candidates",
  "pull_request_label_candidates",
  "pull_request_get", "thread_pull_request", "subscribe_pull_request",
]);

/**
 * What the wire's latest host status says about each forwarded remote op: every remote* flag
 * (@goat2/client extractRemoteHostCapabilities), the same set the web client passes to remoteThreadOp. Undefined before
 * a status, after close, or without a wire (every gated op then reads as unsupported).
 */
export function remoteHostCapabilities(wire?: object): RemoteHostCapabilities | undefined {
  return (wire as { readonly remoteCapabilities?: () => RemoteHostCapabilities | null } | undefined)?.remoteCapabilities?.() ?? undefined;
}

export function scopeRemoteThreadCommand<T extends { readonly type: string }>(body: T, wire?: object): T | Goat2CommandError {
  const address = body as { readonly threadId?: string; readonly targetThreadId?: string; readonly machine?: MachineRef };
  if (typeof address.threadId !== "string") return body;
  const source = wireThread(address.threadId, wire);
  const machine = address.machine ?? source.machine;
  if (body.type === "memory_turn_receipt" && source.machine && source.machine.nodeId !== machine?.nodeId) {
    return new Goat2CommandError({ code: "failed_precondition", reason: "conflicting_machine",
      message: "The memory receipt must be read from its thread’s machine." });
  }
  if (body.type === "merge_back" && typeof address.targetThreadId === "string") {
    const target = decodeRemoteMachineThreadId(address.targetThreadId);
    if ((target && target.nodeId !== machine?.nodeId) ||
        (source.machine && source.machine.nodeId !== machine?.nodeId)) {
      return new Goat2CommandError({ code: "failed_precondition", reason: "cross_machine_merge",
        message: "Merge-back requires the fork and its origin to be on the same machine." });
    }
    if (target) body = { ...body, targetThreadId: target.threadId };
  }
  if (!source.machine && !(machine && (body.type === "merge_back" || body.type === "memory_turn_receipt"))) return body;
  const target = { threadId: source.threadId, machine };
  if (REMOTE_PANEL_TYPES.has(body.type) && (wire as { remotePanels?: () => boolean | null } | undefined)?.remotePanels?.() !== true) {
    return new Goat2CommandError({ code: "failed_precondition", reason: "remote_unsupported", message: `Update GOAT 2 on the paired host to use panels on ${target.machine?.name ?? "the remote machine"}.` });
  }
  const op = remoteThreadOp(body.type, remoteHostCapabilities(wire));
  if (op?.remote === "owner") {
    const explicit = (body as { readonly machine?: unknown }).machine;
    return { ...body, threadId: target.threadId, ...(explicit ? {} : { machine: target.machine }) } as T;
  }
  const machineName = target.machine?.name || target.machine?.nodeId || "another machine";
  return new Goat2CommandError({
    code: "failed_precondition",
    reason: "remote_unsupported",
    message: op?.remote === "unsupported" ? remoteThreadOpRefusal(op, machineName) : "This action is unavailable on a remote thread.",
  });
}

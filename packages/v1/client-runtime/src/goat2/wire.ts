import { Cause, Data, Effect, Queue, Stream } from "effect";
import type * as Socket from "effect/socket/Socket";
import {
  HOST_FRAME_MAX_BYTES,
  type LiveViewInputAck,
  type LiveViewInputEvent,
  type MachineRef,
  type PreviewFrameSurface,
  type UsageLedgerSnapshot,
} from "@goat2/contracts-rs";
import { decodePhoneHello } from "./frames.ts";
import { ConnectionTransientError } from "../connection/model.ts";
import { utf8ByteLength } from "@goat2/client";
import { decodeRemoteMachineThreadId, wireThread } from "./remoteThreadIdentity.ts";
import { hostStatusBotModelPolicy, remoteThreadOp, remoteThreadOpRefusal } from "@goat2/contracts-rs";
import type { ClientFrame, HostFrame, DecodedPhoneHello as PhoneHello, CommandBody, ReadBody, SubscribeBody } from "./frames.ts";

export const PHONE_WIRE_PROTOCOL_VERSION = 1;
// WS_MAX_CLIENT_MESSAGE_BYTES in crates/goat2-contracts/src/limits.rs is not generated in TS.
const CLIENT_FRAME_MAX_BYTES = 8 * 1024 * 1024;
export class Goat2WireClosedError extends Data.TaggedError("Goat2WireClosedError")<{ code: number; reason: string }> {}
export class Goat2WireError extends Data.TaggedError("Goat2WireError")<{ message: string; kind?: "protocol" | "unsupported_version" }> {}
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

// Recognized host variants; unknown types are counted but never dispatched.
// Every HostFrame variant must be listed: a missing key is a type error (an unlisted frame type is
// counted as unknown and never dispatched). phone_hello is the handshake, handled before dispatch.
const HOST_TYPE_FLAGS: Record<Exclude<HostFrame["type"], "phone_hello">, true> = {
  agent_cursor: true,
  browser_tab_owner: true,
  browser_tab_owners_caught_up: true,
  appearance_updated: true,
  artifact_updated: true,
  attention: true,
  bot_changed: true,
  bot_proposal_changed: true,
  bot_removed: true,
  bot_work_changed: true,
  card_changed: true,
  card_removed: true,
  cards_caught_up: true,
  cards_changed: true,
  cards_reset: true,
  close_permission_guide: true,
  command_result: true,
  computer_use_state: true,
  error: true,
  fleet: true,
  fleet_delta: true,
  fleet_summary: true,
  fleet_usage: true,
  fleet_usage_delta: true,
  git_action_progress: true,
  host_status: true,
  inbox: true,
  item_started: true,
  keybindings_updated: true,
  launch_fold: true,
  live_view_control_changed: true,
  memory_status: true,
  mesh_hello: true,
  page: true,
  phone_pairing: true,
  phone_pairing_ended: true,
  phones: true,
  ping: true,
  preview_frame: true,
  project_clones: true,
  projects: true,
  providers: true,
  pull_request_changed: true,
  pull_request_refreshes: true,
  screen_tab_cancel: true,
  screen_tab_request: true,
  settings: true,
  show_permission_guide: true,
  storage_cleanup_report: true,
  storage_cleanup_run: true,
  terminal_exited: true,
  terminal_output: true,
  terminal_resized: true,
  text_append: true,
  thread_caught_up: true,
  thread_event: true,
  thread_event_batch: true,
  thread_reset: true,
  thread_usage: true,
  usage: true,
  vcs_branch_changed: true,
  vcs_commits: true,
  vcs_diff: true,
  vcs_diff_file_contents: true,
  vcs_patch: true,
  vcs_status_changed: true,
  workspace_changed: true,
  workspace_watching: true,
};
export const HOST_TYPES: ReadonlySet<string> = new Set(Object.keys(HOST_TYPE_FLAGS));
export type ComputerUseStateFrame = Extract<HostFrame, { type: "computer_use_state" }>;
export type LiveViewControlChangedFrame = Extract<HostFrame, { type: "live_view_control_changed" }>;
type Failure = Goat2WireError | Goat2WireClosedError;
type Request = { receive: (frame: HostFrame) => void; close: (error: Goat2WireClosedError) => void };
type Subscriber = { receive: (frame: HostFrame) => void; close: (error: Goat2WireClosedError) => void };
type ComputerUseStateWatcher = { receive: (frame: ComputerUseStateFrame) => void; close: (error: Goat2WireClosedError) => void };
type LiveViewControlWatcher = { receive: (frame: LiveViewControlChangedFrame) => void; close: (error: Goat2WireClosedError) => void };
// Hermes has no global crypto; the mobile session passes expo-crypto's randomUUID as newId.
const uuid = () => {
  if (typeof globalThis.crypto?.randomUUID === "function") return globalThis.crypto.randomUUID();
  const b = globalThis.crypto.getRandomValues(new Uint8Array(16));
  b[6] = (b[6]! & 15) | 64; b[8] = (b[8]! & 63) | 128;
  const s = Array.from(b, x => x.toString(16).padStart(2, "0")).join("");
  return `${s.slice(0,8)}-${s.slice(8,12)}-${s.slice(12,16)}-${s.slice(16,20)}-${s.slice(20)}`;
};

/** Scoped phone frame session. Correlation follows apps/web/src/host/client.ts; no reconnect or retries. */
// The host emits a ping every 30s (goat2-contracts/src/limits.rs PING_INTERVAL_SECS) and waits
// 3x (90s) before dropping a silent peer; match that 90s ceiling here so cellular handovers do
// not tear down healthy Pen sockets (unanswered requests still trigger the 2.5s watchdog).
export const HOST_SILENCE_TIMEOUT_MS = 90_000;
// Every UTF-16 code unit encodes to at most 3 UTF-8 bytes, so data.length * 3 <= limit
// proves the frame fits in O(1) without scanning every character on Hermes.
export const exceedsHostFrameLimit = (data: string) =>
  data.length * 3 > HOST_FRAME_MAX_BYTES &&
  (data.length > HOST_FRAME_MAX_BYTES || utf8ByteLength(data, HOST_FRAME_MAX_BYTES) > HOST_FRAME_MAX_BYTES);
export const makeGoat2Wire = (socket: Socket.WebSocketLike, options: { readonly newId?: () => string; readonly silenceTimeoutMs?: number; readonly hostNodeId?: string } = {}) => Effect.acquireRelease(Effect.sync(() => {
  // This wire, once built: remote machine names are remembered per wire (remoteThreadIdentity.ts rememberRemoteMachine).
  let self: object | null = null;
  const newId = options.newId ?? uuid;
  const requests = new Map<string, Request>();
  const subscriptions = new Map<string, Subscriber>();
  const computerUseStateWatchers = new Set<ComputerUseStateWatcher>();
  const liveViewControlWatchers = new Set<LiveViewControlWatcher>();
  const pendingSubscriptions = new Set<string>();
  const helloWaiters = new Set<(value: PhoneHello | Failure) => void>();
  const closeWaiters = new Set<(value: Goat2WireClosedError) => void>();
  const statusWaiters = new Set<() => void>();
  let greeting: PhoneHello | undefined;
  let latestComputerUseState: ComputerUseStateFrame | undefined;
  let remoteMarkReadSupported: boolean | null = null;
  let pullRequestMethods = new Set<string>();
  let receivedHostStatus = false;
  /** Host status remoteThreadCommands: the paired host forwards change_thread, queue edits, rename, settle... */
  let remoteThreadCommandsSupported: boolean | null = null;
  /** Host status remoteThreadWorkspace: the paired host forwards workspace operations. */
  let remoteThreadWorkspaceSupported: boolean | null = null;
  let remoteMergeAndReceiptsSupported: boolean | null = null;
  let remoteRemoveWorktreeSupported: boolean | null = null;
  let remoteDeleteArchiveSupported: boolean | null = null;
  let remotePanelsSupported: boolean | null = null;
  let softDeleteReceipts: boolean | null = null;
  let vcsLiveStatusSupported: boolean | null = null;
  /** Host status remoteSecretAnswers: the paired host carries a remote thread's secret answer to its machine. */
  let remoteSecretAnswersSupported: boolean | null = null;
  /** Host status remoteAssets: the paired host serves images and files of a remote thread. */
  let remoteAssetsSupported: boolean | null = null;
  let remoteSkillsSupported: boolean | null = null;
  let remotePreviewSupported: boolean | null = null;
  /** S5c-C1b host_status.botModelPolicy: one-reply model overrides and approved fallbacks; null before a status. */
  let botModelPolicySupported: boolean | null = null;
  /** host_status.slackChannel: the host runs Slack (its phone socket serves it only with the slack_channel capability). */
  let slackChannelSupported: boolean | null = null;
  let closedError: Goat2WireClosedError | undefined;
  let firstError: Goat2WireError | undefined;
  let count = 0;
  let lastInbound = 0;
  const silenceTimeoutMs = options.silenceTimeoutMs ?? HOST_SILENCE_TIMEOUT_MS;
  let timer: ReturnType<typeof setTimeout> | undefined;
  // Coalesced deadline watchdog: inbound frames only bump `lastInbound` (zero per-frame
  // clearTimeout/setTimeout churn); when the timer fires it reschedules once if activity occurred.
  const scheduleWatchdog = (delayMs: number) => {
    if (timer !== undefined) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = undefined;
      if (closedError) return;
      const remaining = lastInbound === 0 ? 0 : lastInbound + silenceTimeoutMs - Date.now();
      if (remaining > 0) {
        scheduleWatchdog(remaining);
        return;
      }
      finish(new Goat2WireClosedError({ code: 4000, reason: "host stopped responding" }));
      socket.close(4000, "host stopped responding");
    }, delayMs);
  };
  const finish = (error: Goat2WireClosedError) => {
    if (closedError) return;
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
    closedError = error;
    remoteMarkReadSupported = null;
    pullRequestMethods.clear();
    for (const waiter of statusWaiters) waiter();
    statusWaiters.clear();
    remoteThreadCommandsSupported = null;
    remoteThreadWorkspaceSupported = null;
    remoteMergeAndReceiptsSupported = null;
    remoteRemoveWorktreeSupported = null;
    remoteDeleteArchiveSupported = null;
    remotePanelsSupported = null;
    softDeleteReceipts = null;
    vcsLiveStatusSupported = null;
    remoteSecretAnswersSupported = null;
    remoteAssetsSupported = null;
    remoteSkillsSupported = null;
    remotePreviewSupported = null;
    botModelPolicySupported = null;
    slackChannelSupported = null;
    for (const cb of helloWaiters) cb(firstError ?? error);
    for (const cb of closeWaiters) cb(error);
    for (const p of requests.values()) p.close(error);
    for (const s of subscriptions.values()) s.close(error);
    for (const w of computerUseStateWatchers) w.close(error);
    for (const w of liveViewControlWatchers) w.close(error);
    requests.clear(); subscriptions.clear(); pendingSubscriptions.clear(); computerUseStateWatchers.clear(); liveViewControlWatchers.clear(); helloWaiters.clear(); closeWaiters.clear();
  };
  const fail = (message: string, kind: "protocol" | "unsupported_version" = "protocol") => {
    firstError = new Goat2WireError({ message, kind });
    finish(new Goat2WireClosedError({ code: 4002, reason: message }));
    socket.close(4002, message.slice(0, 120));
  };
  const sendNow = (frame: ClientFrame): Failure | undefined => {
    if (closedError) return closedError;
    let data: string;
    try { data = JSON.stringify(frame); } catch { return new Goat2WireError({ message: "Cannot serialize frame" }); }
    if (
      data.length * 3 > CLIENT_FRAME_MAX_BYTES &&
      (data.length > CLIENT_FRAME_MAX_BYTES || utf8ByteLength(data, CLIENT_FRAME_MAX_BYTES) > CLIENT_FRAME_MAX_BYTES)
    ) return new Goat2WireError({ message: "Outbound frame exceeds 8 MiB" });
    if (socket.readyState !== 1) return new Goat2WireError({ message: "Socket is not open" });
    try { socket.send(data); } catch { return new Goat2WireError({ message: "Socket send failed" }); }
  };
  const onMessage = (event: Socket.WebSocketEvent) => {
    if (closedError) return;
    lastInbound = Date.now();
    if (typeof event.data !== "string") return fail("Expected text frame");
    if (exceedsHostFrameLimit(event.data)) return fail("Inbound frame exceeds 8 MiB");
    let raw: unknown;
    try { raw = JSON.parse(event.data); } catch { return fail("Invalid JSON frame"); }
    if (!raw || typeof raw !== "object" || Array.isArray(raw) || typeof (raw as { type?: unknown }).type !== "string") return fail("Invalid frame object");
    count++;
    const obj = raw as Record<string, unknown>;
    if (!greeting) {
      greeting = decodePhoneHello(raw);
      if (!greeting) return fail("Expected phone_hello as first frame");
      if (greeting.hello.minProtocolVersion > PHONE_WIRE_PROTOCOL_VERSION) return fail("Unsupported host protocol version", "unsupported_version");
      for (const cb of helloWaiters) cb(greeting);
      helloWaiters.clear(); return;
    }
    if (obj.type === "phone_hello") return fail("Duplicate phone_hello");
    if (!HOST_TYPES.has(obj.type as string)) return;
    const frame = raw as HostFrame;
    if (frame.type === "host_status") {
      remoteMarkReadSupported = frame.remoteMarkRead === true;
      pullRequestMethods = new Set(Array.isArray(frame.pullRequestMethods) ? frame.pullRequestMethods.filter((method): method is string => typeof method === "string") : []);
      receivedHostStatus = true;
      for (const waiter of statusWaiters) waiter();
      statusWaiters.clear();
      remoteThreadCommandsSupported = frame.remoteThreadCommands === true;
      remoteThreadWorkspaceSupported = frame.remoteThreadWorkspace === true;
      remoteMergeAndReceiptsSupported = frame.remoteMergeAndReceipts === true;
      remoteRemoveWorktreeSupported = frame.remoteRemoveWorktree === true;
      remoteDeleteArchiveSupported = frame.remoteDeleteArchive === true;
      remotePanelsSupported = frame.remotePanels === true;
      softDeleteReceipts = typeof frame.softDeleteReceipts === "boolean" ? frame.softDeleteReceipts : null;
      vcsLiveStatusSupported = frame.vcsLiveStatus === true;
      remoteSecretAnswersSupported = frame.remoteSecretAnswers === true;
      remoteAssetsSupported = frame.remoteAssets === true;
      remoteSkillsSupported = frame.remoteSkills === true;
      remotePreviewSupported = frame.remotePreview === true;
      botModelPolicySupported = hostStatusBotModelPolicy(frame);
      slackChannelSupported = frame.slackChannel === true;
    }
    if (frame.type === "ping") { const error = sendNow({ type: "pong", at: frame.at }); if (error) fail("Could not send pong"); return; }
    if (frame.type === "computer_use_state") {
      latestComputerUseState = frame;
      for (const watcher of computerUseStateWatchers) watcher.receive(frame);
      return;
    }
    if (frame.type === "live_view_control_changed") {
      for (const watcher of liveViewControlWatchers) watcher.receive(frame);
      return;
    }
    if ("reqId" in frame && typeof frame.reqId === "string") requests.get(frame.reqId)?.receive(frame);
    if ("subId" in frame && typeof frame.subId === "string") {
      pendingSubscriptions.delete(frame.subId);
      subscriptions.get(frame.subId)?.receive(frame);
    }
  };
  const onClose = (event: Socket.WebSocketEvent) => finish(new Goat2WireClosedError({ code: event.code ?? 1006, reason: event.reason ?? "" }));
  const onError = () => finish(new Goat2WireClosedError({ code: 1006, reason: "Socket error" }));
  socket.addEventListener("message", onMessage); socket.addEventListener("close", onClose); socket.addEventListener("error", onError);
  scheduleWatchdog(silenceTimeoutMs);
  if (socket.readyState >= 2) finish(new Goat2WireClosedError({ code: 1006, reason: "Socket already closed" }));
  const hello = Effect.callback<PhoneHello, Failure>(resume => {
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
    raw: CommandBody,
    options?: {
      clientRequestId?: string;
      onProgress?: (frame: Extract<HostFrame, { type: "git_action_progress" }>) => void;
    },
  ) => Effect.flatMap(hello, () => Effect.callback<Extract<HostFrame, { type: "command_result" }>["value"], Failure | Goat2CommandError | Goat2ResultUnknownError>(resume => {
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
    const error = sendNow({ ...body, reqId, clientRequestId: options?.clientRequestId ?? newId() } as ClientFrame);
    if (error) { requests.delete(reqId); resume(Effect.fail(error)); }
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
  const queryUsage = (options?: { readonly refresh?: boolean }) =>
    Effect.flatMap(hello, () =>
      Effect.callback<UsageLedgerSnapshot | null, Failure | Goat2CommandError>((resume) => {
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
              resume(Effect.succeed(frame.value?.usageLedger ?? null));
            } else if (frame.error) {
              resume(Effect.fail(new Goat2CommandError(frame.error)));
            } else {
              resume(
                Effect.fail(new Goat2WireError({ message: "Usage query failure has no error" })),
              );
            }
          },
          close: (e) => resume(Effect.fail(e)),
        });
        const error = sendNow({
          type: "query_usage",
          reqId,
          ...(options?.refresh !== undefined ? { refresh: options.refresh } : {}),
        });
        if (error) {
          requests.delete(reqId);
          resume(Effect.fail(error));
        }
        return Effect.sync(() => {
          requests.delete(reqId);
        });
      }),
    );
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
  const subscribe = (body: SubscribeBody) => Stream.callback<HostFrame, Failure | Goat2SubscriptionError>(queue => Effect.gen(function*() {
    yield* hello;
    const scoped = scopeRemoteThreadCommand(body, self ?? undefined);
    if (scoped instanceof Goat2CommandError) return yield* Effect.fail(new Goat2SubscriptionError({ code: scoped.reason, message: scoped.message }));
    const subId = newId();
    yield* Effect.acquireRelease(Effect.sync(() => {
      subscriptions.set(subId, { receive: frame => {
        if (frame.type === "error" && !(body.type === "subscribe_thread" && frame.code === "owner_stream_lagged")) { subscriptions.delete(subId); Queue.failCauseUnsafe(queue, Cause.fail(new Goat2SubscriptionError({ code: frame.code, message: frame.message }))); }
        else Queue.offerUnsafe(queue, frame);
      }, close: e => { Queue.failCauseUnsafe(queue, Cause.fail(e)); } });
    }), () => Effect.sync(() => { pendingSubscriptions.delete(subId); subscriptions.delete(subId); if (!closedError) sendNow({ type: "unsubscribe", subId }); }));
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
  const awaitPullRequestMethod = (method: string) => Effect.callback<boolean, Failure | Goat2HostStatusTimeoutError>(resume => {
    if (closedError) return resume(Effect.fail(closedError));
    if (receivedHostStatus) return resume(Effect.succeed(pullRequestMethods.has(method)));
    // An unanswered status is unknown, not an unsupported method; retry on this session after
    // the bounded wait. A received old-host status without the list proves non-support.
    const finishWait = () => {
      clearTimeout(deadline);
      statusWaiters.delete(finishWait);
      resume(closedError ? Effect.fail(closedError) : receivedHostStatus
        ? Effect.succeed(pullRequestMethods.has(method))
        : Effect.fail(new Goat2HostStatusTimeoutError()));
    };
    const deadline = setTimeout(finishWait, 2_000);
    statusWaiters.add(finishWait);
    return Effect.sync(() => { clearTimeout(deadline); statusWaiters.delete(finishWait); });
  });
  const wireObject = { hello, closed, command, read, queryUsage, liveViewInput, subscribe, probe, send, onComputerUseState, computerUseStates, liveViewControlChanges, hostNodeId: options.hostNodeId, remoteMarkRead: () => remoteMarkReadSupported, remoteThreadCommands: () => remoteThreadCommandsSupported, remoteThreadWorkspace: () => remoteThreadWorkspaceSupported, remoteRemoveWorktree: () => remoteRemoveWorktreeSupported, remoteMergeAndReceipts: () => remoteMergeAndReceiptsSupported, remoteSecretAnswers: () => remoteSecretAnswersSupported, remoteAssets: () => remoteAssetsSupported, remoteSkills: () => remoteSkillsSupported, remotePreview: () => remotePreviewSupported, botModelPolicy: () => botModelPolicySupported, slackChannel: () => slackChannelSupported, remoteDeleteArchive: () => remoteDeleteArchiveSupported, remotePanels: () => remotePanelsSupported, softDeleteReceipts: () => softDeleteReceipts, vcsLiveStatus: () => vcsLiveStatusSupported, supportsPullRequestMethod: (method: string) => pullRequestMethods.has(method), awaitPullRequestMethod, get computerUseState() { return latestComputerUseState; }, get inboundFrames() { return count; }, get awaitingReply() { return !closedError && (requests.size > 0 || pendingSubscriptions.size > 0); }, get responsive() { return !closedError && lastInbound > 0 && Date.now() - lastInbound < silenceTimeoutMs; }, dispose: () => {
    finish(new Goat2WireClosedError({ code: 1000, reason: "Scope closed" }));
    socket.removeEventListener("message", onMessage); socket.removeEventListener("close", onClose); socket.removeEventListener("error", onError); socket.close(1000);
  } };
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
  "workspace_list_entries", "workspace_read_file", "workspace_write_file", "workspace_git_status",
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
  const flags = wire as { readonly remoteThreadCommands?: () => boolean | null; readonly remoteThreadWorkspace?: () => boolean | null; readonly remoteRemoveWorktree?: () => boolean | null; readonly remoteMergeAndReceipts?: () => boolean | null; readonly remoteSecretAnswers?: () => boolean | null; readonly remoteAssets?: () => boolean | null; readonly remoteSkills?: () => boolean | null; readonly remotePreview?: () => boolean | null } | undefined;
  const op = remoteThreadOp(body.type, { remoteThreadCommands: flags?.remoteThreadCommands?.() ?? null, remoteThreadWorkspace: flags?.remoteThreadWorkspace?.() ?? null, remoteRemoveWorktree: flags?.remoteRemoveWorktree?.() ?? null, remoteMergeAndReceipts: flags?.remoteMergeAndReceipts?.() ?? null, remoteSecretAnswers: flags?.remoteSecretAnswers?.() ?? null, remoteAssets: flags?.remoteAssets?.() ?? null, remoteSkills: flags?.remoteSkills?.() ?? null, remotePreview: flags?.remotePreview?.() ?? null });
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

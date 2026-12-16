import type {
  LiveV2Capabilities,
  LiveV2ClientFrame,
  LiveV2Phase,
  LiveV2ServerFrame,
  LiveV2Started,
} from "@goat2/contracts-rs";
import type { LiveTimeline } from "@goat2/client/live-transcript";
import type { LiveCallPhase, LiveErrorCause } from "../../state/liveCall";
import { liveNow } from "../../state/liveTimeline";
import { uuidv4 } from "../../lib/uuid";
import { decodeMediaEvent, encodeMediaCommand } from "./liveMediaBridge";
import type { RtcBridge, RtcControls } from "./liveRtc";
import { checkCall, LiveFailure, refusalCause, type SpeechIO, type SpeechSocket } from "./liveSpeech";

/**
 * Live v2 is split across lanes and ships behind this build switch until the last piece lands:
 * the paired speech tunnel does not carry the v2 socket route yet. Off: no v2 request is made.
 */
export function liveV2Enabled() {
  return process.env.EXPO_PUBLIC_LIVE_V2 === "1";
}

const MAX_FRAME = 256 * 1024;
const MAX_TEXT = 64 * 1024;
const ID = /^[a-zA-Z0-9_.:-]{1,128}$/;
const one = <T extends string>(...values: T[]) => {
  const set = new Set<string>(values);
  return (value: unknown): value is T => typeof value === "string" && set.has(value);
};
const transport = one("codex_webrtc", "openai_webrtc", "gemini_pcm", "local_stt");
const provider = one("codex", "openai", "gemini", "local");
const scope = one("thread", "bot", "project", "host");
const observation = one("screen", "browser", "thread");
const role = one("user", "assistant");
const op = one("append", "replace", "final", "interrupt", "discard");
const inputPhase = one("listening", "speech", "muted");
const outputPhase = one("idle", "thinking", "playing", "cut");
const action = one("approve", "decline", "open", "preview", "cancel", "reply");
const linkKind = one("thread", "job", "preview");
const activity = one(
  "thread_search",
  "thread_read",
  "thread_send",
  "thread_dispatch",
  "mcp_call",
  "computer_use",
  "browser",
  "memory",
  "notice",
  "tool",
);
const workState = one(
  "proposed",
  "needs_confirmation",
  "accepted",
  "running",
  "needs_input",
  "succeeded",
  "failed",
  "declined",
  "expired",
  "cancelled",
  "unknown",
);
const code = one(
  "mic_denied",
  "mic_busy",
  "host_offline",
  "transport_unavailable",
  "revoked",
  "limit",
  "user_end",
  "disconnected",
  "start_failed",
  "host_outdated",
  "not_allowed",
  "provider_error",
  "invalid_frame",
  "scope_changed",
  "overloaded",
);

type Json = Record<string, unknown>;
const object = (value: unknown): value is Json =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const id = (value: unknown): value is string => typeof value === "string" && ID.test(value);
const count = (value: unknown): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
const text = (value: unknown, max = MAX_TEXT): value is string =>
  typeof value === "string" && value.length <= max;
const optional = (value: unknown, check: (value: unknown) => boolean) =>
  value === undefined || check(value);
const list = (value: unknown, check: (value: unknown) => boolean, max = 256): value is unknown[] =>
  Array.isArray(value) && value.length <= max && value.every(check);

function features(value: unknown) {
  return (
    object(value) &&
    typeof value.canType === "boolean" &&
    typeof value.canSaveSummary === "boolean" &&
    typeof value.playbackFeedback === "boolean" &&
    list(value.workScopes, scope, 8) &&
    list(value.observations, observation, 8)
  );
}

export const LIVE_V2_CAPABILITIES = "/api/speech/live/v2/capabilities";

/** The reply of the host's own v2 capabilities route. Null: this host has no usable v2. */
export function readLiveV2(value: unknown): LiveV2Capabilities | null {
  if (
    !features(value) ||
    !object(value) ||
    !list(value.transports, transport, 8) ||
    !list(value.providers, provider, 8) ||
    !optional(value.unavailableReason, code)
  )
    return null;
  return value as unknown as LiveV2Capabilities;
}
/** This phone carries media through the isolated WebRTC document only. */
export function liveV2Usable(capabilities: LiveV2Capabilities | null) {
  return (
    capabilities !== null &&
    capabilities.unavailableReason === undefined &&
    capabilities.transports.includes("codex_webrtc")
  );
}

export function decodeLiveV2Started(body: string): LiveV2Started | null {
  let value: unknown;
  try {
    value = body.length <= MAX_FRAME ? JSON.parse(body) : null;
  } catch {
    return null;
  }
  if (
    !object(value) ||
    !id(value.sessionId) ||
    !id(value.epoch) ||
    !count(value.scopeRevision) ||
    !features(value.acceptedFeatures) ||
    !count(value.expiresAt) ||
    value.expiresAt === 0 ||
    !object(value.media) ||
    value.media.kind !== "codex_webrtc" ||
    !text(value.media.answer, 96_000) ||
    !value.media.answer
  )
    return null;
  return value as unknown as LiveV2Started;
}

function caption(value: unknown): boolean {
  return (
    object(value) &&
    id(value.turnId) &&
    id(value.segmentId) &&
    id(value.utteranceId) &&
    role(value.role) &&
    op(value.op) &&
    count(value.rev) &&
    optional(value.outputGeneration, id) &&
    optional(value.text, text) &&
    optional(value.reason, id) &&
    optional(value.heardMs, count) &&
    optional(value.heardChars, count) &&
    optional(value.clientEventId, id)
  );
}
function work(value: unknown): boolean {
  return (
    object(value) &&
    id(value.jobId) &&
    count(value.revision) &&
    workState(value.state) &&
    id(value.targetRef) &&
    text(value.title, 512) &&
    optional(value.activity, activity) &&
    optional(value.summary, text) &&
    list(value.links, (l) => object(l) && linkKind(l.kind) && id(l.targetRef) && text(l.label, 512), 16) &&
    list(value.actions, action, 8) &&
    optional(value.requestId, id) &&
    optional(value.noticeId, id) &&
    optional(value.resultCode, id)
  );
}
function payload(value: unknown): boolean {
  if (!object(value)) return false;
  switch (value.kind) {
    case "caption":
      return caption(value);
    case "work":
      return work(value);
    case "phase":
      return (
        id(value.turnId) &&
        inputPhase(value.input) &&
        outputPhase(value.output) &&
        optional(value.outputGeneration, id) &&
        optional(value.reason, id)
      );
    case "error":
    case "closed":
      return (
        code(value.code) &&
        typeof value.recoverable === "boolean" &&
        optional(value.retryAfterMs, count)
      );
    case "snapshot": {
      const segment = (s: unknown) => object(s) && count(s.firstSeq) && caption(s.caption);
      return (
        count(value.throughSeq) &&
        list(value.activeSegments, segment) &&
        list(value.recentFinals, segment) &&
        list(value.jobs, work) &&
        list(
          value.generations,
          (g) => object(g) && id(g.turnId) && id(g.outputGeneration) && typeof g.cut === "boolean",
        ) &&
        list(value.notices, (n) => object(n) && id(n.noticeId) && id(n.jobId) && text(n.text, 2048))
      );
    }
    default:
      return false;
  }
}

/**
 * Bounded decode of one server frame. A frame for another session or epoch, an oversized one or
 * one with an unknown shape is dropped and never echoed.
 */
export function decodeLiveV2Frame(
  raw: string,
  binding: { readonly sessionId: string; readonly epoch: string },
): LiveV2ServerFrame | null {
  if (typeof raw !== "string" || raw.length > MAX_FRAME) return null;
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return null;
  }
  if (
    !object(value) ||
    value.v !== 2 ||
    value.sessionId !== binding.sessionId ||
    value.epoch !== binding.epoch ||
    !count(value.seq) ||
    !count(value.scopeRevision) ||
    !payload(value.payload)
  )
    return null;
  return value as unknown as LiveV2ServerFrame;
}

/** The state shown for a v2 phase frame (UX state contract). Mute is a separate flag. */
export function liveV2CallPhase(phase: LiveV2Phase, runningWork: number): LiveCallPhase {
  if (phase.input === "speech") return "user";
  switch (phase.output) {
    case "playing":
      return "speaking";
    case "cut":
      return "interrupted";
    case "thinking":
      return runningWork > 0 ? "working" : "thinking";
    default:
      return "listening";
  }
}
/** Null: the person ended the call; that is not an error. */
export function liveV2Cause(value: string): LiveErrorCause | null {
  switch (value) {
    case "user_end":
      return null;
    case "mic_denied":
    case "mic_busy":
    case "host_offline":
    case "disconnected":
    case "limit":
    case "host_outdated":
    case "not_allowed":
      return value;
    case "revoked":
      return "not_allowed";
    default:
      return "start_failed";
  }
}

export interface LiveV2Binding {
  readonly sessionId: string;
  readonly epoch: string;
  readonly scopeRevision: number;
}
/** One client control: its kind and the arguments that kind takes. */
export type LiveV2ControlBody = LiveV2ClientFrame extends infer F
  ? F extends { kind: infer K; args: infer A }
    ? { readonly kind: K; readonly args: A }
    : never
  : never;
export function liveV2Control(
  binding: LiveV2Binding,
  body: LiveV2ControlBody,
  clientEventId: string,
): string {
  return JSON.stringify({ ...binding, clientEventId, kind: body.kind, args: body.args });
}

export interface LiveV2Session {
  /** Bound to this session, epoch and scope. Speech or model text never calls this. */
  decide(requestId: string, approve: boolean): void;
  cancelJob(jobId: string): void;
  interrupt(): void;
  /** False: this session takes no typed input; the caller opens the thread composer. */
  typed(input: string): boolean;
}
export interface LiveV2Host {
  readonly mount: (peer: RtcBridge | null) => void;
  readonly controls: () => RtcControls;
  /** A fresh reducer for this epoch; earlier epochs stay on screen as history. */
  readonly begin: (binding: LiveV2Binding) => void;
  readonly timeline: () => LiveTimeline;
  readonly session: (session: LiveV2Session | null) => void;
}

const start = "/api/speech/live/v2/sessions";

/** The host resolves a call target from "thread:<id>" or "bot:<id>"; an id holds no colon. */
export function liveV2TargetRef(target: { readonly threadId: string; readonly botId?: string }) {
  const name = target.botId ?? String(target.threadId);
  return name && !name.includes(":") && name.trim() === name
    ? (target.botId ? "bot:" : "thread:") + name
    : null;
}
/** A refused start carries a coded status; anything else falls back to the HTTP status. */
function startRefusal(status: number, body: string): LiveErrorCause {
  try {
    const value: unknown = JSON.parse(body);
    if (object(value) && code(value.code)) return liveV2Cause(value.code) ?? "start_failed";
  } catch {
    // Not a coded reply.
  }
  return refusalCause(status);
}

// The host is the only consumer of what is said in a v2 session: it records the order, runs the
// work and reports it. This path never sends an utterance to the thread itself.
export function runLiveV2(io: SpeechIO, host: LiveV2Host) {
  checkCall(io);
  let socket: SpeechSocket | undefined;
  let binding: LiveV2Binding | undefined;
  let canType = false;
  let offered = false;
  let connected = false;
  let closed = false;
  let generation: string | undefined;
  let cut = false;
  let resyncFrom = -1;
  let cause: LiveFailure | undefined;
  const decided = new Set<string>();
  // Open requests come from the reducer, so they survive a resync snapshot.
  const openRequests = () =>
    host
      .timeline()
      .items.flatMap((item) =>
        item.kind === "activity" &&
        item.state === "needs_approval" &&
        item.requestId &&
        !decided.has(item.requestId)
          ? [item.requestId]
          : [],
      );
  const subscriptions: { remove(): void }[] = [];
  const control = (body: LiveV2ControlBody) => {
    if (!binding || !socket) return Promise.resolve();
    return socket.control(liveV2Control(binding, body, uuidv4())).catch(() => undefined);
  };
  return new Promise<"ended">((resolve, reject) => {
    const finish = (reason: LiveErrorCause | null = "disconnected") => {
      if (closed) return;
      closed = true;
      if (reason !== null) cause ??= new LiveFailure(reason, connected && reason === "disconnected");
      clearTimeout(timer);
      io.signal.removeEventListener("abort", ended);
      for (const sub of subscriptions) sub.remove();
      peer.send({ stop: true });
      host.mount(null);
      host.session(null);
      // A request the person never answered is declined before the session stops.
      const leaving = Promise.all(
        openRequests().map((requestId) =>
          control({ kind: "decide", args: { requestId, approve: false } }),
        ),
      )
        .then(() => control({ kind: "stop", args: {} }))
        .then(() => socket?.close());
      void leaving.then(() => {
        if (io.signal.aborted || !cause) resolve("ended");
        else reject(cause);
      }, reject);
    };
    const ended = () => finish(null);
    const timer = setTimeout(() => finish("host_offline"), 40_000);
    const negotiate = async (offer: string) => {
      checkCall(io);
      const targetRef = liveV2TargetRef(io.target);
      if (!targetRef) throw new LiveFailure("start_failed");
      const response = await io.post(start, {
        targetRef,
        media: { kind: "codex_webrtc", offer },
        locale: io.locale,
      });
      if (response.status !== 201 && response.status !== 200)
        throw new LiveFailure(startRefusal(response.status, response.body));
      const started = decodeLiveV2Started(response.body);
      if (!started || started.media.kind !== "codex_webrtc") throw new LiveFailure("start_failed");
      const answer = started.media.answer;
      const next = {
        sessionId: started.sessionId,
        epoch: started.epoch,
        scopeRevision: started.scopeRevision,
      };
      const opened = await io.open(`/ws/speech/live/v2/${next.sessionId}`);
      if (closed) {
        await opened.close();
        return;
      }
      socket = opened;
      binding = next;
      canType = started.acceptedFeatures.canType;
      checkCall(io);
      host.begin(next);
      host.session(session);
      const { speaker, muted } = host.controls();
      peer.send({ answer, speaker, mute: muted });
      subscriptions.push(
        opened.messages((raw) => {
          if (closed || !binding) return;
          if (!io.valid()) return finish("start_failed");
          const frame = decodeLiveV2Frame(raw, binding);
          if (!frame) return;
          io.transcript({ kind: "frame", frame, atMs: liveNow() });
          const state = host.timeline();
          binding = { ...binding, scopeRevision: Math.max(binding.scopeRevision, state.scopeRevision) };
          const p = frame.payload;
          if (p.kind === "closed") return finish(liveV2Cause(p.code));
          if (p.kind === "error" && !p.recoverable) return finish(liveV2Cause(p.code) ?? "start_failed");
          if (p.kind === "phase") {
            if (p.output === "playing" && p.outputGeneration) {
              if (cut && p.outputGeneration !== generation) {
                cut = false;
                peer.send({ cut: false });
              }
              generation = p.outputGeneration;
            }
            let running = 0;
            for (const item of state.items)
              if (item.kind === "activity" && item.state === "running") running++;
            io.phase(liveV2CallPhase(p, running));
          }
          // One request per gap. The reducer shows nothing past the gap until the snapshot.
          if (state.needsResync && resyncFrom !== state.seq) {
            resyncFrom = state.seq;
            void control({ kind: "resync", args: { afterSeq: state.seq } });
          }
        }),
        opened.closed(() => finish()),
      );
    };
    const session: LiveV2Session = {
      decide(requestId, approve) {
        if (!openRequests().includes(requestId)) return;
        decided.add(requestId);
        void control({ kind: "decide", args: { requestId, approve } });
      },
      cancelJob(jobId) {
        void control({ kind: "cancel_job", args: { jobId } });
      },
      interrupt() {
        if (!generation || closed) return;
        cut = true;
        peer.send({ cut: true });
        void control({ kind: "interrupt", args: { outputGeneration: generation } });
      },
      typed(input) {
        const value = input.trim();
        if (!canType || !value || closed) return false;
        void control({ kind: "typed_input", args: { text: value.slice(0, 4000) } });
        return true;
      },
    };
    let post: ((value: string) => void) | null = null;
    const peer: RtcBridge = {
      attach(send) {
        post = send;
      },
      send(command) {
        post?.(encodeMediaCommand(command));
      },
      fail: () => finish(),
      interrupt: () => session.interrupt(),
      receive(raw) {
        if (closed) return;
        if (!io.valid()) return finish("start_failed");
        const message = decodeMediaEvent(raw);
        if (!message || message.kind === "unsupported") return finish(message ? "start_failed" : "disconnected");
        if (message.kind === "failed") return finish(message.reason ?? "disconnected");
        if (message.kind === "offer") {
          if (offered) return;
          offered = true;
          // A refused or invalid v2 start is reported. It is never retried on the v1 route.
          void negotiate(message.sdp).catch((error: unknown) =>
            finish(error instanceof LiveFailure ? error.code : "start_failed"),
          );
        } else if (message.kind === "connected") {
          if (!socket) return;
          connected = true;
          clearTimeout(timer);
          io.phase("listening");
        } else io.level(host.controls().muted ? 0 : message.rms);
      },
    };
    io.signal.addEventListener("abort", ended, { once: true });
    host.mount(peer);
  });
}

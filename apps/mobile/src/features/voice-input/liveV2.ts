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
 * Live v2 is opt-in for a build (EXPO_PUBLIC_LIVE_V2=1) until the host gives a v2 session the
 * thread context the v1 route sends (title and recent messages): a v2 Codex session starts
 * without it today. Off: no v2 request is made. On: a computer that does not offer a usable v2
 * to this phone keeps the v1 routes.
 */
export function liveV2Enabled() {
  return process.env.EXPO_PUBLIC_LIVE_V2 === "1";
}

// The host's own bounds (crates/goat2-contracts/src/live_voice_v2.rs). A tighter bound here
// would drop a frame the host is allowed to send, and a dropped frame costs a resync.
const MAX_FRAME = 256 * 1024;
const MAX_ID = 256;
const MAX_TEXT = 8192;
const MAX_SDP = 65_536;
const MAX_CARDS = 64;
// The one id that becomes part of a socket path: the speech tunnel's own alphabet.
const SOCKET_ID = /^[a-zA-Z0-9_.-]{1,128}$/;
const one = <T extends string>(...values: T[]) => {
  const set = new Set<string>(values);
  return (value: unknown): value is T => typeof value === "string" && set.has(value);
};
const transport = one("codex_webrtc", "openai_webrtc", "gemini_pcm", "xai_pcm", "local_stt");
const provider = one("codex", "openai", "gemini", "xai", "elevenlabs", "local");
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
/** At most max Unicode scalar values, the way the host counts a string. */
function within(value: string, max: number) {
  if (value.length <= max) return true;
  if (value.length > max * 2) return false;
  let points = value.length;
  for (let i = 0; i < value.length - 1; i++) {
    const lead = value.charCodeAt(i);
    const trail = value.charCodeAt(i + 1);
    if (lead >= 0xd800 && lead <= 0xdbff && trail >= 0xdc00 && trail <= 0xdfff) {
      points--;
      i++;
    }
  }
  return points <= max;
}
/** The encoded size of a frame, as the host caps it. */
function fits(raw: string, maxBytes: number) {
  if (raw.length > maxBytes) return false;
  if (raw.length * 3 <= maxBytes) return true;
  let bytes = 0;
  for (let i = 0; i < raw.length; i++) {
    const unit = raw.charCodeAt(i);
    bytes += unit < 0x80 ? 1 : unit < 0x800 ? 2 : unit >= 0xd800 && unit <= 0xdfff ? 2 : 3;
    if (bytes > maxBytes) return false;
  }
  return true;
}
/** An opaque host id: any non-blank text within the contract bound. It never names a route. */
const id = (value: unknown): value is string =>
  typeof value === "string" && value.trim() !== "" && within(value, MAX_ID);
const socketId = (value: unknown): value is string =>
  typeof value === "string" && SOCKET_ID.test(value) && value !== "." && value !== "..";
const count = (value: unknown): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
/** A sequence, a revision or a duration: the host's u32. */
const u32 = (value: unknown): value is number => count(value) && value <= 0xffff_ffff;
const text = (value: unknown, max = MAX_TEXT): value is string =>
  typeof value === "string" && within(value, max);
/** A title, a label or a notice: never blank. */
const input = (value: unknown): value is string => text(value) && value.trim() !== "";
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
    value = fits(body, MAX_FRAME) ? JSON.parse(body) : null;
  } catch {
    return null;
  }
  if (
    !object(value) ||
    !socketId(value.sessionId) ||
    !id(value.epoch) ||
    !u32(value.scopeRevision) ||
    !features(value.acceptedFeatures) ||
    !count(value.expiresAt) ||
    value.expiresAt === 0 ||
    !object(value.media) ||
    value.media.kind !== "codex_webrtc" ||
    !text(value.media.answer, MAX_SDP) ||
    !value.media.answer
  )
    return null;
  return value as unknown as LiveV2Started;
}

// As the host validates a caption: only assistant output is interrupted, and a segment that
// adds or replaces text (or any segment of a snapshot) carries its text.
function caption(value: unknown, complete = false): boolean {
  return (
    object(value) &&
    id(value.turnId) &&
    id(value.segmentId) &&
    id(value.utteranceId) &&
    role(value.role) &&
    op(value.op) &&
    u32(value.rev) &&
    (value.op !== "interrupt" || value.role === "assistant") &&
    (!(complete || value.op === "append" || value.op === "replace") || value.text !== undefined) &&
    optional(value.outputGeneration, id) &&
    optional(value.text, text) &&
    optional(value.reason, id) &&
    optional(value.heardMs, u32) &&
    optional(value.heardChars, u32) &&
    optional(value.clientEventId, id)
  );
}
function work(value: unknown): boolean {
  return (
    object(value) &&
    id(value.jobId) &&
    u32(value.revision) &&
    workState(value.state) &&
    id(value.targetRef) &&
    input(value.title) &&
    optional(value.activity, activity) &&
    optional(value.summary, text) &&
    list(
      value.links,
      (l) => object(l) && linkKind(l.kind) && id(l.targetRef) && input(l.label),
      MAX_CARDS,
    ) &&
    list(value.actions, action, MAX_CARDS) &&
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
        optional(value.retryAfterMs, u32)
      );
    case "snapshot": {
      const segment = (s: unknown) => object(s) && u32(s.firstSeq) && caption(s.caption, true);
      return (
        u32(value.throughSeq) &&
        list(value.activeSegments, segment) &&
        list(value.recentFinals, segment) &&
        list(value.jobs, work) &&
        list(
          value.generations,
          (g) => object(g) && id(g.turnId) && id(g.outputGeneration) && typeof g.cut === "boolean",
        ) &&
        list(value.notices, (n) => object(n) && id(n.noticeId) && id(n.jobId) && input(n.text))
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
  if (typeof raw !== "string" || !fits(raw, MAX_FRAME)) return null;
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
    !u32(value.seq) ||
    !u32(value.scopeRevision) ||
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
/**
 * The label of a session, read from the reducer: its last accepted phase frame, or, after a
 * snapshot (which carries no phase), what the snapshot restored. A frame the reducer did not
 * take never reaches this. settled: a cut whose "stopped" moment has passed.
 */
export function liveV2StatePhase(state: LiveTimeline, settled?: LiveV2Phase): LiveCallPhase {
  let running = 0;
  for (const item of state.items)
    if (item.kind === "activity" && item.state === "running") running++;
  const open = state.items.findLast(
    (item) => item.kind === "utterance" && (item.state === "interim" || item.state === "streaming"),
  );
  const quiet = running > 0 ? "working" : "listening";
  // Words of the person that are still arriving: the Codex transport reports them as captions
  // only, with no phase frame, so an older idle or cut phase must not hide them.
  // (A row the reducer only reserved has no words yet; a word it still holds back counts.)
  if (open?.kind === "utterance" && open.role === "user" && (open.text || open.held || open.source))
    return "user";
  if (state.phase) {
    const label = liveV2CallPhase(state.phase, running);
    return label === "interrupted" && state.phase === settled ? quiet : label;
  }
  return open?.kind === "utterance" && open.role === "assistant" ? "speaking" : quiet;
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
    // The host ended this session because what it was bound to moved. The call dropped; the
    // person starts a new one, which is a fresh session for the target on screen.
    case "scope_changed":
      return "disconnected";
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
  /** Calls back after the reducer state changed, including on its own ticks. */
  readonly watch: (listener: () => void) => () => void;
  readonly session: (session: LiveV2Session | null) => void;
}

const start = "/api/speech/live/v2/sessions";
// "Stopped" is shown for a moment, then the call is listening again (as on the v1 route).
const INTERRUPTED_MS = 1200;

const part = (value: string) => value !== "" && value.trim() === value && !value.includes(":");
/**
 * The host resolves "thread:<thread>", "bot:<bot>:thread:<thread>" (that bot's open tab) and
 * "bot:<bot>" (the bot's own session thread). A bot call names the tab on screen, so the host
 * never binds it to another thread of that bot. Null: this target cannot be addressed, and it
 * is not replaced by a wider one.
 */
export function liveV2TargetRef(target: { readonly threadId: string; readonly botId?: string }) {
  const thread = String(target.threadId);
  const bot = target.botId;
  let ref: string;
  if (bot === undefined) {
    if (!part(thread)) return null;
    ref = "thread:" + thread;
  } else if (!part(bot)) return null;
  else if (thread === "") ref = "bot:" + bot;
  else if (!part(thread)) return null;
  else ref = "bot:" + bot + ":thread:" + thread;
  return within(ref, MAX_ID) ? ref : null;
}
/** A refused start carries a coded status; anything else falls back to the HTTP status. */
function startRefusal(status: number, body: string): LiveErrorCause {
  try {
    const value: unknown = JSON.parse(body);
    // Nothing was established yet, so a scope refusal at start is a refusal, not a drop.
    if (object(value) && code(value.code) && value.code !== "scope_changed")
      return liveV2Cause(value.code) ?? "start_failed";
  } catch {
    // Not a coded reply.
  }
  return refusalCause(status);
}

// The host is the only consumer of what is said in a v2 session: it records the order, runs the
// work and reports it. This path never sends an utterance to the thread itself.
// "unsupported": this phone has no WebRTC, reported before any offer, microphone or start. Only
// then may the caller use another route; a refused or established session never moves.
export function runLiveV2(io: SpeechIO, host: LiveV2Host) {
  checkCall(io);
  let socket: SpeechSocket | undefined;
  let binding: LiveV2Binding | undefined;
  let canType = false;
  let offered = false;
  let connected = false;
  let closed = false;
  let unsupported = false;
  let generation: string | undefined;
  // The generation the person stopped. It stays silent even when the host names it again.
  let stopped: string | undefined;
  let cut = false;
  let resyncFrom = -1;
  let cause: LiveFailure | undefined;
  let shown: LiveCallPhase | undefined;
  let settled: LiveV2Phase | undefined;
  let calm: ReturnType<typeof setTimeout> | undefined;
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
  // The label follows the reducer, and only once media is up: the host sends a snapshot as soon
  // as the socket attaches, and a label before that would call an unfinished start connected.
  const publish = () => {
    if (!connected || closed) return;
    const state = host.timeline();
    const next = liveV2StatePhase(state, settled);
    if (next === "interrupted" && state.phase && calm === undefined) {
      const moment = state.phase;
      calm = setTimeout(() => {
        calm = undefined;
        settled = moment;
        publish();
      }, INTERRUPTED_MS);
    }
    if (next === shown) return;
    shown = next;
    io.phase(next);
  };
  return new Promise<"ended" | "unsupported">((resolve, reject) => {
    // A cut the person asked for belongs to its generation. Only another one that is really
    // playing lifts it; a snapshot that names no playing generation, or the stopped one
    // again, leaves the sound off.
    const playing = (next: string | undefined) => {
      if (cut && next !== undefined && next !== stopped) {
        cut = false;
        peer.send({ cut: false });
      }
      generation = next;
    };
    // dropped: the session went silent (socket or media) with no word from the host. Only that
    // may be retried by the caller. What the host says on purpose is final, whatever its code.
    const finish = (reason: LiveErrorCause | null = "disconnected", dropped = false) => {
      if (closed) return;
      closed = true;
      if (reason !== null)
        cause ??= new LiveFailure(reason, dropped && connected && reason === "disconnected");
      clearTimeout(timer);
      clearTimeout(calm);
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
        if (io.signal.aborted || !cause) resolve(unsupported ? "unsupported" : "ended");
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
      // One at a time: a socket may deliver a waiting frame or its close while it is being
      // subscribed to, and what is registered after that end is removed at once.
      const keep = (subscription: { remove(): void }) => {
        if (closed) subscription.remove();
        else subscriptions.push(subscription);
      };
      keep({ remove: host.watch(publish) });
      keep(
        opened.messages((raw) => {
          if (closed || !binding) return;
          if (!io.valid()) return finish("start_failed");
          const frame = decodeLiveV2Frame(raw, binding);
          if (!frame) return;
          const before = host.timeline();
          io.transcript({ kind: "frame", frame, atMs: liveNow() });
          const state = host.timeline();
          binding = { ...binding, scopeRevision: Math.max(binding.scopeRevision, state.scopeRevision) };
          const p = frame.payload;
          // The host ends the session here whether or not the reducer could place the frame.
          if (p.kind === "closed") return finish(liveV2Cause(p.code));
          if (p.kind === "error" && !p.recoverable) return finish(liveV2Cause(p.code) ?? "start_failed");
          // One request per gap. The reducer shows nothing past the gap until the snapshot.
          if (state.needsResync && resyncFrom !== state.seq) {
            resyncFrom = state.seq;
            void control({ kind: "resync", args: { afterSeq: state.seq } });
          }
          // What the reducer did not take (a gap, a repeat, an older scope) changes nothing here.
          if (state.needsResync || frame.scopeRevision < before.scopeRevision) return;
          if (p.kind === "snapshot") {
            // The reducer takes a snapshot at or past its own position, or at the same position
            // when it asked for one. It restores the playing generation as the host's socket does.
            const recovering = before.needsResync || before.seq === 0;
            if (state.seq !== p.throughSeq || (p.throughSeq <= before.seq && !recovering)) return;
            resyncFrom = -1;
            const last = p.generations.at(-1);
            playing(last && !last.cut ? last.outputGeneration : undefined);
          } else {
            if (state.seq !== frame.seq || frame.seq <= before.seq) return;
            if (p.kind === "phase" && p.output === "playing" && p.outputGeneration)
              playing(p.outputGeneration);
          }
          publish();
        }),
      );
      if (!closed) keep(opened.closed(() => finish("disconnected", true)));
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
        stopped = generation;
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
      fail: () => finish("disconnected", true),
      interrupt: () => session.interrupt(),
      receive(raw) {
        if (closed) return;
        if (!io.valid()) return finish("start_failed");
        const message = decodeMediaEvent(raw);
        if (!message) return finish("disconnected", true);
        if (message.kind === "unsupported") {
          if (offered) return finish("start_failed");
          // No peer, no microphone and no start exist yet: the caller may use another route.
          unsupported = true;
          return finish(null);
        }
        if (message.kind === "failed")
          return message.reason ? finish(message.reason) : finish("disconnected", true);
        if (message.kind === "offer") {
          if (offered) return;
          offered = true;
          // A refused or invalid v2 start is reported. It is never retried on the v1 route.
          void negotiate(message.sdp).catch((error: unknown) =>
            finish(error instanceof LiveFailure ? error.code : "start_failed"),
          );
        } else if (message.kind === "connected") {
          if (!socket || connected) return;
          connected = true;
          clearTimeout(timer);
          // Once: this is what completes a start or a reconnect. Then the reducer's own state.
          shown = "listening";
          io.phase("listening");
          publish();
        } else io.level(host.controls().muted ? 0 : message.rms);
      },
    };
    io.signal.addEventListener("abort", ended, { once: true });
    host.mount(peer);
  });
}

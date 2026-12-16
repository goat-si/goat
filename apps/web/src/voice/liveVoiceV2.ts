// Live v2 client channel: negotiation from the capabilities descriptor, strict frame decoding, and the rule that
// playback and session effects follow only frames the shared reducer accepted. A host that does not advertise
// liveV2 never reaches this module's session path; the v1 wire and its transcript adapter stay in charge there.
import type {
  LiveV2Capabilities,
  LiveV2ClientFrame,
  LiveV2Media,
  LiveV2Offer,
  LiveV2Phase,
  LiveV2ProviderEvent,
  LiveV2ServerFrame,
  LiveV2Start,
  LiveV2Started,
  LiveV2Status,
  LiveV2Transport,
  LiveVoiceMode,
  LiveVoiceTransportKind,
} from "@goat2/contracts-rs";
import type { LiveTimeline, LiveTimelineEvent } from "@goat2/client/live-transcript";
import type { LiveVoiceTransportPreference } from "./liveVoicePreferences.ts";
import { cutAssistantOutputWithRamp, resumeAssistantOutput } from "./liveVoiceAudioMeter.ts";
import { openLiveVoiceSocket } from "./liveVoiceCapabilities.ts";
import { createLivePcmPlayer, type LivePcmPlayer } from "./liveVoicePcm.ts";
import { causeFromHttpStatus, causeFromV2Status, isTerminalV2Status, LIVE_CAPTURE_LIMIT_SECONDS, LiveVoiceStartError } from "./liveVoiceRecovery.ts";
import type { LiveVoiceUiSnapshot } from "./liveVoiceStore.ts";

/** crates/goat2-contracts/src/live_voice_v2.rs: LIVE_V2_SERVER_MAX_BYTES and LIVE_V2_CLIENT_MAX_BYTES. */
export const LIVE_V2_SERVER_MAX_BYTES = 256 * 1024;
export const LIVE_V2_CLIENT_MAX_BYTES = 32 * 1024;
export const LIVE_V2_PCM_SAMPLE_RATE_HZ = 16_000;
const RESYNC_RETRY_MS = 3_000;

const TRANSPORTS: readonly LiveV2Transport[] = ["codex_webrtc", "openai_webrtc", "gemini_pcm", "local_stt"];
const PROVIDERS = ["codex", "openai", "gemini", "local"];
const SCOPES = ["thread", "bot", "project", "host"];
const OBSERVATIONS = ["screen", "browser", "thread"];
const CODES = [
  "mic_denied", "mic_busy", "host_offline", "transport_unavailable", "revoked", "limit", "user_end", "disconnected",
  "start_failed", "host_outdated", "not_allowed", "provider_error", "invalid_frame", "scope_changed", "overloaded",
];
const OPS = ["append", "replace", "final", "interrupt", "discard"];
const WORK_STATES = [
  "proposed", "needs_confirmation", "accepted", "running", "needs_input", "succeeded", "failed", "declined", "expired",
  "cancelled", "unknown",
];
const ACTIVITIES = [
  "thread_search", "thread_read", "thread_send", "thread_dispatch", "mcp_call", "computer_use", "browser", "memory",
  "notice", "tool",
];
const ACTIONS = ["approve", "decline", "open", "preview", "cancel", "reply"];
const LINK_KINDS = ["thread", "job", "preview"];
const U32_MAX = 0xffff_ffff;

type Rec = Record<string, unknown>;
const isRec = (value: unknown): value is Rec => typeof value === "object" && value !== null && !Array.isArray(value);
/** serde deny_unknown_fields: a frame with a field this build does not know is not a valid frame. */
const only = (rec: Rec, keys: readonly string[]) => Object.keys(rec).every((key) => keys.includes(key));
const charCount = (value: string) => (value.length <= 256 ? value.length : [...value].length);
const isId = (value: unknown): value is string =>
  typeof value === "string" && value.length >= 1 && charCount(value) <= 256 && value.trim().length > 0;
const isInput = (value: unknown): value is string =>
  typeof value === "string" && value.length >= 1 && value.length <= 16_384 && [...value].length <= 8_192 && value.trim().length > 0;
const isText = (value: unknown): value is string => typeof value === "string" && value.length <= 16_384 && [...value].length <= 8_192;
/** A Rust u32 counter. */
const isCount = (value: unknown): value is number => typeof value === "number" && Number.isInteger(value) && value >= 0 && value <= U32_MAX;
const optional = (value: unknown, check: (v: unknown) => boolean) => value === undefined || check(value);
const oneOf = (list: readonly string[]) => (value: unknown) => typeof value === "string" && list.includes(value);
const listOf = (value: unknown, check: (v: unknown) => boolean) => Array.isArray(value) && value.every(check);

/** The optional liveV2 descriptor of GET /api/speech/live/capabilities. Anything malformed means "no v2". */
export function parseLiveV2Capabilities(value: unknown): LiveV2Capabilities | null {
  if (!isRec(value)) return null;
  if (
    !listOf(value["transports"], oneOf(TRANSPORTS)) ||
    !listOf(value["providers"], oneOf(PROVIDERS)) ||
    !optional(value["unavailableReason"], oneOf(CODES)) ||
    typeof value["canType"] !== "boolean" ||
    typeof value["canSaveSummary"] !== "boolean" ||
    !listOf(value["workScopes"], oneOf(SCOPES)) ||
    typeof value["playbackFeedback"] !== "boolean" ||
    !listOf(value["observations"], oneOf(OBSERVATIONS))
  ) {
    return null;
  }
  return value as unknown as LiveV2Capabilities;
}

const PREFERENCE_TO_V2: Readonly<Record<Exclude<LiveVoiceTransportPreference, "auto">, LiveV2Transport>> = {
  codex_webrtc_v3_byos: "codex_webrtc",
  byok_realtime: "openai_webrtc",
  composable_pipeline: "local_stt",
  gemini_live: "gemini_pcm",
};
/** "auto" keeps the v1 order. Gemini bills a separate key and is used only when the person chose it. */
const AUTO_ORDER: readonly LiveV2Transport[] = ["codex_webrtc", "openai_webrtc", "local_stt"];
const V2_TO_V1: Readonly<Record<LiveV2Transport, LiveVoiceTransportKind>> = {
  codex_webrtc: "codex_webrtc_v3_byos",
  openai_webrtc: "byok_realtime",
  gemini_pcm: "composable_pipeline",
  local_stt: "composable_pipeline",
};

/** The v1 transport name the rest of the UI knows for a v2 transport (connection line, settings). */
export function liveV1KindForV2(transport: LiveV2Transport): LiveVoiceTransportKind {
  return V2_TO_V1[transport];
}

/**
 * The v2 transport to use, or null to stay on v1. An explicit preference maps to its v2 twin and never to a
 * different provider; "auto" keeps the v1 order and never picks Gemini.
 */
export function pickLiveV2Transport(
  preference: LiveVoiceTransportPreference,
  descriptor: LiveV2Capabilities | null,
): LiveV2Transport | null {
  if (!descriptor || descriptor.unavailableReason !== undefined || descriptor.transports.length === 0) return null;
  if (preference !== "auto") {
    const wanted = PREFERENCE_TO_V2[preference];
    return descriptor.transports.includes(wanted) ? wanted : null;
  }
  return AUTO_ORDER.find((transport) => descriptor.transports.includes(transport)) ?? null;
}

/** Opaque target reference of a v2 start. One place, so the host's resolver format can change in one edit. */
export function liveV2TargetRef(mode: LiveVoiceMode, threadId: string | null, botId: string | null): string | null {
  if (mode === "bot_live") return botId ? "bot:" + botId : null;
  return threadId ? "thread:" + threadId : null;
}

export function buildLiveV2Start(input: {
  readonly targetRef: string;
  readonly media: LiveV2Offer;
  readonly voice?: string | undefined;
  readonly locale?: string | undefined;
}): LiveV2Start {
  return {
    targetRef: input.targetRef,
    media: input.media,
    ...(isId(input.voice) ? { voice: input.voice } : {}),
    ...(isId(input.locale) ? { locale: input.locale } : {}),
  };
}

function isMedia(value: unknown): value is LiveV2Media {
  if (!isRec(value)) return false;
  if (value["kind"] === "codex_webrtc" || value["kind"] === "openai_webrtc") {
    return typeof value["answer"] === "string" && value["answer"].length >= 1 && value["answer"].length <= 65_536;
  }
  if (value["kind"] === "gemini_pcm" || value["kind"] === "local_stt") {
    return value["format"] === "pcm16" && isCount(value["sampleRateHz"]) && value["sampleRateHz"] >= 8_000 && value["sampleRateHz"] <= 96_000;
  }
  return false;
}

/** The start answer, checked against the transport that was offered. */
export function parseLiveV2Started(value: unknown, offered: LiveV2Transport): LiveV2Started | null {
  if (!isRec(value) || !isId(value["sessionId"]) || !isId(value["epoch"]) || !isCount(value["scopeRevision"])) return null;
  if (!isCount(value["expiresAt"]) || !isMedia(value["media"]) || value["media"].kind !== offered) return null;
  const features = value["acceptedFeatures"];
  if (
    !isRec(features) ||
    typeof features["canType"] !== "boolean" ||
    typeof features["canSaveSummary"] !== "boolean" ||
    typeof features["playbackFeedback"] !== "boolean" ||
    !listOf(features["workScopes"], oneOf(SCOPES)) ||
    !listOf(features["observations"], oneOf(OBSERVATIONS))
  ) {
    return null;
  }
  return value as unknown as LiveV2Started;
}

const CAPTION_KEYS = ["kind", "turnId", "outputGeneration", "role", "segmentId", "utteranceId", "rev", "op", "text", "reason", "heardMs", "heardChars", "clientEventId"];
const PHASE_KEYS = ["kind", "turnId", "outputGeneration", "input", "output", "reason"];
const WORK_KEYS = ["kind", "jobId", "revision", "state", "targetRef", "title", "activity", "summary", "links", "requestId", "actions", "noticeId", "resultCode"];
const STATUS_KEYS = ["kind", "code", "recoverable", "retryAfterMs"];
const SNAPSHOT_KEYS = ["kind", "throughSeq", "activeSegments", "recentFinals", "generations", "jobs", "notices"];

/** One caption. inSnapshot: snapshot segments carry complete text, whatever their op. */
function isCaption(p: Rec, inSnapshot = false): boolean {
  // Only assistant output can be interrupted; append and replace always carry text (validate_payload in the contract).
  if (p["op"] === "interrupt" && p["role"] !== "assistant") return false;
  if ((inSnapshot || p["op"] === "append" || p["op"] === "replace") && p["text"] === undefined) return false;
  return (
    only(p, CAPTION_KEYS) &&
    isId(p["turnId"]) &&
    optional(p["outputGeneration"], isId) &&
    (p["role"] === "user" || p["role"] === "assistant") &&
    isId(p["segmentId"]) &&
    isId(p["utteranceId"]) &&
    isCount(p["rev"]) &&
    oneOf(OPS)(p["op"]) &&
    optional(p["text"], isText) &&
    optional(p["reason"], isId) &&
    optional(p["heardMs"], isCount) &&
    optional(p["heardChars"], isCount) &&
    optional(p["clientEventId"], isId)
  );
}

function isPhase(p: Rec): boolean {
  return (
    only(p, PHASE_KEYS) &&
    isId(p["turnId"]) &&
    optional(p["outputGeneration"], isId) &&
    oneOf(["listening", "speech", "muted"])(p["input"]) &&
    oneOf(["idle", "thinking", "playing", "cut"])(p["output"]) &&
    optional(p["reason"], isId)
  );
}

function isWork(p: Rec): boolean {
  return (
    only(p, WORK_KEYS) &&
    isId(p["jobId"]) &&
    isCount(p["revision"]) &&
    oneOf(WORK_STATES)(p["state"]) &&
    isId(p["targetRef"]) &&
    isInput(p["title"]) &&
    optional(p["activity"], oneOf(ACTIVITIES)) &&
    optional(p["summary"], isText) &&
    listOf(p["links"], (link) => isRec(link) && only(link, ["kind", "targetRef", "label"]) && oneOf(LINK_KINDS)(link["kind"]) && isId(link["targetRef"]) && isInput(link["label"])) &&
    optional(p["requestId"], isId) &&
    listOf(p["actions"], oneOf(ACTIONS)) &&
    optional(p["noticeId"], isId) &&
    optional(p["resultCode"], isId)
  );
}

function isStatus(p: Rec): boolean {
  return only(p, STATUS_KEYS) && oneOf(CODES)(p["code"]) && typeof p["recoverable"] === "boolean" && optional(p["retryAfterMs"], isCount);
}

function isSnapshot(p: Rec): boolean {
  const segment = (value: unknown) =>
    isRec(value) && only(value, ["firstSeq", "caption"]) && isCount(value["firstSeq"]) && isRec(value["caption"]) && isCaption(value["caption"], true);
  return (
    only(p, SNAPSHOT_KEYS) &&
    isCount(p["throughSeq"]) &&
    listOf(p["activeSegments"], segment) &&
    listOf(p["recentFinals"], segment) &&
    listOf(p["generations"], (g) => isRec(g) && only(g, ["turnId", "outputGeneration", "cut"]) && isId(g["turnId"]) && isId(g["outputGeneration"]) && typeof g["cut"] === "boolean") &&
    listOf(p["jobs"], (job) => isRec(job) && isWork(job)) &&
    listOf(p["notices"], (n) => isRec(n) && only(n, ["noticeId", "jobId", "text"]) && isId(n["noticeId"]) && isId(n["jobId"]) && isInput(n["text"]))
  );
}

/** One server frame, or null when it is oversized, not JSON, or not a valid v2 frame down to its payload. */
export function decodeLiveV2ServerFrame(data: string): LiveV2ServerFrame | null {
  // The cap is in UTF-8 bytes, like the host's. Short frames cannot exceed it; longer ones are measured.
  if (data.length > LIVE_V2_SERVER_MAX_BYTES) return null;
  if (data.length * 3 > LIVE_V2_SERVER_MAX_BYTES && new TextEncoder().encode(data).length > LIVE_V2_SERVER_MAX_BYTES) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(data);
  } catch {
    return null;
  }
  if (!isRec(parsed) || !only(parsed, ["v", "sessionId", "epoch", "seq", "scopeRevision", "payload"])) return null;
  if (parsed["v"] !== 2 || !isId(parsed["sessionId"]) || !isId(parsed["epoch"])) return null;
  if (!isCount(parsed["seq"]) || !isCount(parsed["scopeRevision"]) || !isRec(parsed["payload"])) return null;
  const payload = parsed["payload"];
  const valid =
    payload["kind"] === "caption"
      ? isCaption(payload)
      : payload["kind"] === "phase"
        ? isPhase(payload)
        : payload["kind"] === "work"
          ? isWork(payload)
          : payload["kind"] === "snapshot"
            ? isSnapshot(payload)
            : payload["kind"] === "error" || payload["kind"] === "closed"
              ? isStatus(payload)
              : false;
  return valid ? (parsed as unknown as LiveV2ServerFrame) : null;
}

/** The wire text of a client frame, or null when it would exceed the host's 32 KiB limit. */
export function encodeLiveV2ClientFrame(frame: LiveV2ClientFrame): string | null {
  const text = JSON.stringify(frame);
  const bytes = typeof TextEncoder === "undefined" ? text.length * 3 : new TextEncoder().encode(text).length;
  return bytes > LIVE_V2_CLIENT_MAX_BYTES ? null : text;
}

export type LiveV2Effect =
  | { readonly kind: "phase"; readonly phase: LiveV2Phase }
  /** Output of this generation stops now (phase cut or an interrupt caption). */
  | { readonly kind: "cut"; readonly generation: string | undefined }
  /** A reply is playing; a cut that belongs to another generation ends. */
  | { readonly kind: "playing"; readonly generation: string | undefined }
  /** A snapshot replaced the timeline; these generations are cut. */
  | { readonly kind: "snapshot"; readonly cuts: readonly string[]; readonly phase: LiveV2Phase | undefined }
  /** A recoverable error: the call continues. */
  | { readonly kind: "soft_error"; readonly status: LiveV2Status }
  /** The session is over for good; never reconnect by itself. */
  | { readonly kind: "terminal"; readonly status: LiveV2Status; readonly closed: boolean };

export interface LiveV2ChannelDeps {
  /** Sends one text frame; false when the socket is not open. */
  readonly send: (text: string) => boolean;
  readonly dispatch: (event: LiveTimelineEvent) => LiveTimeline;
  readonly getTimeline: () => LiveTimeline;
  readonly now: () => number;
  readonly onEffect: (effect: LiveV2Effect) => void;
}

type ControlKind = LiveV2ClientFrame["kind"];
type ControlArgs<K extends ControlKind> = Extract<LiveV2ClientFrame, { kind: K }>["args"];

/** One v2 session's control and event channel, bound to the session and epoch the start answer named. */
export class LiveV2Channel {
  readonly sessionId: string;
  readonly epoch: string;
  readonly #deps: LiveV2ChannelDeps;
  #scopeRevision: number;
  #terminal = false;
  #lastResyncAtMs: number | null = null;
  #eventSerial = 0;

  constructor(started: Pick<LiveV2Started, "sessionId" | "epoch" | "scopeRevision">, deps: LiveV2ChannelDeps) {
    this.sessionId = started.sessionId;
    this.epoch = started.epoch;
    this.#scopeRevision = started.scopeRevision;
    this.#deps = deps;
  }

  get terminal(): boolean {
    return this.#terminal;
  }

  /** Handles one text message from the socket. Returns whether the reducer accepted it. */
  receive(data: string): boolean {
    const frame = decodeLiveV2ServerFrame(data);
    // A frame of another session or epoch is not ours to act on, whatever it says.
    if (!frame || frame.sessionId !== this.sessionId || frame.epoch !== this.epoch) return false;
    const payload = frame.payload;
    // Terminal status is latched before the sequence gate: during a gap the reducer waits for a snapshot,
    // but a session that was revoked or closed must still never reconnect by itself.
    if (!this.#terminal && (payload.kind === "closed" || (payload.kind === "error" && isTerminalV2Status(payload)))) {
      this.#terminal = true;
      this.#deps.onEffect({
        kind: "terminal",
        status: { code: payload.code, recoverable: payload.recoverable, ...(payload.retryAfterMs !== undefined ? { retryAfterMs: payload.retryAfterMs } : {}) },
        closed: payload.kind === "closed",
      });
    }
    const before = this.#deps.getTimeline();
    const after = this.#deps.dispatch({ kind: "frame", frame, atMs: this.#deps.now() });
    const accepted =
      after !== before &&
      (payload.kind === "snapshot" ? after.seq === payload.throughSeq && !after.needsResync : after.seq === frame.seq && before.seq !== frame.seq);
    if (after.needsResync && !this.#terminal) this.#requestResync(after.seq);
    if (!accepted) return false;
    this.#scopeRevision = after.scopeRevision;
    switch (payload.kind) {
      case "snapshot":
        this.#lastResyncAtMs = null;
        this.#deps.onEffect({ kind: "snapshot", cuts: after.cuts, phase: after.phase });
        break;
      case "phase":
        this.#deps.onEffect({ kind: "phase", phase: payload });
        if (payload.output === "cut") this.#deps.onEffect({ kind: "cut", generation: payload.outputGeneration });
        else if (payload.output === "playing") this.#deps.onEffect({ kind: "playing", generation: payload.outputGeneration });
        break;
      case "caption":
        // The sequence can advance past an interrupt the reducer refused (an older revision of the segment).
        // Only an interrupt that changed the transcript may touch the playout.
        if (payload.op === "interrupt" && (after.items !== before.items || after.cuts !== before.cuts)) {
          this.#deps.onEffect({ kind: "cut", generation: payload.outputGeneration });
        }
        break;
      case "error":
        if (!isTerminalV2Status(payload)) this.#deps.onEffect({ kind: "soft_error", status: payload });
        break;
      default:
        break;
    }
    return true;
  }

  #requestResync(afterSeq: number): void {
    const now = this.#deps.now();
    if (this.#lastResyncAtMs !== null && now - this.#lastResyncAtMs < RESYNC_RETRY_MS) return;
    this.#lastResyncAtMs = now;
    this.control("resync", { afterSeq });
  }

  /** Sends one client control. Returns false when the socket is closed or the frame is over the size limit. */
  control<K extends ControlKind>(kind: K, args: ControlArgs<K>): boolean {
    this.#eventSerial += 1;
    const random =
      typeof crypto !== "undefined" && typeof crypto.randomUUID === "function" ? crypto.randomUUID() : String(Math.random()).slice(2);
    const frame = {
      kind,
      sessionId: this.sessionId,
      epoch: this.epoch,
      scopeRevision: this.#scopeRevision,
      clientEventId: "c" + this.#eventSerial + "-" + random,
      args,
    } as LiveV2ClientFrame;
    const text = encodeLiveV2ClientFrame(frame);
    return text !== null && this.#deps.send(text);
  }
}

const MAX_QUEUED_PROVIDER_EVENTS = 64;

/**
 * Provider events of the OpenAI route on their way to the host. The provider's channel can open before the
 * host's event socket does; events wait here (bounded) instead of being lost, and go out in order once it opens.
 */
export class LiveV2ProviderQueue {
  readonly #waiting: LiveV2ProviderEvent[] = [];

  /** Sends now, or keeps the event for the socket. False only when it could be neither sent nor kept. */
  send(channel: LiveV2Channel | null, event: LiveV2ProviderEvent): boolean {
    if (channel && this.#waiting.length === 0 && channel.control("provider_event", event)) return true;
    if (channel?.terminal || this.#waiting.length >= MAX_QUEUED_PROVIDER_EVENTS) return false;
    this.#waiting.push(event);
    return true;
  }

  flush(channel: LiveV2Channel): void {
    while (this.#waiting.length > 0) {
      const next = this.#waiting[0];
      if (next === undefined || !channel.control("provider_event", next)) return;
      this.#waiting.shift();
    }
  }

  clear(): void {
    this.#waiting.length = 0;
  }
}

export interface LiveV2SessionDeps {
  readonly base: string;
  readonly headers: Readonly<Record<string, string>>;
  readonly wsAuthQuery: () => Promise<string | null>;
  /** False once the person ended or replaced this attempt. */
  readonly isCurrent: () => boolean;
  readonly transport: LiveV2Transport;
  readonly start: LiveV2Start;
  /** Applies the SDP answer of a WebRTC transport. */
  readonly applyAnswer: (sdp: string) => Promise<void>;
  /** The start answer is valid: bind the timeline and the UI to this session before any frame arrives. */
  readonly onStarted: (started: LiveV2Started) => void;
  readonly channel: Omit<LiveV2ChannelDeps, "send">;
  /** One binary message: PCM16 LE mono at the rate the start answer named. */
  readonly onAudio: (pcm: ArrayBuffer) => void;
  readonly onSocketClosed: () => void;
  /** Stops a session the host created for an attempt that is no longer current. */
  readonly abandon: (sessionId: string) => void;
}

export interface LiveV2Session {
  readonly started: LiveV2Started;
  readonly socket: WebSocket;
  readonly channel: LiveV2Channel;
}

/**
 * Starts one v2 session: POST /api/speech/live/v2/sessions, then the event socket /ws/speech/live/v2/{id}.
 * Returns null when the attempt was superseded. A refusal is a LiveVoiceStartError with a cause; the caller
 * shows it and never restarts on another wire by itself.
 */
export async function openLiveV2Session(deps: LiveV2SessionDeps): Promise<LiveV2Session | null> {
  const response = await fetch(deps.base + "/api/speech/live/v2/sessions", {
    method: "POST",
    headers: deps.headers,
    body: JSON.stringify(deps.start),
  });
  if (!response.ok) {
    const body = (await response.json().catch(() => null)) as { message?: unknown } | null;
    if (!deps.isCurrent()) return null;
    throw new LiveVoiceStartError(causeFromHttpStatus(response.status), typeof body?.message === "string" ? body.message : "HTTP " + response.status);
  }
  const raw: unknown = await response.json().catch(() => null);
  const started = parseLiveV2Started(raw, deps.transport);
  if (!deps.isCurrent()) {
    if (started) deps.abandon(started.sessionId);
    return null;
  }
  if (!started) throw new LiveVoiceStartError("start_failed", "The host's Live v2 start answer is not valid.");
  let handedOver = false;
  try {
    if (started.media.kind === "codex_webrtc" || started.media.kind === "openai_webrtc") {
      await deps.applyAnswer(started.media.answer);
    }
    const authQuery = deps.isCurrent() ? await deps.wsAuthQuery() : null;
    if (!deps.isCurrent()) return null;
    if (!authQuery) throw new LiveVoiceStartError("not_allowed", "Live voice could not authenticate its event socket.");
    deps.onStarted(started);
    // Connected means the event socket is open: a socket that never opens is a failed attempt.
    const socket = await openLiveVoiceSocket(deps.base, "/ws/speech/live/v2/" + encodeURIComponent(started.sessionId), authQuery);
    if (!deps.isCurrent()) {
      socket.close();
      return null;
    }
    const channel = new LiveV2Channel(started, {
      ...deps.channel,
      send: (text) => {
        if (socket.readyState !== WebSocket.OPEN) return false;
        try {
          socket.send(text);
          return true;
        } catch {
          return false;
        }
      },
    });
    socket.onmessage = (msg: MessageEvent) => {
      if (!deps.isCurrent()) return;
      if (typeof msg.data === "string") channel.receive(msg.data);
      else if (msg.data instanceof ArrayBuffer) deps.onAudio(msg.data);
    };
    socket.onclose = () => {
      if (deps.isCurrent()) deps.onSocketClosed();
    };
    handedOver = true;
    return { started, socket, channel };
  } finally {
    if (!handedOver) deps.abandon(started.sessionId);
  }
}

export interface LiveV2EffectDeps {
  readonly patch: (patch: Partial<LiveVoiceUiSnapshot>) => void;
  readonly audio: () => HTMLAudioElement | null;
  readonly pcm: () => LivePcmPlayer | null;
  readonly channel: () => LiveV2Channel | null;
  /** The output generation that is playing through the PCM path. */
  readonly generation: { current: string };
  readonly onIdle: () => void;
  /** The host ended the session for good. */
  readonly onTerminal: (status: LiveV2Status, closed: boolean) => void;
}

function phasePatch(phase: LiveV2Phase): Partial<LiveVoiceUiSnapshot> {
  const state = phase.output === "playing" ? "speaking" : phase.output === "thinking" ? "thinking" : phase.output === "cut" ? "interrupted" : "listening";
  return { phase: { input: phase.input, output: phase.output }, state, vadActive: phase.input === "speech" };
}

/** Carries out what an accepted v2 frame means for the session state and the playout. */
export function applyLiveV2Effect(effect: LiveV2Effect, deps: LiveV2EffectDeps): void {
  switch (effect.kind) {
    case "phase":
      deps.patch(phasePatch(effect.phase));
      if (effect.phase.output === "idle") deps.onIdle();
      break;
    case "cut": {
      const generation = effect.generation ?? deps.generation.current;
      // A cut of a generation that is not the one playing (an older reply) must not silence the current reply.
      if (generation !== deps.generation.current) {
        deps.pcm()?.cut(generation);
        break;
      }
      const pcm = deps.pcm();
      cutAssistantOutputWithRamp(deps.audio(), generation);
      pcm?.cut(generation);
      // Report what was really heard only when the output path can measure it.
      if (pcm && effect.generation) deps.channel()?.control("playback", { outputGeneration: effect.generation, heardMs: pcm.heardMs(effect.generation) });
      deps.patch({ interruptedAtMs: Date.now() });
      break;
    }
    case "playing":
      if (effect.generation) deps.generation.current = effect.generation;
      resumeAssistantOutput(deps.audio(), effect.generation);
      break;
    case "snapshot": {
      // A snapshot rebuilds the transcript and may carry no phase. The generation that is playing is cut when the
      // snapshot lists it, whether or not the cut frame itself was lost.
      if (effect.phase) deps.patch(phasePatch(effect.phase));
      for (const generation of effect.cuts) deps.pcm()?.cut(generation);
      if (effect.cuts.includes(deps.generation.current) || effect.phase?.output === "cut") {
        cutAssistantOutputWithRamp(deps.audio(), deps.generation.current);
        deps.patch({ interruptedAtMs: Date.now() });
      }
      break;
    }
    case "soft_error":
      deps.patch({ noticeCause: causeFromV2Status(effect.status) });
      break;
    case "terminal":
      deps.onTerminal(effect.status, effect.closed);
      break;
  }
}

export interface LiveV2ConnectDeps extends Omit<LiveV2SessionDeps, "transport" | "start" | "onAudio"> {
  readonly transport: LiveV2Transport;
  readonly targetRef: string | null;
  readonly voice: string;
  readonly locale: string | undefined;
  /** Opens the peer and the microphone of a WebRTC transport; undefined when unsupported or superseded. */
  readonly openWebRtc: () => Promise<string | undefined>;
  /** OpenAI route: wires the provider's events channel before the answer is applied. */
  readonly wireProviderChannel: () => void;
  readonly startCapture: (send: (frame: Uint8Array) => void, maxSeconds: number, limited: boolean) => Promise<void>;
  /** Hands the session's socket, channel and PCM output to the caller, which owns their lifetime. */
  readonly adopt: (session: LiveV2Session, pcm: LivePcmPlayer | null) => void;
  readonly generation: { readonly current: string };
}

/** One v2 session with its media: WebRTC for the Codex and OpenAI routes, PCM frames for Gemini and on-device. */
export async function connectLiveV2(deps: LiveV2ConnectDeps): Promise<void> {
  const transport = deps.transport;
  if (!deps.targetRef) throw new LiveVoiceStartError("start_failed", "No target for this call.");
  let media: LiveV2Offer;
  if (transport === "codex_webrtc" || transport === "openai_webrtc") {
    const offer = await deps.openWebRtc();
    if (!deps.isCurrent()) return;
    if (offer === undefined) throw new LiveVoiceStartError("transport_unavailable", "WebRTC is not available in this browser.");
    if (transport === "openai_webrtc") deps.wireProviderChannel();
    media = { kind: transport, offer };
  } else {
    media = { kind: transport, format: "pcm16", sampleRateHz: LIVE_V2_PCM_SAMPLE_RATE_HZ };
  }
  let pcm: LivePcmPlayer | null = null;
  const session = await openLiveV2Session({
    ...deps,
    start: buildLiveV2Start({ targetRef: deps.targetRef, media, voice: deps.voice, locale: deps.locale }),
    onAudio: (bytes) => pcm?.enqueue(bytes, deps.generation.current),
  });
  if (!session || !deps.isCurrent()) return;
  const answer = session.started.media;
  if (answer.kind === "gemini_pcm" || answer.kind === "local_stt") pcm = createLivePcmPlayer(answer.sampleRateHz);
  deps.adopt(session, pcm);
  if (pcm || answer.kind === "local_stt") {
    const limited = answer.kind === "local_stt";
    await deps.startCapture(
      (frame) => {
        if (session.socket.readyState === WebSocket.OPEN) session.socket.send(frame);
      },
      limited ? LIVE_CAPTURE_LIMIT_SECONDS : 3_600,
      limited,
    );
  }
}

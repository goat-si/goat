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
import { openLiveV2Socket, reattachLiveV2Socket } from "./liveVoiceV2Reattach.ts";
import { isLiveV2Enabled, type LiveVoiceTransportPreference } from "./liveVoicePreferences.ts";
import { cutAssistantOutputWithRamp, resumeAssistantOutput } from "./liveVoiceAudioMeter.ts";
import { eventSocketAuthError, postLiveVoiceStart, postLiveVoiceStop } from "./liveVoiceCapabilities.ts";
import { createLivePcmPlayer, type LivePcmPlayer } from "./liveVoicePcm.ts";
import { causeFromHttpStatus, causeFromV2Status, isTerminalV2Status, LIVE_CAPTURE_LIMIT_SECONDS, LiveVoiceStartError } from "./liveVoiceRecovery.ts";
import type { LiveVoiceUiSnapshot } from "./liveVoiceStore.ts";
import "../i18n/groups/composerView.ts";
import { webT } from "../i18n/index.ts";

/** crates/goat2-contracts/src/live_voice_v2.rs: LIVE_V2_SERVER_MAX_BYTES and LIVE_V2_CLIENT_MAX_BYTES. */
export const LIVE_V2_SERVER_MAX_BYTES = 256 * 1024;
export const LIVE_V2_CLIENT_MAX_BYTES = 32 * 1024;
export const LIVE_V2_PCM_SAMPLE_RATE_HZ = 16_000;
const RESYNC_RETRY_MS = 3_000;
const LIVE_V2_SWITCH_WATCH_MS = 2_000;

const TRANSPORTS: readonly LiveV2Transport[] = ["codex_webrtc", "openai_webrtc", "gemini_pcm", "xai_pcm", "local_stt"];
const PROVIDERS = ["codex", "openai", "gemini", "xai", "elevenlabs", "local"];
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
/** A Rust u64 the contract caps at the largest integer a JSON number carries exactly (a time in milliseconds). */
const isSafeCount = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
const optional = (value: unknown, check: (v: unknown) => boolean) => value === undefined || check(value);
const oneOf = (list: readonly string[]) => (value: unknown) => typeof value === "string" && list.includes(value);
const listOf = (value: unknown, check: (v: unknown) => boolean) => Array.isArray(value) && value.every(check);

const FEATURE_KEYS = ["canType", "canSaveSummary", "workScopes", "playbackFeedback", "observations"];
const DESCRIPTOR_KEYS = [...FEATURE_KEYS, "transports", "providers", "unavailableReason"];

/** The descriptor of GET /api/speech/live/v2/capabilities. Anything malformed means "no v2". */
export function parseLiveV2Capabilities(value: unknown): LiveV2Capabilities | null {
  if (!isRec(value) || !only(value, DESCRIPTOR_KEYS)) return null;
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
  grok_live: "xai_pcm",
};
/** "auto" keeps the v1 order. Paid PCM routes (Gemini, Grok) are used only when the person chose them. */
const AUTO_ORDER: readonly LiveV2Transport[] = ["codex_webrtc", "openai_webrtc", "local_stt"];
const V2_TO_V1: Readonly<Record<LiveV2Transport, LiveVoiceTransportKind>> = {
  codex_webrtc: "codex_webrtc_v3_byos",
  openai_webrtc: "byok_realtime",
  gemini_pcm: "composable_pipeline",
  xai_pcm: "composable_pipeline",
  local_stt: "composable_pipeline",
};

/** The v1 transport name the rest of the UI knows for a v2 transport (connection line, settings). */
export function liveV1KindForV2(transport: LiveV2Transport): LiveVoiceTransportKind {
  return V2_TO_V1[transport];
}

/** Paid v2 PCM routes (Gemini, Grok) are pinned to one session and restart when moving threads. */
export function isLiveV2PinnedPcmTransport(transport: LiveV2Transport | null): boolean {
  return transport === "gemini_pcm" || transport === "xai_pcm";
}

/** True when the user explicitly selected a v2-only direct route (Gemini or Grok) that this host cannot offer. */
export function isLiveV2DirectRouteMissing(
  preference: LiveVoiceTransportPreference,
  v2Transport: LiveV2Transport | null,
): boolean {
  return (
    (preference === "gemini_live" && v2Transport !== "gemini_pcm") ||
    (preference === "grok_live" && v2Transport !== "xai_pcm")
  );
}

/**
 * The v2 transport to use, or null to stay on v1. An explicit preference maps to its v2 twin and never to a
 * different provider; "auto" keeps the v1 order and never picks Gemini. The kill switch turns every route off.
 */
export function pickLiveV2Transport(
  preference: LiveVoiceTransportPreference,
  descriptor: LiveV2Capabilities | null,
): LiveV2Transport | null {
  if (!descriptor || descriptor.unavailableReason !== undefined || descriptor.transports.length === 0) return null;
  const picked =
    preference !== "auto"
      ? descriptor.transports.includes(PREFERENCE_TO_V2[preference])
        ? PREFERENCE_TO_V2[preference]
        : null
      : (AUTO_ORDER.find((transport) => descriptor.transports.includes(transport)) ?? null);
  return isLiveV2Enabled() ? picked : null;
}

/** A name the host's target resolver takes (http.rs target_kind): not empty, no surrounding space, no colon. */
const isTargetName = (id: string) => id.length > 0 && id.trim() === id && !id.includes(":");

/**
 * The target reference of a v2 start, in the host's canonical forms (live_actions/scope.rs): "thread:<id>",
 * "bot:<id>" for a bot's default session, "bot:<id>:thread:<id>" for one of its chat tabs. Null when the target
 * cannot be named on the v2 wire (the unsaved "new" thread of an empty composer, a machine-scoped id): such a
 * call stays on v1. botSessionThreadId: the bot's default session thread, when this page knows it.
 */
export function liveV2TargetRef(mode: LiveVoiceMode, threadId: string | null, botId: string | null, botSessionThreadId?: string | null): string | null {
  if (mode !== "bot_live") return threadId && isTargetName(threadId) ? "thread:" + threadId : null;
  if (!botId || !isTargetName(botId)) return null;
  if (!threadId || threadId === botSessionThreadId) return "bot:" + botId;
  return isTargetName(threadId) ? "bot:" + botId + ":thread:" + threadId : null;
}

/** The scope kind of a canonical target reference. */
function scopeOf(targetRef: string): "thread" | "bot" {
  return targetRef.startsWith("bot:") ? "bot" : "thread";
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
    return only(value, ["kind", "answer"]) && typeof value["answer"] === "string" && value["answer"].length >= 1 && value["answer"].length <= 65_536;
  }
  if (value["kind"] === "gemini_pcm" || value["kind"] === "xai_pcm" || value["kind"] === "local_stt") {
    return (
      only(value, ["kind", "format", "sampleRateHz"]) &&
      value["format"] === "pcm16" &&
      isCount(value["sampleRateHz"]) &&
      value["sampleRateHz"] >= 8_000 &&
      value["sampleRateHz"] <= 96_000
    );
  }
  return false;
}

const STARTED_KEYS = ["sessionId", "epoch", "scopeRevision", "acceptedFeatures", "media", "expiresAt", "linkedChatsAllowed"];

/** The start answer, checked against the transport that was offered. */
export function parseLiveV2Started(value: unknown, offered: LiveV2Transport): LiveV2Started | null {
  if (!isRec(value) || !only(value, STARTED_KEYS)) return null;
  if (!isId(value["sessionId"]) || !isId(value["epoch"]) || !isCount(value["scopeRevision"])) return null;
  // expiresAt is a wall-clock time in milliseconds (a u64 up to 2^53 - 1), far beyond a u32 counter.
  if (!isSafeCount(value["expiresAt"]) || !isMedia(value["media"]) || value["media"].kind !== offered) return null;
  const features = value["acceptedFeatures"];
  if (
    !optional(value["linkedChatsAllowed"], (v) => typeof v === "boolean") ||
    !isRec(features) ||
    !only(features, FEATURE_KEYS) ||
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

// A payload carries its "kind" tag. The same struct nested in a snapshot does not, and the host's decoder
// (deny_unknown_fields) refuses a tag there like any other unknown field.
const CAPTION_FIELDS = ["turnId", "outputGeneration", "role", "segmentId", "utteranceId", "rev", "op", "text", "reason", "heardMs", "heardChars", "clientEventId"];
const CAPTION_KEYS = ["kind", ...CAPTION_FIELDS];
const PHASE_KEYS = ["kind", "turnId", "outputGeneration", "input", "output", "reason"];
const WORK_FIELDS = ["jobId", "revision", "state", "targetRef", "title", "activity", "summary", "links", "requestId", "approval", "actions", "noticeId", "resultCode"];
const WORK_KEYS = ["kind", ...WORK_FIELDS];
const STATUS_KEYS = ["kind", "code", "recoverable", "retryAfterMs"];
const SNAPSHOT_KEYS = ["kind", "throughSeq", "activeSegments", "recentFinals", "generations", "jobs", "notices"];

/** One caption. inSnapshot: a snapshot segment carries complete text, whatever its op, and no payload tag. */
function isCaption(p: Rec, inSnapshot = false): boolean {
  // Only assistant output can be interrupted; append and replace always carry text (validate_payload in the contract).
  if (p["op"] === "interrupt" && p["role"] !== "assistant") return false;
  if ((inSnapshot || p["op"] === "append" || p["op"] === "replace") && p["text"] === undefined) return false;
  return (
    only(p, inSnapshot ? CAPTION_FIELDS : CAPTION_KEYS) &&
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

/** The exact payload an approval runs. A job whose payload is damaged is refused whole: it must never be approvable. */
const isApproval = (p: unknown) => isRec(p) && only(p, ["action", "text", "digest"]) && isId(p["action"]) && isInput(p["text"]) && isId(p["digest"]);

/** One job. inSnapshot: the job of a snapshot carries no payload tag. */
function isWork(p: Rec, inSnapshot = false): boolean {
  return (
    only(p, inSnapshot ? WORK_FIELDS : WORK_KEYS) &&
    isId(p["jobId"]) &&
    isCount(p["revision"]) &&
    oneOf(WORK_STATES)(p["state"]) &&
    isId(p["targetRef"]) &&
    isInput(p["title"]) &&
    optional(p["activity"], oneOf(ACTIVITIES)) &&
    optional(p["summary"], isText) &&
    listOf(p["links"], (link) => isRec(link) && only(link, ["kind", "targetRef", "label"]) && oneOf(LINK_KINDS)(link["kind"]) && isId(link["targetRef"]) && isInput(link["label"])) &&
    optional(p["requestId"], isId) &&
    optional(p["approval"], isApproval) &&
    listOf(p["actions"], oneOf(ACTIONS)) &&
    optional(p["noticeId"], isId) &&
    optional(p["resultCode"], isId)
  );
}

function isStatus(p: Rec): boolean {
  return only(p, STATUS_KEYS) && oneOf(CODES)(p["code"]) && typeof p["recoverable"] === "boolean" && optional(p["retryAfterMs"], isCount);
}

/** The body of a refused v2 start: a status without a payload tag. Null when the host answered anything else. */
export function parseLiveV2Refusal(value: unknown): LiveV2Status | null {
  return isRec(value) && value["kind"] === undefined && isStatus(value) ? (value as unknown as LiveV2Status) : null;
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
    listOf(p["jobs"], (job) => isRec(job) && isWork(job, true)) &&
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
  /**
   * Output of this generation stops now (phase cut or an interrupt caption). current: the frame named no
   * generation and is about the reply that is playing. With neither, no output is touched.
   */
  | { readonly kind: "cut"; readonly generation: string | undefined; readonly current: boolean }
  /** A reply is playing; a cut that belongs to another generation ends. */
  | { readonly kind: "playing"; readonly generation: string | undefined }
  /** A snapshot replaced the timeline; these generations are cut. playing: its newest generation, when not cut. */
  | { readonly kind: "snapshot"; readonly cuts: readonly string[]; readonly phase: LiveV2Phase | undefined; readonly playing: string | undefined }
  /** A recoverable error: the call continues. */
  | { readonly kind: "soft_error"; readonly status: LiveV2Status }
  /** The host did not carry out a scope change: the session is not bound to the target the screen names. */
  | { readonly kind: "scope_refused" }
  /** The session is over for good; never reconnect by itself. */
  | { readonly kind: "terminal"; readonly status: LiveV2Status; readonly closed: boolean };

export interface LiveV2ChannelDeps {
  /** Sends one text frame; false when the socket is not open. */
  readonly send: (text: string) => boolean;
  readonly dispatch: (event: LiveTimelineEvent) => LiveTimeline;
  readonly getTimeline: () => LiveTimeline;
  readonly now: () => number;
  readonly onEffect: (effect: LiveV2Effect) => void;
  /** A scope change finished and what it held went out: events that waited elsewhere may follow now. */
  readonly onScopeSettled?: (() => void) | undefined;
}

type ControlKind = LiveV2ClientFrame["kind"];
type ControlArgs<K extends ControlKind> = Extract<LiveV2ClientFrame, { kind: K }>["args"];
/**
 * What happened to one control: the socket took it, it waits for the host to finish a scope change (the
 * channel reports its fate later), the socket is not open, no socket could ever carry it, or it is a work proposal
 * this session may not make (another target, or a read-only session).
 */
export type LiveV2Delivery = "sent" | "held" | "closed" | "too_large" | "refused";

const MAX_TRACKED_OUTPUTS = 256;
/** Controls kept while the host moves the session to another target. */
const MAX_HELD_CONTROLS = 64;

interface HeldControl {
  readonly kind: ControlKind;
  readonly args: unknown;
  readonly clientEventId: string;
  readonly settled: ((delivered: boolean) => void) | undefined;
}

/**
 * A scope change the host has not acknowledged yet. from: the revision the select_scope frame carried; the
 * host answers a success with a snapshot stamped from + 1. next: a newer target the person chose meanwhile.
 */
interface ScopeSwitch {
  readonly from: number;
  readonly target: string;
  next: string | null;
}

/** Sets the newest value of a bounded map; the oldest entry leaves when it is full. */
function remember(map: Map<string, string>, key: string, value: string): void {
  map.delete(key);
  map.set(key, value);
  const oldest = map.size > MAX_TRACKED_OUTPUTS ? map.keys().next().value : undefined;
  if (oldest !== undefined) map.delete(oldest);
}

/** One v2 session's control and event channel, bound to the session and epoch the start answer named. */
export class LiveV2Channel {
  readonly sessionId: string;
  readonly epoch: string;
  /** The session accepted playback feedback. The host refuses a control of a feature it did not accept. */
  readonly playbackFeedback: boolean;
  /** The scopes this session may propose work in; empty on a read-only session (v2.rs Request::check). */
  readonly #workScopes: readonly string[];
  readonly #deps: LiveV2ChannelDeps;
  #scopeRevision: number;
  /** The target the host has bound this session to, as last acknowledged. */
  #target: string | null;
  #switch: ScopeSwitch | null = null;
  readonly #held: HeldControl[] = [];
  #terminal = false;
  #lastResyncAtMs: number | null = null;
  #eventSerial = 0;
  // What is audible is a matter of turns and generations, never of captions: a reply can play before its
  // first caption and long after its last one. These follow the accepted phase and caption frames.
  /** The turn of the newest "playing" phase: the output that can be heard now. */
  #playingTurn: string | undefined;
  /** The newest generation the host named for a turn. */
  readonly #turnGeneration = new Map<string, string>();
  /** The generation a segment belongs to: the one its caption named, or the one its turn had when it appeared. */
  readonly #segmentGeneration = new Map<string, string>();

  constructor(
    started: Pick<LiveV2Started, "sessionId" | "epoch" | "scopeRevision"> & Partial<Pick<LiveV2Started, "acceptedFeatures">> & { readonly targetRef?: string | undefined },
    deps: LiveV2ChannelDeps,
  ) {
    this.sessionId = started.sessionId;
    this.epoch = started.epoch;
    this.playbackFeedback = started.acceptedFeatures?.playbackFeedback === true;
    this.#workScopes = started.acceptedFeatures?.workScopes ?? [];
    this.#scopeRevision = started.scopeRevision;
    this.#target = started.targetRef ?? null;
    this.#deps = deps;
  }

  get terminal(): boolean {
    return this.#terminal;
  }

  /** The target the session is bound to, or will be once the host acknowledges the scope change in flight. */
  get target(): string | null {
    return this.#switch ? (this.#switch.next ?? this.#switch.target) : this.#target;
  }

  /** A scope change waits for the host's acknowledgement; controls are held until it arrives. */
  get switching(): boolean {
    return this.#switch !== null;
  }

  /** Whether the host would take a work proposal for this target: it is the bound one and the session may propose there. */
  canPropose(targetRef: string): boolean {
    return !this.#terminal && targetRef === this.target && this.#workScopes.includes(scopeOf(targetRef));
  }

  /**
   * Moves the session to another target. The host refuses a control stamped with the old revision once the
   * move is done, and an action while it is in progress, so every control from now on waits until the host's
   * snapshot of the new revision arrives (or the move fails). A second move during the first one is sent when
   * the first is acknowledged; the host refuses two at once.
   */
  selectScope(targetRef: string): boolean {
    if (this.#terminal) return false;
    if (this.#switch) {
      this.#switch.next = targetRef === this.#switch.target ? null : targetRef;
      return true;
    }
    if (targetRef === this.#target) return true;
    return this.#beginSwitch(targetRef);
  }

  #beginSwitch(targetRef: string): boolean {
    const from = this.#scopeRevision;
    if (this.#send("select_scope", { targetRef }, this.#nextEventId()) !== "sent") return false;
    this.#switch = { from, target: targetRef, next: null };
    return true;
  }

  /**
   * The move did not happen (the host refused it, or never answered): what was held is lost, never sent to a
   * scope it was not meant for. The caller restarts the session on the target the screen names.
   */
  abandonScopeSwitch(): void {
    this.#switch = null;
    for (const lost of this.#held.splice(0)) lost.settled?.(false);
  }

  /**
   * The host acknowledged the move: a newer pending target goes next, otherwise what was held goes out in order.
   * False when the next move could not be sent: the session is then bound to neither target the person chose.
   */
  #finishSwitch(): boolean {
    const done = this.#switch;
    if (!done) return true;
    this.#switch = null;
    this.#target = done.target;
    if (done.next !== null && done.next !== done.target) {
      if (this.#beginSwitch(done.next)) return true;
      this.abandonScopeSwitch();
      this.#deps.onEffect({ kind: "scope_refused" });
      return false;
    }
    for (const held of this.#held.splice(0)) {
      // Approvals and jobs belong to the scope they were shown in; the host cleared them with the move. A tool
      // proposal for another target would be refused. Neither is sent to the new scope.
      // A held resync is answered by the snapshot that acknowledged the move.
      const stale =
        held.kind === "resync" ||
        held.kind === "decide" ||
        held.kind === "cancel_job" ||
        held.kind === "select_scope" ||
        (held.kind === "provider_event" && (held.args as LiveV2ProviderEvent).type === "tool_proposal" && (held.args as { targetRef: string }).targetRef !== this.#target);
      const result = stale ? "closed" : this.#send(held.kind, held.args as ControlArgs<ControlKind>, held.clientEventId);
      held.settled?.(result === "sent");
    }
    this.#deps.onScopeSettled?.();
    return true;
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
      this.abandonScopeSwitch();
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
    if (this.#switch && after.scopeRevision > this.#switch.from) {
      if (!this.#finishSwitch()) return true;
    } else if (this.#switch && payload.kind === "error" && after.scopeRevision === this.#switch.from && SCOPE_REFUSALS.includes(payload.code)) {
      // An error at the old revision while a move waits: the host refused the move (or a control sent just
      // before it). Either way the session cannot be trusted to follow the screen; the caller starts a new one
      // and this error raises no notice of its own.
      this.abandonScopeSwitch();
      this.#deps.onEffect({ kind: "scope_refused" });
      return true;
    }
    switch (payload.kind) {
      case "snapshot": {
        this.#lastResyncAtMs = null;
        for (const g of payload.generations) remember(this.#turnGeneration, g.turnId, g.outputGeneration);
        for (const { caption } of [...payload.recentFinals, ...payload.activeSegments]) {
          if (caption.role === "assistant" && caption.outputGeneration) remember(this.#segmentGeneration, caption.segmentId, caption.outputGeneration);
        }
        // The host sends audio right after a snapshot, for its newest generation when that one is not cut
        // (ws.rs): the phase frame that announced it may be the very frame that was lost.
        const newest = payload.generations.at(-1);
        const playing = newest && !newest.cut ? newest : undefined;
        if (playing) this.#playingTurn = playing.turnId;
        this.#deps.onEffect({ kind: "snapshot", cuts: after.cuts, phase: after.phase, playing: playing?.outputGeneration });
        break;
      }
      case "phase": {
        if (payload.outputGeneration) remember(this.#turnGeneration, payload.turnId, payload.outputGeneration);
        if (payload.output === "playing") this.#playingTurn = payload.turnId;
        this.#deps.onEffect({ kind: "phase", phase: payload });
        if (payload.output === "cut") {
          // A cut that names no generation takes the one its turn has. When the host never named one, the cut
          // is about the output of now unless another turn is known to be the one playing.
          const generation = payload.outputGeneration ?? this.#turnGeneration.get(payload.turnId);
          const current = generation === undefined && (this.#playingTurn === undefined || this.#playingTurn === payload.turnId);
          this.#deps.onEffect({ kind: "cut", generation, current });
        } else if (payload.output === "playing") this.#deps.onEffect({ kind: "playing", generation: payload.outputGeneration });
        break;
      }
      case "caption": {
        if (payload.role !== "assistant") break;
        if (payload.op !== "interrupt") {
          if (payload.outputGeneration) {
            remember(this.#turnGeneration, payload.turnId, payload.outputGeneration);
            remember(this.#segmentGeneration, payload.segmentId, payload.outputGeneration);
          } else if (!this.#segmentGeneration.has(payload.segmentId)) {
            const generation = this.#turnGeneration.get(payload.turnId);
            if (generation !== undefined) remember(this.#segmentGeneration, payload.segmentId, generation);
          }
          break;
        }
        // The sequence can advance past an interrupt the reducer refused (an older revision of the segment),
        // and a later revision may only realign a segment that was cut long ago. The playout is touched only
        // when this frame is what cut the segment, and only for the output that segment belongs to: an
        // interrupt of an earlier reply must never silence the reply that is playing now, and the interrupt of
        // the reply that is playing must cut it even when its text was already final.
        const addressed = (timeline: LiveTimeline) => timeline.segments.find((s) => s.role === "assistant" && s.itemId === payload.segmentId);
        const was = addressed(before);
        const newlyCut = after.cuts !== before.cuts || (was !== undefined && was.status !== "interrupted" && addressed(after)?.status === "interrupted");
        if (!newlyCut) break;
        const turn = was?.turn ?? payload.turnId;
        const generation = payload.outputGeneration ?? was?.generation ?? this.#segmentGeneration.get(payload.segmentId) ?? this.#turnGeneration.get(turn);
        // No generation was ever named for this segment or its turn: it is the audible output only when its
        // turn is the one playing. Whether its text is still open says nothing about what is heard.
        this.#deps.onEffect({ kind: "cut", generation, current: generation === undefined && turn === this.#playingTurn });
        break;
      }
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

  #nextEventId(): string {
    this.#eventSerial += 1;
    const random =
      typeof crypto !== "undefined" && typeof crypto.randomUUID === "function" ? crypto.randomUUID() : String(Math.random()).slice(2);
    return "c" + this.#eventSerial + "-" + random;
  }

  /** Encodes one control with the revision the host holds now and hands it to the socket. */
  #send<K extends ControlKind>(kind: K, args: ControlArgs<K>, clientEventId: string): LiveV2Delivery {
    const frame = { kind, sessionId: this.sessionId, epoch: this.epoch, scopeRevision: this.#scopeRevision, clientEventId, args } as LiveV2ClientFrame;
    const text = encodeLiveV2ClientFrame(frame);
    if (text === null) return "too_large";
    return this.#deps.send(text) ? "sent" : "closed";
  }

  /**
   * Sends one client control and says what became of it. While a scope change waits for the host, the control
   * is held ("held") and settled reports later, once, whether it reached the host. Otherwise settled is not called.
   */
  deliver<K extends ControlKind>(kind: K, args: ControlArgs<K>, settled?: (delivered: boolean) => void): LiveV2Delivery {
    // A proposal is checked against the session's own answer, also when it waited for the socket to open.
    const proposal = kind === "provider_event" && (args as LiveV2ProviderEvent).type === "tool_proposal" ? (args as { targetRef: string }).targetRef : null;
    if (proposal !== null && !this.canPropose(proposal)) return "refused";
    const clientEventId = this.#nextEventId();
    if (!this.#switch) return this.#send(kind, args, clientEventId);
    if (this.#terminal) return "closed";
    const probe = encodeLiveV2ClientFrame({ kind, sessionId: this.sessionId, epoch: this.epoch, scopeRevision: U32_MAX, clientEventId, args } as LiveV2ClientFrame);
    if (probe === null) return "too_large";
    if (this.#held.length >= MAX_HELD_CONTROLS) return "closed";
    this.#held.push({ kind, args, clientEventId, settled });
    return "held";
  }

  /** Sends (or holds, during a scope change) one client control. False when it can never reach the host. */
  control<K extends ControlKind>(kind: K, args: ControlArgs<K>): boolean {
    const result = this.deliver(kind, args);
    return result === "sent" || result === "held";
  }
}

/** Error codes with which the host answers a select_scope it will not carry out. */
const SCOPE_REFUSALS: readonly string[] = ["not_allowed", "invalid_frame", "scope_changed"];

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
  /** The session is gone with its socket: it could not be, or must not be, taken up again. */
  readonly onSocketClosed: () => void;
  /** The socket was lost while the call goes on (null), or a new one carries the same session. */
  readonly onReattach: (socket: WebSocket | null) => void;
  /** When this page last let go of a host session: the host may still hold its microphone for it. */
  readonly releasedAtMs: number;
  /** The rollout switch was turned off while this session ran: the caller ends the call. */
  readonly onSwitchedOff: () => void;
}

export interface LiveV2Session {
  readonly started: LiveV2Started;
  /** The first socket. onReattach names the ones that replace it. */
  readonly socket: WebSocket;
  readonly channel: LiveV2Channel;
  /** Sends one PCM frame of the microphone, while the socket is open and the wire is still switched on. */
  readonly sendAudio: (frame: Uint8Array) => void;
}

/**
 * Starts one v2 session: POST /api/speech/live/v2/sessions, then the event socket /ws/speech/live/v2/{id}.
 * Returns null when the attempt was superseded. A refusal is a LiveVoiceStartError with a cause; the caller
 * shows it and never restarts on another wire by itself.
 */
export async function openLiveV2Session(deps: LiveV2SessionDeps): Promise<LiveV2Session | null> {
  // The switch may be turned off while the microphone or the peer is being opened, or while a busy host is
  // asked again: nothing is posted from then on, and a session the host still created is let go.
  const switchedOff = () => new LiveVoiceStartError("transport_unavailable", webT("composerView.liveV2Off"));
  // Read at every step: the kill switch can be set while a start is under way.
  const allowed = isLiveV2Enabled;
  const release = (started: LiveV2Started) => void postLiveVoiceStop(deps.base, started.sessionId, 2);
  if (!allowed()) throw switchedOff();
  const response = await postLiveVoiceStart(deps.base + "/api/speech/live/v2/sessions", deps.headers, JSON.stringify(deps.start), {
    releasedAtMs: deps.releasedAtMs,
    isCurrent: () => deps.isCurrent() && allowed(),
  });
  if (!allowed()) {
    const orphan = response.ok ? parseLiveV2Started(await response.json().catch(() => null), deps.transport) : null;
    if (orphan) release(orphan);
    if (!deps.isCurrent()) return null;
    throw switchedOff();
  }
  if (!response.ok) {
    const body: unknown = await response.json().catch(() => null);
    if (!deps.isCurrent()) return null;
    // The host refuses with a status (code, recoverable); anything else is read from the HTTP status alone.
    const refusal = parseLiveV2Refusal(body);
    const message = isRec(body) && typeof body["message"] === "string" ? body["message"] : "HTTP " + response.status + (refusal ? " " + refusal.code : "");
    throw new LiveVoiceStartError(refusal ? causeFromV2Status(refusal) : causeFromHttpStatus(response.status), message);
  }
  const raw: unknown = await response.json().catch(() => null);
  const started = parseLiveV2Started(raw, deps.transport);
  if (!deps.isCurrent()) {
    if (started) release(started);
    return null;
  }
  if (!started) throw new LiveVoiceStartError("start_failed", webT("composerView.liveV2BadStart"));
  // Once its socket is attached a session ends when that socket closes. Before that it has to be released.
  let attached = false;
  try {
    // The switch is read again after every wait, before the answer can activate the peer and before the socket.
    if (!allowed()) throw switchedOff();
    if (started.media.kind === "codex_webrtc" || started.media.kind === "openai_webrtc") {
      await deps.applyAnswer(started.media.answer);
    }
    const authQuery = deps.isCurrent() ? await deps.wsAuthQuery() : null;
    if (!deps.isCurrent()) return null;
    if (!allowed()) throw switchedOff();
    if (!authQuery) throw eventSocketAuthError();
    deps.onStarted(started);
    // Connected means the event socket is open: a socket that never opens is a failed attempt.
    const first = await openLiveV2Socket(deps.base, started.sessionId, authQuery);
    attached = true;
    if (!deps.isCurrent() || !allowed()) {
      first.close();
      if (!deps.isCurrent()) return null;
      throw switchedOff();
    }
    // With the switch off nothing travels on this wire in either direction, and the call is ended.
    const live = () => {
      if (allowed()) return true;
      deps.onSwitchedOff();
      return false;
    };
    let socket = first;
    const channel = new LiveV2Channel({ ...started, targetRef: deps.start.targetRef }, {
      ...deps.channel,
      send: (text) => {
        if (!live() || socket.readyState !== WebSocket.OPEN) return false;
        try {
          socket.send(text);
          return true;
        } catch {
          return false;
        }
      },
    });
    // PCM runs through the socket and ends with it. WebRTC media goes on, and so does the call.
    const outlivesSocket = started.media.kind === "codex_webrtc" || started.media.kind === "openai_webrtc";
    // A call with no traffic (nobody speaking, or its socket is away) still ends soon after the switch turns it off.
    const watch = setInterval(() => {
      if (deps.isCurrent()) live();
      else clearInterval(watch);
    }, LIVE_V2_SWITCH_WATCH_MS);
    const gone = () => {
      clearInterval(watch);
      deps.onSocketClosed();
    };
    const listen = (next: WebSocket) => {
      socket = next;
      next.onmessage = (msg: MessageEvent) => {
        if (!deps.isCurrent() || !live()) return;
        if (typeof msg.data === "string") channel.receive(msg.data);
        else if (msg.data instanceof ArrayBuffer) deps.onAudio(msg.data);
      };
      next.onclose = () => {
        if (deps.isCurrent()) void lost();
      };
    };
    const lost = async () => {
      if (!outlivesSocket || channel.terminal) return gone();
      deps.onReattach(null);
      const next = await reattachLiveV2Socket({ ...deps, sessionId: started.sessionId, wanted: () => deps.isCurrent() && allowed() });
      if (!deps.isCurrent() || !live()) return next?.close();
      if (!next) return gone();
      listen(next);
      deps.onReattach(next);
    };
    listen(first);
    const sendAudio = (frame: Uint8Array) => {
      if (socket.readyState === WebSocket.OPEN && live()) socket.send(frame);
    };
    return { started, socket: first, channel, sendAudio };
  } finally {
    if (!attached) release(started);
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
  /** The host refused or never finished a scope change. */
  readonly onScopeRefused: () => void;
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
      // A cut that names no generation applies to the playing reply only when its frame was about that reply.
      const generation = effect.generation ?? (effect.current ? deps.generation.current : undefined);
      if (generation === undefined) break;
      // A cut of a generation that is not the one playing (an older reply) must not silence the current reply.
      if (generation !== deps.generation.current) {
        deps.pcm()?.cut(generation);
        break;
      }
      const pcm = deps.pcm();
      cutAssistantOutputWithRamp(deps.audio(), generation);
      pcm?.cut(generation);
      // Report what was really heard only when the output path can measure it and the session accepted the report.
      const channel = deps.channel();
      if (pcm && effect.generation && channel?.playbackFeedback) channel.control("playback", { outputGeneration: effect.generation, heardMs: pcm.heardMs(effect.generation) });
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
      if (effect.playing !== undefined && effect.playing !== deps.generation.current) {
        // Audio that follows belongs to this generation: without this it would be filed under the old, cut one.
        deps.generation.current = effect.playing;
        resumeAssistantOutput(deps.audio(), effect.playing);
      }
      if (effect.cuts.includes(deps.generation.current) || effect.phase?.output === "cut") {
        cutAssistantOutputWithRamp(deps.audio(), deps.generation.current);
        deps.patch({ interruptedAtMs: Date.now() });
      }
      break;
    }
    case "soft_error":
      // invalid_frame answers a control that no longer applied (an interrupt of output that already ended):
      // nothing the person did or can act on, so it raises no notice.
      if (effect.status.code !== "invalid_frame") deps.patch({ noticeCause: causeFromV2Status(effect.status) });
      break;
    case "scope_refused":
      deps.onScopeRefused();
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
  if (!deps.targetRef) throw new LiveVoiceStartError("start_failed", webT("composerView.liveNoTarget"));
  let media: LiveV2Offer;
  if (transport === "codex_webrtc" || transport === "openai_webrtc") {
    const offer = await deps.openWebRtc();
    if (!deps.isCurrent()) return;
    if (offer === undefined) throw new LiveVoiceStartError("transport_unavailable", webT("composerView.liveNoWebRtc"));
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
  if (answer.kind === "gemini_pcm" || answer.kind === "xai_pcm" || answer.kind === "local_stt") {
    pcm = createLivePcmPlayer(answer.sampleRateHz);
  }
  deps.adopt(session, pcm);
  if (pcm || answer.kind === "local_stt") {
    const limited = answer.kind === "local_stt";
    await deps.startCapture(
      session.sendAudio,
      limited ? LIVE_CAPTURE_LIMIT_SECONDS : 3_600,
      limited,
    );
  }
}

/** The host answers a move within its own 10 s resolve bound (v2.rs RPC_TIMEOUT); this waits a little longer. */
const SCOPE_SWITCH_TIMEOUT_MS = 12_000;

/** Gives up on a scope change the host never acknowledged and restarts on the target the screen names. */
export function createLiveV2ScopeSwitchWatch(current: () => LiveV2Channel | null, onStuck: () => void) {
  let timer: ReturnType<typeof setTimeout> | null = null;
  const clear = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
  };
  return {
    clear,
    watch(channel: LiveV2Channel): void {
      clear();
      timer = setTimeout(() => {
        timer = null;
        if (current() !== channel || !channel.switching) return;
        channel.abandonScopeSwitch();
        onStuck();
      }, SCOPE_SWITCH_TIMEOUT_MS);
    },
  };
}

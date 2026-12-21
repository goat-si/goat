import { adaptLegacyLiveEvent } from "@goat2/client/live-transcript";
import { liveNow } from "../../state/liveTimeline";
import { decodeMediaEvent, encodeMediaCommand, type MediaCommand } from "./liveMediaBridge";
import {
  checkCall,
  closedCause,
  LiveFailure,
  refusalCause,
  scopeLiveEvent,
  type SpeechIO,
  type SpeechSocket,
} from "./liveSpeech";
import type { LiveErrorCause } from "../../state/liveCall";

export type MobileRtcTransport = "codex_webrtc_v3_byos" | "byok_realtime";

export function pickRtcTransport(snapshot: unknown): MobileRtcTransport | null {
  if (
    !snapshot ||
    typeof snapshot !== "object" ||
    !("transports" in snapshot) ||
    !Array.isArray(snapshot.transports) ||
    !("consumerOauthProxyingAllowed" in snapshot) ||
    snapshot.consumerOauthProxyingAllowed !== false
  )
    throw new Error("Invalid voice capabilities");
  const hasCodex = snapshot.transports.some(
    (item) =>
      item?.transport === "codex_webrtc_v3_byos" &&
      item.authPolicy === "official_app_server_only" &&
      item.available === true,
  );
  if (hasCodex) return "codex_webrtc_v3_byos";
  const hasByok = snapshot.transports.some(
    (item) =>
      item?.transport === "byok_realtime" &&
      item.authPolicy === "explicit_api_key_only" &&
      item.available === true &&
      Array.isArray(item.byokProviders) &&
      item.byokProviders.includes("openai"),
  );
  return hasByok ? "byok_realtime" : null;
}

export function advertisesRtc(snapshot: unknown) {
  return pickRtcTransport(snapshot) !== null;
}

export function hasComposableTransport(snapshot: unknown): boolean {
  if (!snapshot || typeof snapshot !== "object" || !("transports" in snapshot)) return false;
  if (!Array.isArray(snapshot.transports)) return false;
  return snapshot.transports.some(
    (item) => item?.transport === "composable_pipeline" && item?.available === true,
  );
}

export function hasAnyAvailableTransport(snapshot: unknown): boolean {
  if (!snapshot || typeof snapshot !== "object" || !("transports" in snapshot)) return false;
  if (!Array.isArray(snapshot.transports)) return false;
  return snapshot.transports.some((item) => item?.available === true);
}

export interface RtcBridge {
  receive(raw: string): void;
  fail(): void;
  attach(send: ((value: string) => void) | null): void;
  send(command: MediaCommand): void;
  /** Stops the reply that is playing: local output first, then the host's turn. */
  interrupt(): void;
}
export interface RtcControls {
  readonly speaker: boolean;
  readonly muted: boolean;
}

const INTERRUPTED_MS = 1200;

// Signalling and captions use the paired connection. Media stays on the peer.
// No authorization material, thread metadata or chat history enters the WebView.
export function runRtc(
  io: SpeechIO,
  mount: (peer: RtcBridge | null) => void,
  controls: () => RtcControls,
  rtcTransport: MobileRtcTransport = "codex_webrtc_v3_byos",
) {
  checkCall(io);
  let hostSession: string | undefined;
  let socket: SpeechSocket | undefined;
  let offered = false;
  let unsupported = false;
  let connected = false;
  let closed = false;
  let turn = 0;
  let cut = false;
  let cause: LiveFailure | undefined;
  let settle: ReturnType<typeof setTimeout> | undefined;
  const subscriptions: { remove(): void }[] = [];
  const sessions = "/api/speech/live/sessions";
  const stopHost = (id: string) => io.post(`${sessions}/${id}/stop`, {});
  const done = new Promise<"unsupported" | "ended">((resolve, reject) => {
    // The first reason wins. transient: the connection went away without a word.
    const finish = (code: LiveErrorCause = "disconnected", transient = false) => {
      if (closed) return;
      closed = true;
      cause ??= new LiveFailure(code, transient);
      clearTimeout(timer);
      clearTimeout(settle);
      io.signal.removeEventListener("abort", ended);
      for (const sub of subscriptions) sub.remove();
      peer.send({ stop: true });
      mount(null);
      const closing = socket?.close() ?? (hostSession ? stopHost(hostSession) : Promise.resolve());
      void closing.then(() => {
        if (io.signal.aborted) resolve("ended");
        else if (unsupported) resolve("unsupported");
        else reject(cause);
      }, reject);
    };
    const ended = () => finish();
    // Only an established session whose connection drops may reconnect once.
    const dropped = () => finish("disconnected", connected);
    const refuse = (error: unknown) =>
      finish(error instanceof LiveFailure ? error.code : "start_failed");
    const timer = setTimeout(() => finish("host_offline"), 40_000);
    const phase = (next: "user" | "speaking" | "thinking" | "listening" | "interrupted") => {
      clearTimeout(settle);
      io.phase(next);
      if (next === "interrupted")
        settle = setTimeout(() => {
          if (!closed) io.phase("listening");
        }, INTERRUPTED_MS);
    };
    // The stopped reply stays silent until the person speaks again; its late audio has no id.
    const resume = () => {
      if (!cut) return;
      cut = false;
      peer.send({ cut: false });
    };
    const negotiate = async (sdpOffer: string) => {
      checkCall(io);
      const { target } = io;
      const mode = target.botId ? "bot_live" : "thread_live";
      const expectedAuthPolicy =
        rtcTransport === "byok_realtime" ? "explicit_api_key_only" : "official_app_server_only";
      const response = await io.post(sessions, {
        mode,
        transport: rtcTransport,
        ...(rtcTransport === "byok_realtime" ? { byokProvider: "openai" } : {}),
        threadId: target.threadId,
        botId: target.botId,
        locale: io.locale,
        remoteAudio: true,
        sdpOffer,
        initialItems: io.context(),
      });
      if (response.status !== 201 && response.status !== 200)
        throw new LiveFailure(refusalCause(response.status));
      const reply = JSON.parse(response.body);
      const id = reply.sessionId;
      if (typeof id !== "string" || !/^[a-zA-Z0-9_-]{1,128}$/.test(id))
        throw new LiveFailure("start_failed");
      if (closed) {
        await stopHost(id);
        return;
      }
      hostSession = id;
      checkCall(io);
      if (
        reply.mode !== mode ||
        reply.transport !== rtcTransport ||
        reply.authPolicy !== expectedAuthPolicy ||
        reply.consumerOauthProxyingAllowed !== false ||
        typeof reply.sdpAnswer !== "string" ||
        !reply.sdpAnswer
      )
        throw new LiveFailure("start_failed");
      const opened = await io.open(`/ws/speech/live/${id}`);
      if (closed) {
        await opened.close();
        return;
      }
      socket = opened;
      checkCall(io);
      const messages = opened.messages((raw) => {
        if (closed) return;
        if (!io.valid()) return finish("start_failed");
        let event;
        try {
          event = JSON.parse(raw);
        } catch {
          return finish();
        }
        if (event?.sessionId !== id) return;
        // The host ended the session on purpose: final, whatever the reason.
        if (event.type === "closed") return finish(closedCause(event.reason));
        if (event.type === "error") return finish();
        if (event.type === "ready") {
          if (event.transport !== rtcTransport) return finish("start_failed");
          const { speaker, muted } = controls();
          // Mute travels with the answer: the microphone track is never live before it is known.
          peer.send({ answer: reply.sdpAnswer, speaker, mute: muted });
        }
        if ((event.turnId ?? turn) < turn) return;
        turn = event.activeTurnId ?? event.turnId ?? turn;
        const text =
          event.type === "transcript_done"
            ? event.text
            : event.type === "transcript_delta" || event.type === "assistant_text_delta"
              ? event.delta
              : "";
        if (typeof text !== "string") return finish("start_failed");
        if (
          (event.type === "vad" && event.event === "speech_start") ||
          ((event.type === "transcript_delta" || event.type === "transcript_done") &&
            event.role === "user")
        )
          resume();
        // Each role keeps its own utterance. A session-level close is not the end of the call.
        const adapted = adaptLegacyLiveEvent("codex_webrtc_v3_byos", event, liveNow());
        if (adapted && adapted.kind !== "call_end") io.transcript(scopeLiveEvent(adapted, id));
        if (event.type === "barge_in_ack") phase("interrupted");
        else if (event.type === "vad" && event.event === "speech_start") phase("user");
        else if (event.type === "transcript_delta" || event.type === "assistant_text_delta")
          phase(event.type === "transcript_delta" && event.role === "user" ? "user" : "speaking");
        else if (event.type === "transcript_done")
          phase(event.role === "user" ? "thinking" : "listening");
      });
      if (closed) {
        messages.remove();
        return;
      }
      subscriptions.push(messages);
      const onClose = opened.closed(dropped);
      if (closed) onClose.remove();
      else subscriptions.push(onClose);
    };
    let post: ((value: string) => void) | null = null;
    const peer: RtcBridge = {
      attach(send) {
        post = send;
      },
      send(command) {
        post?.(encodeMediaCommand(command));
      },
      fail: dropped,
      interrupt() {
        if (closed || !hostSession) return;
        cut = true;
        peer.send({ cut: true });
        io.transcript({ kind: "barge_in", atMs: liveNow() });
        phase("interrupted");
        // Best effort: the local cut already stopped the sound, the host turn may have ended.
        void io
          .post(`${sessions}/${hostSession}/barge-in`, { expectedTurnId: turn, reason: "user_stop" })
          .catch(() => undefined);
      },
      receive(raw) {
        if (closed) return;
        if (!io.valid()) return finish("start_failed");
        const message = decodeMediaEvent(raw);
        if (!message) return finish();
        if (message.kind === "failed")
          return message.reason ? finish(message.reason) : dropped();
        // No peer or microphone has been created. A denied request or an
        // interrupted session must never be retried through another route.
        if (message.kind === "unsupported") {
          if (offered) return;
          unsupported = true;
          return finish();
        }
        if (message.kind === "offer") {
          if (offered) return;
          offered = true;
          void negotiate(message.sdp).catch(refuse);
        } else if (message.kind === "connected") {
          if (!socket) return;
          connected = true;
          clearTimeout(timer);
          io.phase("listening");
        } else io.level(controls().muted ? 0 : message.rms);
      },
    };
    io.signal.addEventListener("abort", ended, { once: true });
    mount(peer);
  });
  return done;
}

import { adaptLegacyLiveEvent, type LiveTimelineEvent } from "@goat2/client/live-transcript";
import type { LiveCallPhase, LiveErrorCause, LiveTarget } from "../../state/liveCall";
import { liveNow } from "../../state/liveTimeline";

export type CallPhase = LiveCallPhase;
export type SpeechFrame = {
  readonly id: string;
  readonly failed?: boolean;
  readonly pcm: string;
  readonly rms: number;
};
export interface LiveAudio {
  capture(id: string): Promise<void>;
  stop(id: string): Promise<void>;
  speak(id: string, text: string, locale: string): Promise<void>;
  addListener(name: "onLiveAudio", handler: (frame: SpeechFrame) => void): { remove(): void };
}
export interface SpeechSocket {
  send(pcm: string): Promise<void>;
  control(body: string): Promise<void>;
  messages(fn: (text: string) => void): { remove(): void };
  closed(fn: () => void): { remove(): void };
  close(): Promise<void>;
}
export type LiveFeedback = {
  phase(phase: CallPhase): void;
  /** One event for the shared timeline reducer. The transcript has no other writer. */
  transcript(event: LiveTimelineEvent): void;
  level(rms: number): void;
};
export interface SpeechIO extends LiveFeedback {
  readonly audio: LiveAudio;
  readonly target: LiveTarget;
  readonly locale: string;
  /** Aborts this capture or session only. The call itself can outlive it. */
  readonly signal: AbortSignal;
  readonly valid: () => boolean;
  readonly context: () => readonly { role: string; text: string }[];
  post(path: string, body: object): Promise<{ status: number; body: string }>;
  open(path: string): Promise<SpeechSocket>;
}

/** A failure with a cause the person can act on. transient: an established session dropped. */
export class LiveFailure extends Error {
  constructor(
    readonly code: LiveErrorCause,
    readonly transient = false,
    /** This side stopped the attempt (mute, background, a new target). Nobody refused anything. */
    readonly cancelled = false,
  ) {
    super("Live speech unavailable: " + code);
  }
}
/**
 * The host ended the session on purpose and said why. That is final: only a connection that
 * drops without a word may reconnect.
 */
export function closedCause(reason: unknown): LiveErrorCause {
  return reason === "client_revoked"
    ? "not_allowed"
    : reason === "host_shutdown"
      ? "host_offline"
      : "disconnected";
}
/** A refusal is never retried and never rerouted. */
export function refusalCause(status: number): LiveErrorCause {
  return status === 401 || status === 403 ? "not_allowed" : "start_failed";
}

const sessions = "/api/speech/live/sessions";

export function checkCall(io: SpeechIO) {
  if (io.signal.aborted || !io.valid()) throw new LiveFailure("start_failed", false, true);
}

// Host turn ids restart with every session. Scoped ids keep one session's late event from
// touching another session's row.
export function scopeLiveEvent(event: LiveTimelineEvent, sessionId: string): LiveTimelineEvent {
  const scope = (turn: string | undefined) => sessionId + ":" + (turn ?? "0");
  switch (event.kind) {
    case "transcript":
    case "speech_start":
    case "turn_started":
      return { ...event, turnId: scope(event.turnId) };
    case "barge_in":
      return event.cancelledTurn === undefined
        ? event
        : { ...event, cancelledTurn: scope(event.cancelledTurn) };
    default:
      return event;
  }
}

// Both paired protocols are speech-to-text. Only a final user utterance goes to the
// conversation RPC. An unsupported route is distinct from a denied or busy machine.
export async function listenOnce(io: SpeechIO, id: string, legacy: boolean) {
  const { target, audio, signal } = io;
  checkCall(io);
  let sessionId = id;
  let hostSession: string | undefined;
  let socket: SpeechSocket | undefined;
  const subscriptions: { remove(): void }[] = [];
  let listening = false;
  let stoppingCapture: Promise<void> | undefined;
  let previewed = false;
  let spoken: LiveTimelineEvent | undefined;
  const clear = () => {
    if (!previewed) return;
    previewed = false;
    io.transcript({ kind: "transcript", role: "user", mode: "replace", text: "", atMs: liveNow() });
  };
  try {
    if (!legacy) {
      const response = await io.post(sessions, {
        mode: target.botId ? "bot_live" : "thread_live",
        transport: "composable_pipeline",
        threadId: target.threadId,
        botId: target.botId,
        locale: io.locale,
        remoteAudio: true,
        vadEnabled: true,
        initialItems: io.context(),
      });
      if (response.status === 404) {
        checkCall(io);
        const warm = await io.post("/api/voice/prewarm", {});
        if (warm.status === 404) throw new LiveFailure("host_outdated");
        if (warm.status !== 200 || JSON.parse(warm.body).ready !== true)
          throw new LiveFailure(refusalCause(warm.status));
        legacy = true;
      } else {
        if (response.status < 200 || response.status >= 300)
          throw new LiveFailure(refusalCause(response.status));
        const start = JSON.parse(response.body);
        if (typeof start.sessionId !== "string" || !/^[a-zA-Z0-9_-]{1,128}$/.test(start.sessionId))
          throw new LiveFailure("start_failed");
        hostSession = sessionId = start.sessionId;
        if (
          start.transport !== "composable_pipeline" ||
          start.consumerOauthProxyingAllowed !== false ||
          start.mode !== (target.botId ? "bot_live" : "thread_live")
        )
          throw new LiveFailure("start_failed");
      }
    }
    checkCall(io);
    const peer = await io.open(legacy ? `/ws/speech/${id}` : `/ws/speech/live/${sessionId}`);
    socket = peer;
    checkCall(io);
    const text = await new Promise<string>((resolve, reject) => {
      let settled = false;
      let outstanding = 0;
      let turn = 0;
      let talking = false;
      let timeout = setTimeout(() => fail("host_offline"), 15_000);
      const finish = (result: string | LiveFailure) => {
        if (settled) return;
        settled = true;
        clearTimeout(timeout);
        if (typeof result === "string") resolve(result.trim());
        else reject(result);
      };
      const fail = (code: LiveErrorCause = "disconnected") => finish(new LiveFailure(code));
      // The connection went away without a word after the session was listening: the one case
      // that may reconnect. Anything the host says explicitly is final.
      const dropped = () => finish(new LiveFailure("disconnected", listening));
      const cancelled = () => finish(new LiveFailure("start_failed", false, true));
      signal.addEventListener("abort", cancelled, { once: true });
      subscriptions.push({ remove: () => signal.removeEventListener("abort", cancelled) });
      const show = (event: LiveTimelineEvent | null) => {
        if (!event || (event.kind !== "transcript" && event.kind !== "speech_start")) return;
        if (event.role !== "user") return;
        const scoped = scopeLiveEvent(event, sessionId);
        // The final is shown by the caller, once it has decided to send it.
        if (event.kind === "transcript" && event.mode === "final") {
          spoken = scoped;
          return;
        }
        if (event.kind === "transcript") previewed = true;
        io.transcript(scoped);
      };
      const onAudio = (frame: SpeechFrame) => {
        if (settled || stoppingCapture || frame.id !== id) return;
        if (frame.failed) return fail("mic_busy");
        // Capture is no longer allowed (muted, not in front): a pause, never a network drop.
        if (!io.valid()) return cancelled();
        if (!listening || outstanding >= 12) return fail();
        io.level(frame.rms);
        outstanding++;
        void peer.send(frame.pcm).then(() => {
          outstanding--;
        }, dropped);
      };
      const receive = (raw: string) => {
        // A cancelled capture ignores everything that arrives later, including its final.
        if (settled) return;
        if (!io.valid()) return cancelled();
        let event;
        try {
          event = JSON.parse(raw);
        } catch {
          return fail();
        }
        // The legacy host queues end_of_speech before rejecting any PCM already
        // in flight with session_ending. The final text follows asynchronously.
        if (legacy && stoppingCapture && event?.type === "error" && event.code === "session_ending")
          return;
        if (event?.type === "closed") return fail(closedCause(event.reason));
        if (!event || event.type === "error" || event.type === "backpressure") return fail();
        if (event.sessionId !== sessionId) return;
        if (event.type === "ready") {
          if (
            listening ||
            (legacy ? event.sampleRateHz !== 16000 : event.transport !== "composable_pipeline")
          )
            return fail("start_failed");
          clearTimeout(timeout);
          listening = true;
          turn = event.turnId ?? 0;
          subscriptions.push(audio.addListener("onLiveAudio", onAudio));
          void audio.capture(id).then(
            () => {
              if (!settled && io.valid()) io.phase("listening");
            },
            () => fail("mic_busy"),
          );
          return;
        }
        if (!listening || (event.turnId ?? turn) < turn) return;
        if (event.type === "turn_started" || event.type === "barge_in_ack")
          turn = event.activeTurnId ?? event.turnId;
        if (event.type === "vad" && event.event === "end_of_speech" && !stoppingCapture) {
          stoppingCapture = audio.stop(id);
          void stoppingCapture.catch(() => fail("mic_busy"));
          io.level(0);
          io.phase("thinking");
          timeout = setTimeout(fail, 30_000);
          return;
        }
        if (event.type === "vad" && event.event === "speech_start") {
          talking = true;
          io.phase("user");
        }
        const stamped = { ...event, turnId: event.turnId ?? turn };
        if (
          event.type === "partial" ||
          (event.type === "transcript_delta" && event.role === "user")
        ) {
          // Both previews repeat everything heard so far: the adapter marks them as replace.
          if (typeof (event.type === "partial" ? event.text : event.delta) !== "string")
            return fail("start_failed");
          if (!talking) io.phase("user");
          talking = true;
          show(adaptLegacyLiveEvent("composable_pipeline", stamped, liveNow()));
        }
        if (
          (legacy && event.type === "final") ||
          (!legacy && event.type === "transcript_done" && event.role === "user")
        ) {
          if (typeof event.text !== "string") return fail("start_failed");
          if (event.text.trim())
            show(adaptLegacyLiveEvent("composable_pipeline", stamped, liveNow()));
          finish(event.text);
        }
      };
      subscriptions.push(peer.messages(receive), peer.closed(dropped));
      if (legacy && !settled) {
        void peer
          .control(
            JSON.stringify({
              type: "start",
              sampleRateHz: 16000,
              locale: io.locale,
              vad: {
                enabled: true,
                trimSilence: true,
                autoFinishOnEndOfSpeech: true,
                hangoverMs: 650,
              },
            }),
          )
          .catch(dropped);
      }
    });
    const final = text ? spoken : undefined;
    if (!final) clear();
    return {
      text,
      legacy,
      /** The caller sends this utterance: its final replaces the preview on screen. */
      show: () => {
        if (final) io.transcript(final);
      },
      /** The caller will not send it (muted or away in the meantime): nothing stays on screen. */
      drop: clear,
    };
  } catch (error) {
    // Words that never became a final were not sent anywhere. Do not leave them on screen.
    clear();
    throw error;
  } finally {
    for (const sub of subscriptions) sub.remove();
    io.level(0);
    const stopping = stoppingCapture ?? (listening ? audio.stop(id) : undefined);
    // Closing the socket terminates the host session. Explicitly stop unattached/late starts too.
    const closing = socket?.close();
    const detached =
      hostSession && !socket ? io.post(`${sessions}/${hostSession}/stop`, {}) : undefined;
    await Promise.all([stopping, closing, detached]);
  }
}

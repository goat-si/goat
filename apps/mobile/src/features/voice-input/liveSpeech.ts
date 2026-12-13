import type { LiveTarget } from "../../state/liveCall";

export type CallPhase = "connecting" | "listening" | "user" | "thinking" | "speaking" | "error";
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
  caption(text: string): void;
  level(rms: number): void;
};
export interface SpeechIO extends LiveFeedback {
  readonly audio: LiveAudio;
  readonly target: LiveTarget;
  readonly locale: string;
  readonly signal: AbortSignal;
  readonly valid: () => boolean;
  readonly context: () => readonly { role: string; text: string }[];
  post(path: string, body: object): Promise<{ status: number; body: string }>;
  open(path: string): Promise<SpeechSocket>;
}

const sessions = "/api/speech/live/sessions";
const failure = () => new Error("Live speech unavailable");

export function checkCall(io: SpeechIO) {
  if (io.signal.aborted || !io.valid()) throw failure();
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
        if (warm.status !== 200 || JSON.parse(warm.body).ready !== true) throw failure();
        legacy = true;
      } else {
        if (response.status < 200 || response.status >= 300) throw failure();
        const start = JSON.parse(response.body);
        if (typeof start.sessionId !== "string" || !/^[a-zA-Z0-9_-]{1,128}$/.test(start.sessionId))
          throw failure();
        hostSession = sessionId = start.sessionId;
        if (
          start.transport !== "composable_pipeline" ||
          start.consumerOauthProxyingAllowed !== false ||
          start.mode !== (target.botId ? "bot_live" : "thread_live")
        )
          throw failure();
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
      let partial = "";
      let talking = false;
      let timeout = setTimeout(() => fail(), 15_000);
      const finish = (result?: string) => {
        if (settled) return;
        settled = true;
        clearTimeout(timeout);
        if (result === undefined) reject(failure());
        else resolve(result.trim());
      };
      const fail = () => finish();
      signal.addEventListener("abort", fail, { once: true });
      subscriptions.push({ remove: () => signal.removeEventListener("abort", fail) });
      const onAudio = (frame: SpeechFrame) => {
        if (settled || stoppingCapture || frame.id !== id) return;
        if (!listening || frame.failed || !io.valid() || outstanding >= 12) return fail();
        io.level(frame.rms);
        outstanding++;
        void peer.send(frame.pcm).then(() => {
          outstanding--;
        }, fail);
      };
      const receive = (raw: string) => {
        if (settled) return;
        if (!io.valid()) return fail();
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
        if (
          !event ||
          event.type === "error" ||
          event.type === "backpressure" ||
          event.type === "closed"
        )
          return fail();
        if (event.sessionId !== sessionId) return;
        if (event.type === "ready") {
          if (
            listening ||
            (legacy ? event.sampleRateHz !== 16000 : event.transport !== "composable_pipeline")
          )
            return fail();
          clearTimeout(timeout);
          listening = true;
          turn = event.turnId ?? 0;
          subscriptions.push(audio.addListener("onLiveAudio", onAudio));
          void audio.capture(id).then(() => {
            if (!settled && io.valid()) io.phase("listening");
          }, fail);
          return;
        }
        if (!listening || (event.turnId ?? turn) < turn) return;
        if (event.type === "turn_started" || event.type === "barge_in_ack") {
          turn = event.activeTurnId ?? event.turnId;
          partial = "";
        }
        if (event.type === "vad" && event.event === "end_of_speech" && !stoppingCapture) {
          stoppingCapture = audio.stop(id);
          void stoppingCapture.catch(fail);
          io.level(0);
          io.phase("thinking");
          timeout = setTimeout(fail, 30_000);
          return;
        }
        if (event.type === "vad" && event.event === "speech_start") {
          talking = true;
          io.phase("user");
        }
        if (
          event.type === "partial" ||
          (event.type === "transcript_delta" && event.role === "user")
        ) {
          if (!talking) io.phase("user");
          talking = true;
          partial = event.type === "partial" ? event.text : partial + event.delta;
          if (typeof partial !== "string") return fail();
          io.caption(partial.slice(-500));
        }
        if (
          (legacy && event.type === "final") ||
          (!legacy && event.type === "transcript_done" && event.role === "user")
        ) {
          if (typeof event.text !== "string") return fail();
          finish(event.text);
        }
      };
      subscriptions.push(peer.messages(receive), peer.closed(fail));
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
          .catch(fail);
      }
    });
    return { text, legacy };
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

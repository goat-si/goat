// Live dictation over the host's PCM16 relay /ws/speech/{session} (crates/goat2-host-speech relay.rs): a ticket from
// /auth/ws-ticket (as host/transport.ts), a "start" control frame, one-second 16 kHz PCM16 binary frames, "finish".
// "partial" carries the whole preview so far; "final" the transcript. Any loss (backpressure, error, early close)
// marks the stream failed so the caller transcribes the full recording instead, as GOAT 1 does
// (apps/web/src/speech/liveSpeechFramePump.ts:62-69,144-155 @ 916b5ccc1b2).
import { VOICE_STREAM_SAMPLE_RATE_HZ } from "../../../../packages/v1/contracts/src/voice.ts";

export interface SpeechStreamOptions {
  readonly httpBase: string;
  readonly token: string | null;
  readonly locale: string;
  readonly onPreview: (text: string) => void;
}

export interface SpeechStream {
  /** Queues one PCM16 frame; ignored after a failure. */
  readonly push: (frame: Uint8Array) => void;
  /** Sends "finish" and resolves with the final transcript, or null when the stream failed. */
  readonly finish: () => Promise<string | null>;
  readonly cancel: () => void;
}

/** GOAT 1 liveSpeechFramePump.ts:6: at most 15 one-second frames wait for a slow start. */
const MAX_PENDING_FRAMES = 15;
/** GOAT 1 SpeechInference.ts:117: a transcription gets two minutes. */
const FINAL_TIMEOUT_MS = 120_000;

function randomSessionId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return "voice-" + Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

async function socketAuth(httpBase: string, token: string | null): Promise<string | null> {
  if (!token) return null;
  const response = await fetch(httpBase + "/auth/ws-ticket", { method: "POST", headers: { Authorization: "Bearer " + token } });
  if (response.ok) {
    const payload = (await response.json().catch(() => null)) as { ticket?: unknown } | null;
    return typeof payload?.ticket === "string" && payload.ticket ? "ticket=" + encodeURIComponent(payload.ticket) : null;
  }
  // Same fallback as host/transport.ts: only a host without the ticket endpoint takes the token in the query.
  if (response.status === 404 || response.status === 405 || response.status === 501) return "token=" + encodeURIComponent(token);
  return null;
}

export function openSpeechStream(options: SpeechStreamOptions): SpeechStream {
  let socket: WebSocket | null = null;
  let ready = false;
  let failed = false;
  let finished = false;
  const pending: Uint8Array[] = [];
  let settle: ((text: string | null) => void) | null = null;
  let finalTimer: ReturnType<typeof setTimeout> | null = null;

  const fail = () => {
    if (failed) return;
    failed = true;
    pending.length = 0;
    if (socket && socket.readyState === WebSocket.OPEN) {
      try { socket.send(JSON.stringify({ type: "cancel" })); } catch { /* closing anyway */ }
    }
    socket?.close();
    resolveFinal(null);
  };
  const resolveFinal = (text: string | null) => {
    if (finalTimer !== null) clearTimeout(finalTimer);
    finalTimer = null;
    const done = settle;
    settle = null;
    done?.(text);
  };
  const sendFinish = () => {
    if (!socket || failed) return;
    socket.send(JSON.stringify({ type: "finish" }));
  };
  const flush = () => {
    if (!socket || !ready || failed) return;
    for (const frame of pending.splice(0)) socket.send(frame);
    if (finished) sendFinish();
  };

  void (async () => {
    const auth = await socketAuth(options.httpBase, options.token).catch(() => null);
    if (failed) return;
    if (auth === null) return fail();
    const url = new URL(options.httpBase);
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    url.pathname = "/ws/speech/" + randomSessionId();
    const opened = new WebSocket(url.toString().replace(/\?$/, "") + "?" + auth);
    socket = opened;
    opened.binaryType = "arraybuffer";
    opened.onopen = () => {
      if (failed) return opened.close();
      opened.send(JSON.stringify({ type: "start", sampleRateHz: VOICE_STREAM_SAMPLE_RATE_HZ, locale: options.locale }));
    };
    opened.onmessage = (event: MessageEvent) => {
      if (failed || typeof event.data !== "string") return;
      let message: { readonly type?: unknown; readonly text?: unknown };
      try { message = JSON.parse(event.data) as typeof message; } catch { return fail(); }
      if (message.type === "ready") {
        ready = true;
        flush();
      } else if (message.type === "partial" && typeof message.text === "string") {
        options.onPreview(message.text);
      } else if (message.type === "final" && typeof message.text === "string") {
        const text = message.text;
        resolveFinal(text);
        opened.close();
      } else if (message.type === "backpressure" || message.type === "error") {
        fail();
      } else if (message.type === "closed" && settle === null && !finished) {
        fail();
      }
    };
    opened.onerror = () => fail();
    opened.onclose = () => {
      if (finalTimer !== null || settle !== null || !finished) fail();
    };
  })();

  return {
    push: (frame) => {
      if (failed || finished) return;
      if (!ready) {
        if (pending.length >= MAX_PENDING_FRAMES) return fail();
        pending.push(frame);
        return;
      }
      socket?.send(frame);
    },
    finish: () => {
      if (failed) return Promise.resolve(null);
      finished = true;
      const result = new Promise<string | null>((resolve) => { settle = resolve; });
      finalTimer = setTimeout(fail, FINAL_TIMEOUT_MS);
      flush();
      return result;
    },
    cancel: () => fail(),
  };
}

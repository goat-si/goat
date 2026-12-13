import { checkCall, type SpeechIO, type SpeechSocket } from "./liveSpeech";

export function advertisesRtc(snapshot: unknown) {
  if (
    !snapshot ||
    typeof snapshot !== "object" ||
    !("transports" in snapshot) ||
    !Array.isArray(snapshot.transports) ||
    !("consumerOauthProxyingAllowed" in snapshot) ||
    snapshot.consumerOauthProxyingAllowed !== false
  )
    throw new Error("Invalid voice capabilities");
  return snapshot.transports.some(
    (item) =>
      item?.transport === "codex_webrtc_v3_byos" &&
      item.authPolicy === "official_app_server_only" &&
      item.available === true,
  );
}

export interface RtcBridge {
  receive(raw: string): void;
  fail(): void;
  attach(send: ((value: string) => void) | null): void;
  send(value: string): void;
}

// Signalling and captions use the paired connection. Media stays on the peer.
// No authorization material, thread metadata or chat history enters the WebView.
export function runRtc(
  io: SpeechIO,
  mount: (peer: RtcBridge | null) => void,
  speaker: () => boolean,
) {
  checkCall(io);
  let hostSession: string | undefined;
  let socket: SpeechSocket | undefined;
  let offered = false;
  let unsupported = false;
  let closed = false;
  let turn = 0;
  let partial = "";
  const subscriptions: { remove(): void }[] = [];
  const sessions = "/api/speech/live/sessions";
  const stopHost = (id: string) => io.post(`${sessions}/${id}/stop`, {});
  const done = new Promise<"unsupported" | "ended">((resolve, reject) => {
    const finish = () => {
      if (closed) return;
      closed = true;
      clearTimeout(timer);
      io.signal.removeEventListener("abort", finish);
      for (const sub of subscriptions) sub.remove();
      peer.send('{"stop":true}');
      mount(null);
      const closing = socket?.close() ?? (hostSession ? stopHost(hostSession) : Promise.resolve());
      void closing.then(() => {
        if (io.signal.aborted) resolve("ended");
        else if (unsupported) resolve("unsupported");
        else reject(new Error("Realtime voice disconnected"));
      }, reject);
    };
    const timer = setTimeout(finish, 40_000);
    const negotiate = async (sdpOffer: string) => {
      checkCall(io);
      const { target } = io;
      const mode = target.botId ? "bot_live" : "thread_live";
      const response = await io.post(sessions, {
        mode,
        transport: "codex_webrtc_v3_byos",
        threadId: target.threadId,
        botId: target.botId,
        locale: io.locale,
        remoteAudio: true,
        sdpOffer,
        initialItems: io.context(),
      });
      if (response.status !== 201 && response.status !== 200)
        throw new Error("Realtime offer refused");
      const reply = JSON.parse(response.body);
      const id = reply.sessionId;
      if (typeof id !== "string" || !/^[a-zA-Z0-9_-]{1,128}$/.test(id))
        throw new Error("Invalid session");
      if (closed) {
        await stopHost(id);
        return;
      }
      hostSession = id;
      checkCall(io);
      if (
        reply.mode !== mode ||
        reply.transport !== "codex_webrtc_v3_byos" ||
        reply.authPolicy !== "official_app_server_only" ||
        reply.consumerOauthProxyingAllowed !== false ||
        typeof reply.sdpAnswer !== "string" ||
        !reply.sdpAnswer
      )
        throw new Error("Invalid realtime answer");
      const opened = await io.open(`/ws/speech/live/${id}`);
      if (closed) {
        await opened.close();
        return;
      }
      socket = opened;
      checkCall(io);
      const messages = opened.messages((raw) => {
        if (closed) return;
        if (!io.valid()) return finish();
        let event;
        try {
          event = JSON.parse(raw);
        } catch {
          return finish();
        }
        if (event?.sessionId !== id) return;
        if (event.type === "closed" || event.type === "error") return finish();
        if (event.type === "ready") {
          if (event.transport !== "codex_webrtc_v3_byos") return finish();
          peer.send(JSON.stringify({ answer: reply.sdpAnswer, speaker: speaker() }));
        }
        if ((event.turnId ?? turn) < turn) return;
        turn = event.activeTurnId ?? event.turnId ?? turn;
        if (event.type === "barge_in_ack" || event.type === "turn_started") partial = "";
        if (event.type === "transcript_delta" || event.type === "assistant_text_delta") {
          partial = (partial + event.delta).slice(-500);
          io.caption(partial);
          io.phase(event.role === "user" ? "user" : "speaking");
        }
        if (event.type === "transcript_done" && typeof event.text === "string") {
          partial = "";
          io.caption(event.text.slice(-500));
          io.phase(event.role === "user" ? "thinking" : "listening");
        }
      });
      if (closed) {
        messages.remove();
        return;
      }
      subscriptions.push(messages);
      const onClose = opened.closed(finish);
      if (closed) onClose.remove();
      else subscriptions.push(onClose);
    };
    let post: ((value: string) => void) | null = null;
    const peer: RtcBridge = {
      attach(send) {
        post = send;
      },
      send(value) {
        post?.(value);
      },
      fail: finish,
      receive(raw) {
        if (closed) return;
        if (!io.valid()) return finish();
        let message;
        try {
          message = JSON.parse(raw);
        } catch {
          return finish();
        }
        if (message?.failed) return finish();
        // No peer or microphone has been created. A denied request or an
        // interrupted session must never be retried through another route.
        if (!offered && message?.unsupported === true) {
          unsupported = true;
          return finish();
        }
        if (!offered && typeof message?.offer === "string" && message.offer.length < 96_000) {
          offered = true;
          void negotiate(message.offer).catch(finish);
        } else if (message?.connected && socket) {
          clearTimeout(timer);
          io.phase("listening");
        } else if (Number.isFinite(message?.rms)) io.level(message.rms);
      },
    };
    io.signal.addEventListener("abort", finish, { once: true });
    mount(peer);
  });
  return done;
}

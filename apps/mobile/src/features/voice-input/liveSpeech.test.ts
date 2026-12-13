import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { expect, it, vi } from "vite-plus/test";
import { listenOnce, type SpeechIO, type SpeechFrame } from "./liveSpeech";

function harness(status = 201) {
  const controller = new AbortController();
  const sessionId = status === 404 ? "mic" : "live-1";
  let receive: (text: string) => void = () => {
    throw new Error("not connected");
  };
  let frame: (f: SpeechFrame) => void = () => {
    throw new Error("not listening");
  };
  const ready = Promise.withResolvers<void>();
  const captured = Promise.withResolvers<void>();
  const remove = vi.fn();
  const socket = {
    messages(fn: typeof receive) {
      receive = fn;
      ready.resolve();
      return { remove };
    },
    closed: () => ({ remove }),
    send: vi.fn(async (_pcm: string) => {}),
    close: vi.fn(async () => {}),
    control: vi.fn(async (_raw: string) => {}),
  };
  const target = {
    environmentId: EnvironmentId.make("paired"),
    threadId: ThreadId.make("thread"),
    title: "Chat",
  };
  const audio = {
    addListener(_name: string, fn: typeof frame) {
      frame = fn;
      return { remove };
    },
    stop: vi.fn(async () => {}),
    speak: vi.fn(async () => {}),
    capture: vi.fn(async () => {
      captured.resolve();
    }),
  };
  const io = {
    target,
    audio,
    signal: controller.signal,
    locale: "ko",
    valid: () => !controller.signal.aborted,
    open: vi.fn(async () => socket),
    post: vi.fn(async (path: string, _body: object) =>
      path.endsWith("prewarm")
        ? { status: 200, body: '{"ready":true}' }
        : {
            status,
            body: JSON.stringify({
              mode: "thread_live",
              sessionId,
              transport: "composable_pipeline",
              consumerOauthProxyingAllowed: false,
            }),
          },
    ),
    context: () => [{ role: "assistant", text: "Earlier" }],
    caption: vi.fn(),
    phase: vi.fn(),
    level: vi.fn(),
  } satisfies SpeechIO;
  const event = (data: object) => receive(JSON.stringify({ sessionId, ...data }));
  return {
    io,
    socket,
    controller,
    event,
    remove,
    mic: () => frame({ id: "mic", pcm: "AQACAA==", rms: 0.4 }),
    async start() {
      await ready.promise;
      event({ type: "ready", transport: "composable_pipeline", turnId: 2, sampleRateHz: 16000 });
      await captured.promise;
    },
  };
}

it("uses paired Live with recent context, isolated captions and only one final user turn", async () => {
  const h = harness();
  const turn = listenOnce(h.io, "mic", false);
  await h.start();
  expect(h.io.post).toHaveBeenCalledWith(
    "/api/speech/live/sessions",
    expect.objectContaining({
      threadId: "thread",
      remoteAudio: true,
      initialItems: h.io.context(),
    }),
  );
  expect(h.io.open).toHaveBeenCalledWith("/ws/speech/live/live-1");
  h.mic();
  expect(h.socket.send).toHaveBeenCalledWith("AQACAA==");
  expect(h.io.level).toHaveBeenCalledWith(0.4);
  h.event({ type: "transcript_delta", role: "user", delta: "Speech" });
  expect(h.io.caption).toHaveBeenCalledWith("Speech");
  h.event({ type: "transcript_done", role: "assistant", text: "echo" });
  h.event({ type: "transcript_done", role: "user", text: "old", turnId: 1 });
  h.event({ type: "transcript_done", role: "user", text: "Correct" });
  h.event({ type: "transcript_done", role: "user", text: "duplicate" });
  await expect(turn).resolves.toEqual({ text: "Correct", legacy: false });
  expect(h.io.audio.stop).toHaveBeenCalledOnce();
  expect(h.socket.close).toHaveBeenCalledOnce();
  expect(h.remove).toHaveBeenCalledTimes(3);
});

it("uses the old paired start, ready, PCM, VAD final sequence on a missing route", async () => {
  const h = harness(404);
  const turn = listenOnce(h.io, "mic", false);
  await h.start();
  expect(h.io.open).toHaveBeenCalledWith("/ws/speech/mic");
  expect(JSON.parse(h.socket.control.mock.calls[0]![0])).toMatchObject({
    type: "start",
    sampleRateHz: 16000,
    vad: { autoFinishOnEndOfSpeech: true },
  });
  h.mic();
  h.event({ type: "partial", text: "I" });
  expect(h.io.caption).toHaveBeenCalledWith("I");
  h.event({ type: "vad", event: "end_of_speech" });
  h.mic();
  h.event({ type: "error", code: "session_ending" });
  h.event({ type: "final", text: "I spoke" });
  await expect(turn).resolves.toEqual({ text: "I spoke", legacy: true });
  expect(h.socket.send).toHaveBeenCalledOnce();
  expect(h.io.audio.stop).toHaveBeenCalledOnce();
});

it.each([401, 403, 409, 429, 503])("never falls through a host refusal %i", async (status) => {
  const h = harness(status);
  await expect(listenOnce(h.io, "mic", false)).rejects.toThrow();
  expect(h.io.open).not.toHaveBeenCalled();
  expect(h.io.audio.capture).not.toHaveBeenCalled();
});

it("drops a final after cancellation and releases capture and the socket", async () => {
  const h = harness(404);
  const turn = listenOnce(h.io, "mic", false);
  await h.start();
  h.controller.abort();
  h.event({ type: "final", text: "late" });
  h.mic();
  await expect(turn).rejects.toThrow();
  expect(h.socket.send).not.toHaveBeenCalled();
  expect(h.io.audio.stop).toHaveBeenCalledOnce();
  expect(h.socket.close).toHaveBeenCalledOnce();
});

it("stops a late host session before opening a microphone", async () => {
  const h = harness();
  const turn = listenOnce(h.io, "mic", false);
  h.controller.abort();
  await expect(turn).rejects.toThrow();
  expect(h.io.post).toHaveBeenLastCalledWith("/api/speech/live/sessions/live-1/stop", {});
  expect(h.io.open).not.toHaveBeenCalled();
});

it("bounds outstanding PCM and refuses to send incomplete speech", async () => {
  const h = harness();
  const turn = listenOnce(h.io, "mic", false);
  await h.start();
  for (let i = 0; i < 20; i++) h.mic();
  await expect(turn).rejects.toThrow();
  expect(h.socket.send).toHaveBeenCalledTimes(12);
});

import { advertisesRtc, runRtc, type RtcBridge } from "./liveRtc";

it("negotiates an official paired SDP answer, keeps captions out of chat and closes the event socket", async () => {
  expect(
    advertisesRtc({
      consumerOauthProxyingAllowed: false,
      transports: [
        {
          transport: "codex_webrtc_v3_byos",
          authPolicy: "official_app_server_only",
          available: true,
        },
      ],
    }),
  ).toBe(true);
  const h = harness();
  const posted = Promise.withResolvers<void>();
  const mount = vi.fn();
  const send = vi.fn();
  const peer = { current: null as RtcBridge | null };
  h.io.post.mockResolvedValue({
    status: 201,
    body: JSON.stringify({
      sessionId: "live-1",
      mode: "thread_live",
      transport: "codex_webrtc_v3_byos",
      authPolicy: "official_app_server_only",
      consumerOauthProxyingAllowed: false,
      sdpAnswer: "answer",
    }),
  });
  h.socket.messages = (receive) => {
    receive(
      JSON.stringify({ sessionId: "live-1", type: "ready", transport: "codex_webrtc_v3_byos" }),
    );
    receive(
      JSON.stringify({
        sessionId: "live-1",
        type: "transcript_done",
        role: "user",
        text: "Voice caption",
      }),
    );
    posted.resolve();
    return { remove: h.remove };
  };
  const session = runRtc(
    h.io,
    (bridge) => {
      mount(bridge);
      peer.current = bridge;
      bridge?.attach(send);
    },
    () => true,
  );
  peer.current?.receive(JSON.stringify({ offer: "offer" }));
  await posted.promise;
  expect(h.io.post).toHaveBeenCalledWith(
    "/api/speech/live/sessions",
    expect.objectContaining({
      sdpOffer: "offer",
      initialItems: h.io.context(),
      transport: "codex_webrtc_v3_byos",
    }),
  );
  expect(send).toHaveBeenCalledWith(JSON.stringify({ answer: "answer", speaker: true }));
  expect(h.io.caption).toHaveBeenCalledWith("Voice caption");
  expect(h.io.audio.capture).not.toHaveBeenCalled();
  h.controller.abort();
  await session;
  expect(h.socket.close).toHaveBeenCalledOnce();
  expect(mount).toHaveBeenLastCalledWith(null);
});

it("permits the paired PCM path only for a missing device RTC API before the offer", async () => {
  const h = harness();
  const mount = vi.fn();
  const run = runRtc(h.io, mount, () => true);
  const peer: RtcBridge = mount.mock.calls[0]![0];
  peer.receive(JSON.stringify({ unsupported: true }));
  await expect(run).resolves.toBe("unsupported");
  expect(mount).toHaveBeenLastCalledWith(null);
  expect(h.io.post).not.toHaveBeenCalled();
  const denied = runRtc(
    h.io,
    (bridge) => bridge?.receive(JSON.stringify({ failed: true })),
    () => true,
  );
  await expect(denied).rejects.toThrow("Realtime voice disconnected");
  expect(h.io.post).not.toHaveBeenCalled();
});

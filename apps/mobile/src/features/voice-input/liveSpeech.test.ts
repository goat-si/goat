import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { expect, it, vi } from "vite-plus/test";
import {
  createLiveTimeline,
  reduceLiveTimeline,
  type LiveTimelineEvent,
} from "@goat2/client/live-transcript";
import { LiveFailure, listenOnce, type SpeechIO, type SpeechFrame } from "./liveSpeech";

/** What the person would read after these events, through the shared reducer. */
function rendered(events: readonly LiveTimelineEvent[], settleAtMs?: number) {
  let timeline = createLiveTimeline();
  for (const event of events) timeline = reduceLiveTimeline(timeline, event);
  if (settleAtMs !== undefined)
    timeline = reduceLiveTimeline(timeline, { kind: "tick", nowMs: settleAtMs });
  return timeline.items.flatMap((item) =>
    item.kind === "utterance" ? [item.role + ": " + item.text] : [],
  );
}
const shown = (io: { transcript: { mock: { calls: unknown[][] } } }) =>
  io.transcript.mock.calls.map((call) => call[0] as LiveTimelineEvent);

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
  let drop: () => void = () => {};
  const socket = {
    messages(fn: typeof receive) {
      receive = fn;
      ready.resolve();
      return { remove };
    },
    closed: (fn: () => void) => {
      drop = fn;
      return { remove };
    },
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
    transcript: vi.fn((_event: LiveTimelineEvent) => {}),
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
    drop: () => drop(),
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
  expect(h.io.transcript).toHaveBeenLastCalledWith(
    expect.objectContaining({ kind: "transcript", role: "user", mode: "replace", text: "Speech" }),
  );
  h.event({ type: "transcript_done", role: "assistant", text: "echo" });
  h.event({ type: "transcript_done", role: "user", text: "old", turnId: 1 });
  h.event({ type: "transcript_done", role: "user", text: "Correct" });
  h.event({ type: "transcript_done", role: "user", text: "duplicate" });
  await expect(turn).resolves.toMatchObject({ text: "Correct", legacy: false });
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
  expect(h.io.transcript).toHaveBeenLastCalledWith(
    expect.objectContaining({ role: "user", mode: "replace", text: "I" }),
  );
  h.event({ type: "vad", event: "end_of_speech" });
  h.mic();
  h.event({ type: "error", code: "session_ending" });
  h.event({ type: "final", text: "I spoke" });
  await expect(turn).resolves.toMatchObject({ text: "I spoke", legacy: true });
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
    () => ({ speaker: true, muted: false }),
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
  expect(send).toHaveBeenCalledWith(
    JSON.stringify({ answer: "answer", speaker: true, mute: false }),
  );
  expect(rendered(shown(h.io))).toEqual(["user: Voice caption"]);
  expect(h.io.audio.capture).not.toHaveBeenCalled();
  h.controller.abort();
  await session;
  expect(h.socket.close).toHaveBeenCalledOnce();
  expect(mount).toHaveBeenLastCalledWith(null);
});

it("permits the paired PCM path only for a missing device RTC API before the offer", async () => {
  const h = harness();
  const mount = vi.fn();
  const run = runRtc(h.io, mount, () => ({ speaker: true, muted: false }));
  const peer: RtcBridge = mount.mock.calls[0]![0];
  peer.receive(JSON.stringify({ unsupported: true }));
  await expect(run).resolves.toBe("unsupported");
  expect(mount).toHaveBeenLastCalledWith(null);
  expect(h.io.post).not.toHaveBeenCalled();
  const denied = runRtc(
    h.io,
    (bridge) => bridge?.receive(JSON.stringify({ failed: true, reason: "NotAllowedError" })),
    () => ({ speaker: true, muted: false }),
  );
  await expect(denied).rejects.toMatchObject({ code: "mic_denied", transient: false });
  expect(h.io.post).not.toHaveBeenCalled();
});

it("shows a cumulative preview once: each preview replaces the one before", async () => {
  const h = harness();
  const turn = listenOnce(h.io, "mic", false);
  await h.start();
  h.event({ type: "transcript_delta", role: "user", delta: "오늘" });
  h.event({ type: "transcript_delta", role: "user", delta: "오늘 날씨" });
  // The old renderer appended every preview and showed "오늘오늘 날씨".
  expect(rendered(shown(h.io), 1e9)).toEqual(["user: 오늘 날씨"]);
  h.event({ type: "transcript_done", role: "user", text: "오늘 날씨 알려줘" });
  const heard = await turn;
  expect(heard).toMatchObject({ text: "오늘 날씨 알려줘", legacy: false });
  // The caller decides: sent words replace the preview, unsent words leave nothing behind.
  expect(rendered(shown(h.io), 1e9)).toEqual(["user: 오늘 날씨"]);
  heard.show();
  expect(rendered(shown(h.io))).toEqual(["user: 오늘 날씨 알려줘"]);
});

it("leaves nothing on screen when the caller drops a finished utterance", async () => {
  const h = harness();
  const turn = listenOnce(h.io, "mic", false);
  await h.start();
  h.event({ type: "transcript_delta", role: "user", delta: "보내지 않을 말" });
  h.event({ type: "transcript_done", role: "user", text: "보내지 않을 말" });
  (await turn).drop();
  expect(rendered(shown(h.io))).toEqual([]);
});

it("removes a preview that never became a final and ignores what arrives after cancellation", async () => {
  const h = harness();
  const turn = listenOnce(h.io, "mic", false);
  await h.start();
  h.event({ type: "transcript_delta", role: "user", delta: "지금 보내지 마" });
  h.controller.abort();
  h.event({ type: "transcript_done", role: "user", text: "지금 보내지 마" });
  await expect(turn).rejects.toBeInstanceOf(LiveFailure);
  expect(rendered(shown(h.io))).toEqual([]);
});

it.each([
  [403, "not_allowed"],
  [401, "not_allowed"],
  [503, "start_failed"],
] as const)("reports a refusal %i as %s and never as a reconnect", async (status, code) => {
  const h = harness(status);
  await expect(listenOnce(h.io, "mic", false)).rejects.toMatchObject({ code, transient: false });
});

it("tells an old computer from a refusal and a dropped session from a failed start", async () => {
  const old = harness(404);
  old.io.post.mockResolvedValue({ status: 404, body: "" });
  await expect(listenOnce(old.io, "mic", false)).rejects.toMatchObject({ code: "host_outdated" });
  const dropped = harness();
  const turn = listenOnce(dropped.io, "mic", false);
  await dropped.start();
  dropped.drop();
  await expect(turn).rejects.toMatchObject({ code: "disconnected", transient: true });
});

it.each([
  ["client_revoked", "not_allowed"],
  ["host_shutdown", "host_offline"],
  ["attach_timeout", "disconnected"],
] as const)("treats a session the host closed for %s as final, never as a reconnect", async (reason, code) => {
  const h = harness();
  const turn = listenOnce(h.io, "mic", false);
  await h.start();
  h.event({ type: "closed", reason });
  await expect(turn).rejects.toMatchObject({ code, transient: false });
});

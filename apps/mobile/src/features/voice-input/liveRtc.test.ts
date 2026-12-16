import { EnvironmentId, ThreadId } from "@goat2/contracts";
import {
  createLiveTimeline,
  reduceLiveTimeline,
  type LiveTimelineEvent,
} from "@goat2/client/live-transcript";
import { afterEach, expect, it, vi } from "vite-plus/test";
import { runRtc, type RtcBridge } from "./liveRtc";
import type { SpeechIO } from "./liveSpeech";

const answer = {
  sessionId: "live-1",
  mode: "thread_live",
  transport: "codex_webrtc_v3_byos",
  authPolicy: "official_app_server_only",
  consumerOauthProxyingAllowed: false,
  sdpAnswer: "answer-sdp",
};
function harness(status = 201) {
  const controller = new AbortController();
  let receive: (text: string) => void = () => {
    throw new Error("not connected");
  };
  let drop: () => void = () => {};
  const opened = Promise.withResolvers<void>();
  const socket = {
    messages(fn: typeof receive) {
      receive = fn;
      opened.resolve();
      return { remove: vi.fn() };
    },
    closed(fn: () => void) {
      drop = fn;
      return { remove: vi.fn() };
    },
    send: vi.fn(async () => {}),
    close: vi.fn(async () => {}),
    control: vi.fn(async () => {}),
  };
  const events: LiveTimelineEvent[] = [];
  const io = {
    target: {
      environmentId: EnvironmentId.make("paired"),
      threadId: ThreadId.make("secret-thread-id"),
      title: "Secret thread title",
    },
    audio: { addListener: vi.fn(), stop: vi.fn(), speak: vi.fn(), capture: vi.fn() },
    signal: controller.signal,
    locale: "ko",
    valid: () => !controller.signal.aborted,
    open: vi.fn(async () => socket),
    post: vi.fn(async (path: string, _body: object) =>
      path.endsWith("/barge-in")
        ? { status: 200, body: "{}" }
        : { status, body: JSON.stringify(answer) },
    ),
    context: () => [{ role: "assistant", text: "Earlier secret context" }],
    transcript: vi.fn((event: LiveTimelineEvent) => {
      events.push(event);
    }),
    phase: vi.fn(),
    level: vi.fn(),
  } satisfies SpeechIO;
  const mount = vi.fn();
  const sent: string[] = [];
  const controls = { speaker: true, muted: false };
  const session = runRtc(io as unknown as SpeechIO, mount, () => controls);
  const bridge: RtcBridge = mount.mock.calls[0]![0];
  bridge.attach((value) => sent.push(value));
  const event = (data: object) => receive(JSON.stringify({ sessionId: "live-1", ...data }));
  return {
    io,
    socket,
    controller,
    session,
    bridge,
    mount,
    sent,
    controls,
    event,
    drop: () => drop(),
    rendered(settleAtMs?: number) {
      let timeline = createLiveTimeline();
      for (const e of events) timeline = reduceLiveTimeline(timeline, e);
      if (settleAtMs !== undefined)
        timeline = reduceLiveTimeline(timeline, { kind: "tick", nowMs: settleAtMs });
      return timeline.items.flatMap((item) =>
        item.kind === "utterance" ? [item.role + ": " + item.text] : [],
      );
    },
    async connect() {
      bridge.receive(JSON.stringify({ offer: "offer-sdp" }));
      await opened.promise;
      event({ type: "ready", transport: "codex_webrtc_v3_byos", turnId: 1 });
      bridge.receive(JSON.stringify({ connected: true }));
    },
  };
}
afterEach(() => {
  vi.useRealTimers();
});

it("keeps the person's and GOAT's interleaved words in two utterances", async () => {
  const h = harness();
  await h.connect();
  h.event({ type: "vad", event: "speech_start", turnId: 1 });
  h.event({ type: "assistant_text_delta", turnId: 1, delta: "네" });
  h.event({ type: "transcript_delta", role: "user", turnId: 1, delta: "PR" });
  h.event({ type: "assistant_text_delta", turnId: 1, delta: "," });
  h.event({ type: "transcript_delta", role: "user", turnId: 1, delta: " 열어줘" });
  h.event({ type: "assistant_text_delta", turnId: 1, delta: " 열게요." });
  h.event({ type: "transcript_done", role: "user", turnId: 1, text: "PR 열어줘" });
  // The old single buffer rendered one mixed string ("네PR, 열어줘 열게요.").
  expect(h.rendered(1e9)).toEqual(["user: PR 열어줘", "assistant: 네, 열게요."]);
  h.controller.abort();
  await expect(h.session).resolves.toBe("ended");
});

it("mutes by message: the media document, the peer and the socket stay", async () => {
  const h = harness();
  await h.connect();
  expect(h.sent).toContain(JSON.stringify({ answer: "answer-sdp", speaker: true, mute: false }));
  h.bridge.send({ mute: true });
  h.bridge.send({ mute: false });
  expect(h.sent.slice(-2)).toEqual(['{"mute":true}', '{"mute":false}']);
  expect(h.mount).toHaveBeenCalledOnce();
  expect(h.socket.close).not.toHaveBeenCalled();
  expect(h.io.phase).toHaveBeenLastCalledWith("listening");
  h.controller.abort();
  await h.session;
});

it("latches mute with the answer so a muted call never sends a live track", async () => {
  const h = harness();
  h.controls.muted = true;
  await h.connect();
  expect(h.sent).toContain(JSON.stringify({ answer: "answer-sdp", speaker: true, mute: true }));
  h.bridge.receive(JSON.stringify({ rms: 0.5 }));
  expect(h.io.level).toHaveBeenLastCalledWith(0);
  h.controller.abort();
  await h.session;
});

it("stops the spoken reply locally and at the host, and restores output when the person speaks", async () => {
  vi.useFakeTimers();
  const h = harness();
  await h.connect();
  h.event({ type: "assistant_text_delta", turnId: 1, delta: "지금 세 개의 스레드가 실행 중이고 첫" });
  h.bridge.interrupt();
  expect(h.sent.at(-1)).toBe('{"cut":true}');
  expect(h.io.post).toHaveBeenLastCalledWith("/api/speech/live/sessions/live-1/barge-in", {
    expectedTurnId: 1,
    reason: "user_stop",
  });
  expect(h.io.phase).toHaveBeenLastCalledWith("interrupted");
  expect(h.rendered()).toEqual(["assistant: 지금 세 개의 스레드가 실행 중이고"]);
  await vi.advanceTimersByTimeAsync(1200);
  expect(h.io.phase).toHaveBeenLastCalledWith("listening");
  h.event({ type: "vad", event: "speech_start", turnId: 2 });
  expect(h.sent.at(-1)).toBe('{"cut":false}');
  h.controller.abort();
  await h.session;
});

it("never retries a refusal and marks only an established drop as reconnectable", async () => {
  const refused = harness(403);
  refused.bridge.receive(JSON.stringify({ offer: "offer-sdp" }));
  await expect(refused.session).rejects.toMatchObject({ code: "not_allowed", transient: false });
  expect(refused.io.post).toHaveBeenCalledOnce();
  expect(refused.io.open).not.toHaveBeenCalled();
  const dropped = harness();
  await dropped.connect();
  dropped.drop();
  await expect(dropped.session).rejects.toMatchObject({ code: "disconnected", transient: true });
  expect(dropped.mount).toHaveBeenLastCalledWith(null);
  // Revocation is a deliberate close by the host: final, with its own cause.
  const revoked = harness();
  await revoked.connect();
  revoked.event({ type: "closed", reason: "client_revoked" });
  await expect(revoked.session).rejects.toMatchObject({ code: "not_allowed", transient: false });
});

it("sends the WebView nothing but media commands", async () => {
  const h = harness();
  await h.connect();
  h.bridge.send({ speaker: false });
  h.bridge.interrupt();
  h.controller.abort();
  await h.session;
  for (const raw of h.sent) {
    expect(Object.keys(JSON.parse(raw)).every((key) => /^(answer|speaker|mute|cut|stop)$/.test(key))).toBe(true);
    expect(raw).not.toMatch(/secret|thread|context|Bearer|token/i);
  }
});

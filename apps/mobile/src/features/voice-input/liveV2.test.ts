import { EnvironmentId, ThreadId } from "@goat2/contracts";
import {
  createLiveTimeline,
  reduceLiveTimeline,
  type LiveTimeline,
  type LiveTimelineEvent,
} from "@goat2/client/live-transcript";
import { expect, it, vi } from "vite-plus/test";
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "client-event" }));
import type { RtcBridge } from "./liveRtc";
import type { SpeechIO } from "./liveSpeech";
import {
  decodeLiveV2Frame,
  decodeLiveV2Started,
  liveV2CallPhase,
  liveV2Cause,
  liveV2Control,
  liveV2TargetRef,
  liveV2Usable,
  readLiveV2,
  runLiveV2,
  type LiveV2Session,
} from "./liveV2";

const descriptor = {
  transports: ["codex_webrtc", "local_stt"],
  providers: ["codex"],
  canType: true,
  canSaveSummary: false,
  workScopes: ["thread"],
  playbackFeedback: false,
  observations: ["thread"],
};
const binding = { sessionId: "s1", epoch: "e1", scopeRevision: 0 };
const started = {
  ...binding,
  acceptedFeatures: { ...descriptor, transports: undefined, providers: undefined },
  media: { kind: "codex_webrtc", answer: "answer-sdp" },
  expiresAt: 1_900_000_000,
};
const caption = (seq: number, role: string, segmentId: string, op: string, text?: string) => ({
  v: 2,
  ...binding,
  seq,
  payload: {
    kind: "caption",
    turnId: "t-" + segmentId,
    role,
    segmentId,
    utteranceId: segmentId,
    rev: seq,
    op,
    ...(text === undefined ? {} : { text }),
  },
});
const work = (seq: number, state: string, extra: object = {}) => ({
  v: 2,
  ...binding,
  seq,
  payload: {
    kind: "work",
    jobId: "job-1",
    revision: seq,
    state,
    targetRef: "thread-1",
    title: "스레드 12개 확인",
    links: [],
    actions: ["approve", "decline"],
    ...extra,
  },
});

it("reads the host's v2 capabilities and treats anything else as no v2", () => {
  expect(readLiveV2(descriptor)).toEqual(descriptor);
  expect(liveV2Usable(readLiveV2(descriptor))).toBe(true);
  expect(readLiveV2({ transports: [] })).toBeNull();
  expect(readLiveV2({ liveV2: descriptor })).toBeNull();
  expect(readLiveV2({ ...descriptor, transports: ["carrier_pigeon"] })).toBeNull();
  expect(readLiveV2({ ...descriptor, canType: "yes" })).toBeNull();
  expect(liveV2Usable(readLiveV2({ ...descriptor, transports: ["gemini_pcm"] }))).toBe(false);
  expect(
    liveV2Usable(readLiveV2({ ...descriptor, unavailableReason: "transport_unavailable" })),
  ).toBe(false);
  expect(liveV2Usable(null)).toBe(false);
});

it("addresses the call the way the host resolves it", () => {
  expect(liveV2TargetRef({ threadId: "thr_1" })).toBe("thread:thr_1");
  expect(liveV2TargetRef({ threadId: "thr_1", botId: "goat" })).toBe("bot:goat");
  expect(liveV2TargetRef({ threadId: "goat2-remote:x" })).toBeNull();
  expect(liveV2TargetRef({ threadId: " thr" })).toBeNull();
});

it("validates the start reply before anything is opened", () => {
  expect(decodeLiveV2Started(JSON.stringify(started))).toMatchObject(binding);
  for (const bad of [
    { ...started, sessionId: "../etc" },
    { ...started, media: { kind: "gemini_pcm", format: "pcm16", sampleRateHz: 16000 } },
    { ...started, media: { kind: "codex_webrtc", answer: "" } },
    { ...started, acceptedFeatures: {} },
    { ...started, expiresAt: 0 },
    { ...started, scopeRevision: -1 },
  ])
    expect(decodeLiveV2Started(JSON.stringify(bad))).toBeNull();
  expect(decodeLiveV2Started("{")).toBeNull();
});

it("decodes a bounded frame and drops foreign, oversized or malformed ones", () => {
  const ok = JSON.stringify(caption(1, "assistant", "a1", "append", "안녕하세요"));
  expect(decodeLiveV2Frame(ok, binding)?.payload).toMatchObject({ kind: "caption", op: "append" });
  expect(decodeLiveV2Frame(ok, { ...binding, sessionId: "other" })).toBeNull();
  expect(decodeLiveV2Frame(ok, { ...binding, epoch: "e2" })).toBeNull();
  for (const bad of [
    { ...caption(1, "system", "a1", "append", "x") },
    { ...caption(1, "assistant", "a1", "rewrite", "x") },
    { ...caption(-1, "assistant", "a1", "append", "x") },
    { ...caption(1, "assistant", "a1", "append", "x"), v: 1 },
    { ...work(1, "running"), payload: { ...work(1, "running").payload, actions: ["shell"] } },
    { ...work(1, "teleported") },
    { v: 2, ...binding, seq: 1, payload: { kind: "eval", code: "1" } },
    { v: 2, ...binding, seq: 1, payload: { kind: "closed", code: "made_up", recoverable: false } },
  ])
    expect(decodeLiveV2Frame(JSON.stringify(bad), binding)).toBeNull();
  expect(decodeLiveV2Frame("x".repeat(256 * 1024 + 1), binding)).toBeNull();
  expect(decodeLiveV2Frame("[1,2", binding)).toBeNull();
  expect(
    decodeLiveV2Frame(
      JSON.stringify({
        v: 2,
        ...binding,
        seq: 4,
        payload: {
          kind: "snapshot",
          throughSeq: 3,
          activeSegments: [],
          recentFinals: [{ firstSeq: 1, caption: caption(1, "user", "u1", "final", "네").payload }],
          generations: [],
          jobs: [work(2, "running").payload],
          notices: [],
        },
      }),
      binding,
    ),
  ).not.toBeNull();
});

it("maps wire phases and codes to what the person sees", () => {
  const phase = (input: string, output: string) =>
    liveV2CallPhase({ turnId: "t", input, output } as Parameters<typeof liveV2CallPhase>[0], 0);
  expect(phase("speech", "playing")).toBe("user");
  expect(phase("listening", "playing")).toBe("speaking");
  expect(phase("listening", "cut")).toBe("interrupted");
  expect(phase("listening", "thinking")).toBe("thinking");
  expect(
    liveV2CallPhase({ turnId: "t", input: "listening", output: "thinking" }, 1),
  ).toBe("working");
  expect(phase("muted", "idle")).toBe("listening");
  expect(liveV2Cause("user_end")).toBeNull();
  expect(liveV2Cause("revoked")).toBe("not_allowed");
  expect(liveV2Cause("limit")).toBe("limit");
  expect(liveV2Cause("provider_error")).toBe("start_failed");
});

it("binds every control to its session, epoch and scope", () => {
  expect(
    JSON.parse(
      liveV2Control(binding, { kind: "decide", args: { requestId: "r1", approve: false } }, "c1"),
    ),
  ).toEqual({ ...binding, clientEventId: "c1", kind: "decide", args: { requestId: "r1", approve: false } });
});

function session(startBody: object = started, status = 201) {
  const controller = new AbortController();
  let receive: (raw: string) => void = () => {
    throw new Error("not connected");
  };
  const opened = Promise.withResolvers<void>();
  const controls: { kind: string; args: Record<string, unknown>; epoch: string }[] = [];
  const socket = {
    messages(fn: typeof receive) {
      receive = fn;
      opened.resolve();
      return { remove: vi.fn() };
    },
    closed: () => ({ remove: vi.fn() }),
    send: vi.fn(async () => {}),
    close: vi.fn(async () => {
      controls.push({ kind: "socket_closed", args: {}, epoch: "" });
    }),
    control: vi.fn(async (raw: string) => {
      controls.push(JSON.parse(raw));
    }),
  };
  let timeline: LiveTimeline = createLiveTimeline();
  const io = {
    target: {
      environmentId: EnvironmentId.make("paired"),
      threadId: ThreadId.make("thread-1"),
      title: "Chat",
    },
    audio: { addListener: vi.fn(), stop: vi.fn(), speak: vi.fn(), capture: vi.fn() },
    signal: controller.signal,
    locale: "ko",
    valid: () => !controller.signal.aborted,
    open: vi.fn(async () => socket),
    post: vi.fn(async (_path: string, _body: object) => ({ status, body: JSON.stringify(startBody) })),
    context: () => [{ role: "assistant", text: "Earlier" }],
    transcript: vi.fn((event: LiveTimelineEvent) => {
      timeline = reduceLiveTimeline(timeline, event);
    }),
    phase: vi.fn(),
    level: vi.fn(),
  } satisfies SpeechIO;
  const mount = vi.fn();
  const handle = { current: null as LiveV2Session | null };
  const sent: string[] = [];
  const done = runLiveV2(io as unknown as SpeechIO, {
    mount,
    controls: () => ({ speaker: true, muted: false }),
    begin: (next) => {
      timeline = createLiveTimeline(next);
    },
    timeline: () => timeline,
    session: (next) => {
      handle.current = next;
    },
  });
  const bridge: RtcBridge = mount.mock.calls[0]![0];
  bridge.attach((value) => sent.push(value));
  return {
    io,
    socket,
    controller,
    controls,
    done,
    bridge,
    handle,
    sent,
    opened,
    frame: (value: object) => receive(JSON.stringify(value)),
    rows: () =>
      timeline.items.map((item) =>
        item.kind === "utterance" ? item.role + ": " + item.text : item.kind + ": " + item.id,
      ),
    offer: () => bridge.receive(JSON.stringify({ offer: "offer-sdp" })),
  };
}

it("starts one v2 session, feeds frames to the reducer and never touches the v1 routes", async () => {
  const h = session();
  h.offer();
  await h.opened.promise;
  expect(h.io.post).toHaveBeenCalledExactlyOnceWith("/api/speech/live/v2/sessions", {
    targetRef: "thread:thread-1",
    media: { kind: "codex_webrtc", offer: "offer-sdp" },
    locale: "ko",
  });
  expect(h.io.open).toHaveBeenCalledExactlyOnceWith("/ws/speech/live/v2/s1");
  expect(h.sent).toContain(JSON.stringify({ answer: "answer-sdp", speaker: true, mute: false }));
  h.frame(caption(1, "user", "u1", "final", "지금 실행 중인 스레드 뭐 있어?"));
  h.frame(caption(2, "assistant", "a1", "append", "세 개가"));
  h.frame(caption(3, "assistant", "a1", "append", " 돌고 있어요."));
  h.frame(work(4, "running"));
  h.frame({ garbage: true });
  expect(h.rows()).toEqual([
    "user: 지금 실행 중인 스레드 뭐 있어?",
    "assistant: 세 개가 돌고 있어요.",
    "activity: job-1",
  ]);
  h.frame({
    v: 2,
    ...binding,
    seq: 5,
    payload: { kind: "phase", turnId: "t", input: "listening", output: "thinking" },
  });
  expect(h.io.phase).toHaveBeenLastCalledWith("working");
  h.controller.abort();
  await expect(h.done).resolves.toBe("ended");
});

it("asks for one resync per gap and shows nothing past it", async () => {
  const h = session();
  h.offer();
  await h.opened.promise;
  h.frame(caption(1, "assistant", "a1", "append", "하나."));
  h.frame(caption(3, "assistant", "a1", "append", " 셋"));
  h.frame(caption(4, "assistant", "a1", "append", " 넷"));
  expect(h.controls.filter((c) => c.kind === "resync")).toEqual([
    expect.objectContaining({ ...binding, kind: "resync", args: { afterSeq: 1 } }),
  ]);
  expect(h.rows()).toEqual(["assistant: 하나."]);
  h.controller.abort();
  await h.done;
});

it("sends a decision once, only for an open request, and declines what is left before stop", async () => {
  const h = session();
  h.offer();
  await h.opened.promise;
  h.frame(work(1, "needs_confirmation", { requestId: "r1" }));
  h.handle.current?.decide("unknown", true);
  expect(h.controls).toEqual([]);
  h.handle.current?.decide("r1", true);
  h.handle.current?.decide("r1", true);
  expect(h.controls.map((c) => [c.kind, c.args])).toEqual([
    ["decide", { requestId: "r1", approve: true }],
  ]);
  h.frame({ ...work(2, "needs_confirmation", { requestId: "r2" }), payload: { ...work(2, "needs_confirmation", { requestId: "r2" }).payload, jobId: "job-2" } });
  h.controller.abort();
  await h.done;
  expect(h.controls.slice(1).map((c) => [c.kind, c.args])).toEqual([
    ["decide", { requestId: "r2", approve: false }],
    ["stop", {}],
    ["socket_closed", {}],
  ]);
  expect(h.handle.current).toBeNull();
});

it("reports a refused or invalid start and never falls back to another route", async () => {
  const refused = session(started, 403);
  refused.offer();
  await expect(refused.done).rejects.toMatchObject({ code: "not_allowed", transient: false });
  expect(refused.io.open).not.toHaveBeenCalled();
  expect(refused.io.post).toHaveBeenCalledOnce();
  // The host's coded status names the cause; a busy microphone is not "could not start".
  const busy = session({ code: "mic_busy", recoverable: true }, 409);
  busy.offer();
  await expect(busy.done).rejects.toMatchObject({ code: "mic_busy", transient: false });
  expect(busy.io.open).not.toHaveBeenCalled();
  const invalid = session({ ...started, media: { kind: "codex_webrtc", answer: "" } });
  invalid.offer();
  await expect(invalid.done).rejects.toMatchObject({ code: "start_failed" });
  expect(invalid.io.open).not.toHaveBeenCalled();
});

it("ends cleanly on user_end, names a revocation, and types only when the host accepts it", async () => {
  const ended = session();
  ended.offer();
  await ended.opened.promise;
  expect(ended.handle.current?.typed("  테스트 돌려줘  ")).toBe(true);
  expect(ended.controls.at(-1)).toMatchObject({ kind: "typed_input", args: { text: "테스트 돌려줘" } });
  ended.frame({ v: 2, ...binding, seq: 1, payload: { kind: "closed", code: "user_end", recoverable: false } });
  await expect(ended.done).resolves.toBe("ended");
  const revoked = session({ ...started, acceptedFeatures: { ...started.acceptedFeatures, canType: false } });
  revoked.offer();
  await revoked.opened.promise;
  expect(revoked.handle.current?.typed("hello")).toBe(false);
  revoked.frame({ v: 2, ...binding, seq: 1, payload: { kind: "closed", code: "revoked", recoverable: false } });
  await expect(revoked.done).rejects.toMatchObject({ code: "not_allowed" });
});

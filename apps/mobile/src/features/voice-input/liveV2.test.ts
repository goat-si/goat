import { EnvironmentId, ThreadId } from "@goat2/contracts";
import {
  createLiveTimeline,
  reduceLiveTimeline,
  type LiveTimeline,
  type LiveTimelineEvent,
} from "@goat2/client/live-transcript";
import { afterEach, expect, it, vi } from "vite-plus/test";
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "client-event" }));
import type { RtcBridge } from "./liveRtc";
import type { SpeechIO } from "./liveSpeech";
import {
  decodeLiveV2Frame,
  decodeLiveV2Started,
  liveV2CallPhase,
  liveV2Cause,
  liveV2Control,
  liveV2Enabled,
  liveV2StatePhase,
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
  // A bot call names the tab on screen; the bare form is the bot's own session thread.
  expect(liveV2TargetRef({ threadId: "thr_1", botId: "goat" })).toBe("bot:goat:thread:thr_1");
  expect(liveV2TargetRef({ threadId: "", botId: "goat" })).toBe("bot:goat");
  expect(liveV2TargetRef({ threadId: "goat2-remote:x" })).toBeNull();
  expect(liveV2TargetRef({ threadId: " thr" })).toBeNull();
  expect(liveV2TargetRef({ threadId: "" })).toBeNull();
  // A tab that cannot be named is refused. It is never widened to the bot's default thread.
  expect(liveV2TargetRef({ threadId: "goat2-remote:x", botId: "goat" })).toBeNull();
  expect(liveV2TargetRef({ threadId: "thr_1 ", botId: "goat" })).toBeNull();
  for (const bot of ["", " goat", "go:at", "goat:thread:thr_2"])
    expect(liveV2TargetRef({ threadId: "thr_1", botId: bot })).toBeNull();
  expect(liveV2TargetRef({ threadId: "스레드", botId: "봇" })).toBe("bot:봇:thread:스레드");
  // The whole reference is one host id of at most 256 characters.
  expect(liveV2TargetRef({ threadId: "t".repeat(249) })).toHaveLength(256);
  expect(liveV2TargetRef({ threadId: "t".repeat(250) })).toBeNull();
});

const builtSwitch = process.env.EXPO_PUBLIC_LIVE_V2;
afterEach(() => {
  if (builtSwitch === undefined) delete process.env.EXPO_PUBLIC_LIVE_V2;
  else process.env.EXPO_PUBLIC_LIVE_V2 = builtSwitch;
});
it("is off unless the build says EXPO_PUBLIC_LIVE_V2=1", () => {
  delete process.env.EXPO_PUBLIC_LIVE_V2;
  expect(liveV2Enabled()).toBe(false);
  process.env.EXPO_PUBLIC_LIVE_V2 = "";
  expect(liveV2Enabled()).toBe(false);
  process.env.EXPO_PUBLIC_LIVE_V2 = "0";
  expect(liveV2Enabled()).toBe(false);
  process.env.EXPO_PUBLIC_LIVE_V2 = "true";
  expect(liveV2Enabled()).toBe(false);
  process.env.EXPO_PUBLIC_LIVE_V2 = "1";
  expect(liveV2Enabled()).toBe(true);
});

it("accepts everything the host contract allows and nothing past its bounds", () => {
  const frame = (payload: object) =>
    decodeLiveV2Frame(JSON.stringify({ v: 2, ...binding, seq: 1, payload }), binding);
  const job = work(1, "running").payload;
  // Host ids are opaque: 1 to 256 characters of any script, counted as the host counts them.
  for (const jobId of ["가".repeat(256), "🎙".repeat(256), "item_A/b+c=", "a".repeat(256)])
    expect(frame({ ...job, jobId }), jobId.slice(0, 8)).not.toBeNull();
  for (const jobId of ["", "   ", "가".repeat(257), "🎙".repeat(257), 7])
    expect(frame({ ...job, jobId })).toBeNull();
  expect(frame({ ...job, targetRef: "bot:" + "b".repeat(100) + ":thread:" + "t".repeat(100) })).not.toBeNull();
  // Titles, labels and notices: 1 to 8192 characters, never blank.
  expect(frame({ ...job, title: "제".repeat(8192) })).not.toBeNull();
  for (const title of ["", "  ", "제".repeat(8193)]) expect(frame({ ...job, title })).toBeNull();
  const link = { kind: "thread", targetRef: "thread:thr_1", label: "Thread" };
  expect(frame({ ...job, links: Array(64).fill(link), actions: Array(64).fill("open") })).not.toBeNull();
  expect(frame({ ...job, links: Array(65).fill(link) })).toBeNull();
  expect(frame({ ...job, actions: Array(65).fill("open") })).toBeNull();
  expect(frame({ ...job, links: [{ ...link, label: " " }] })).toBeNull();
  // A frame is capped by its encoded size, as on the host.
  const big = (chars: number) =>
    JSON.stringify({
      v: 2,
      ...binding,
      seq: 1,
      payload: {
        kind: "snapshot",
        throughSeq: 1,
        activeSegments: [],
        recentFinals: Array.from({ length: Math.ceil(chars / 8000) }, (_, i) => ({
          firstSeq: 1,
          caption: { ...caption(1, "user", "u" + i, "final", "한".repeat(8000)).payload },
        })),
        generations: [],
        jobs: [],
        notices: [],
      },
    });
  expect(new TextEncoder().encode(big(80_000)).length).toBeLessThan(256 * 1024);
  expect(decodeLiveV2Frame(big(80_000), binding)).not.toBeNull();
  // 96,000 Korean characters fit in 256 Ki UTF-16 units but not in 256 KiB.
  expect(big(96_000).length).toBeLessThan(256 * 1024);
  expect(decodeLiveV2Frame(big(96_000), binding)).toBeNull();
  // The session id becomes a socket path, so it keeps the tunnel's alphabet; the epoch is opaque.
  expect(decodeLiveV2Started(JSON.stringify({ ...started, epoch: "에포크/1" }))).not.toBeNull();
  for (const sessionId of ["live:1", "a/b", "..", "세션", "a".repeat(129)])
    expect(decodeLiveV2Started(JSON.stringify({ ...started, sessionId }))).toBeNull();
  const answer = (length: number) => ({ ...started, media: { kind: "codex_webrtc", answer: "v".repeat(length) } });
  expect(decodeLiveV2Started(JSON.stringify(answer(65_536)))).not.toBeNull();
  expect(decodeLiveV2Started(JSON.stringify(answer(65_537)))).toBeNull();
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
  const watchers = new Set<() => void>();
  const done = runLiveV2(io as unknown as SpeechIO, {
    mount,
    controls: () => ({ speaker: true, muted: false }),
    begin: (next) => {
      timeline = createLiveTimeline(next);
    },
    timeline: () => timeline,
    watch: (listener) => {
      watchers.add(listener);
      return () => watchers.delete(listener);
    },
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
    watchers,
    /** The reducer moved on its own clock (a row timed out), with no frame from the host. */
    tick: (nowMs: number) => {
      timeline = reduceLiveTimeline(timeline, { kind: "tick", nowMs });
      for (const listener of watchers) listener();
    },
    state: () => timeline,
    connect: () => bridge.receive(JSON.stringify({ connected: true })),
    phases: () => io.phase.mock.calls.map(([phase]) => phase as string),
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
  // Frames are reduced at once, but nothing is called connected before media is up.
  expect(h.io.phase).not.toHaveBeenCalled();
  h.connect();
  expect(h.phases()).toEqual(["listening", "working"]);
  h.controller.abort();
  await expect(h.done).resolves.toBe("ended");
  expect(h.watchers.size).toBe(0);
});

const phase = (seq: number, input: string, output: string, outputGeneration?: string) => ({
  v: 2,
  ...binding,
  seq,
  payload: { kind: "phase", turnId: "t", input, output, ...(outputGeneration ? { outputGeneration } : {}) },
});
const snapshot = (throughSeq: number, extra: object = {}) => ({
  v: 2,
  ...binding,
  seq: throughSeq,
  payload: {
    kind: "snapshot",
    throughSeq,
    activeSegments: [],
    recentFinals: [],
    generations: [],
    jobs: [],
    notices: [],
    ...extra,
  },
});

it("publishes no label before media is connected, then listening once and the reducer's state", async () => {
  const h = session();
  h.offer();
  await h.opened.promise;
  // The host's attach snapshot and early phases arrive before WebRTC is up.
  h.frame(snapshot(0));
  h.frame(phase(1, "listening", "thinking"));
  h.tick(1);
  expect(h.io.phase).not.toHaveBeenCalled();
  h.connect();
  expect(h.phases()).toEqual(["listening", "thinking"]);
  // A repeated media event completes nothing a second time.
  h.connect();
  h.frame(caption(2, "assistant", "a1", "append", "네"));
  h.frame(caption(3, "assistant", "a1", "append", ", 확인할게요."));
  expect(h.phases()).toEqual(["listening", "thinking"]);
  h.frame(phase(4, "listening", "playing", "g1"));
  h.frame(phase(5, "speech", "playing", "g1"));
  h.frame(phase(6, "listening", "idle"));
  expect(h.phases()).toEqual(["listening", "thinking", "speaking", "user", "listening"]);
  h.controller.abort();
  await h.done;
});

it("ends an unanswered start as unreachable when media never connects", async () => {
  vi.useFakeTimers();
  try {
    const h = session();
    h.offer();
    await h.opened.promise;
    h.frame(snapshot(0));
    h.frame(phase(1, "listening", "idle"));
    const settled = expect(h.done).rejects.toMatchObject({ code: "host_offline", transient: false });
    await vi.advanceTimersByTimeAsync(40_000);
    await settled;
    expect(h.io.phase).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});

it("takes the label from reducer state: a frame past a gap changes nothing, the snapshot does", async () => {
  const h = session();
  h.offer();
  await h.opened.promise;
  h.connect();
  h.frame(phase(1, "listening", "thinking"));
  expect(h.phases()).toEqual(["listening", "thinking"]);
  // Sequence 2 is lost. The reducer holds everything past the gap, and so does the label.
  h.frame(phase(3, "listening", "playing", "g9"));
  h.frame(phase(3, "listening", "playing", "g9"));
  expect(h.phases()).toEqual(["listening", "thinking"]);
  h.handle.current?.interrupt();
  expect(h.controls.filter((c) => c.kind === "interrupt")).toEqual([]);
  // The snapshot restores an assistant row that is still being spoken, and no phase frame.
  h.frame(
    snapshot(3, {
      activeSegments: [{ firstSeq: 2, caption: caption(2, "assistant", "a1", "append", "지금 말하는 중").payload }],
      generations: [{ turnId: "t-a1", outputGeneration: "g2", cut: false }],
    }),
  );
  expect(h.state().phase).toBeUndefined();
  expect(liveV2StatePhase(h.state())).toBe("speaking");
  expect(h.phases()).toEqual(["listening", "thinking", "speaking"]);
  // The generation comes from the snapshot too: Stop speaking names it right after the resync.
  h.handle.current?.interrupt();
  expect(h.controls.at(-1)).toMatchObject({ kind: "interrupt", args: { outputGeneration: "g2" } });
  // The row times out with no further frame; the label follows the reducer's own clock.
  h.tick(60_000);
  expect(liveV2StatePhase(h.state())).toBe("listening");
  expect(h.phases().at(-1)).toBe("listening");
  // A snapshot at the same position is taken only when one was asked for.
  h.frame(snapshot(3, { jobs: [work(3, "running").payload] }));
  expect(h.phases().at(-1)).toBe("listening");
  h.controller.abort();
  await h.done;
});

it("reads a snapshot's label from what it restored", () => {
  const restore = (extra: object) =>
    reduceLiveTimeline(createLiveTimeline(binding), {
      kind: "frame",
      frame: snapshot(4, extra) as never,
      atMs: 0,
    });
  const segment = (role: string, op: string) => ({
    firstSeq: 1,
    caption: caption(1, role, role[0] + "1", op, "말").payload,
  });
  expect(liveV2StatePhase(restore({}))).toBe("listening");
  expect(liveV2StatePhase(restore({ activeSegments: [segment("user", "append")] }))).toBe("user");
  expect(liveV2StatePhase(restore({ activeSegments: [segment("assistant", "append")] }))).toBe("speaking");
  expect(liveV2StatePhase(restore({ recentFinals: [segment("assistant", "final")] }))).toBe("listening");
  expect(liveV2StatePhase(restore({ jobs: [work(2, "running").payload] }))).toBe("working");
  expect(liveV2StatePhase(restore({ jobs: [work(2, "succeeded").payload] }))).toBe("listening");
});

it("keeps a cut through a snapshot that names no playing generation and lifts it for a newer one", async () => {
  const h = session();
  h.offer();
  await h.opened.promise;
  h.connect();
  h.frame(phase(1, "listening", "playing", "g1"));
  h.handle.current?.interrupt();
  const cuts = () => h.sent.filter((value) => value.includes('"cut"'));
  expect(cuts()).toEqual(['{"cut":true}']);
  // The host confirms the cut: the queued sound of g1 stays off.
  h.frame(snapshot(2, { generations: [{ turnId: "t", outputGeneration: "g1", cut: true }] }));
  expect(cuts()).toEqual(['{"cut":true}']);
  h.handle.current?.interrupt();
  expect(h.controls.filter((c) => c.kind === "interrupt")).toHaveLength(1);
  // The stopped generation stays silent even when the host names it as playing again.
  h.frame(snapshot(3, { generations: [{ turnId: "t", outputGeneration: "g1", cut: false }] }));
  h.frame(phase(4, "listening", "playing", "g1"));
  expect(cuts()).toEqual(['{"cut":true}']);
  // A newer one is heard.
  h.frame(snapshot(5, { generations: [{ turnId: "t2", outputGeneration: "g2", cut: false }] }));
  expect(cuts()).toEqual(['{"cut":true}', '{"cut":false}']);
  h.controller.abort();
  await h.done;
});

it("shows the person speaking over an older idle or cut phase, and a cut only for a moment", async () => {
  vi.useFakeTimers();
  try {
    const h = session();
    h.offer();
    await h.opened.promise;
    h.connect();
    // The Codex transport sends the person's words as captions, with no speech phase.
    h.frame(phase(1, "listening", "idle"));
    h.frame(caption(2, "user", "u1", "append", "지금"));
    expect(h.phases()).toEqual(["listening", "user"]);
    h.frame(caption(3, "user", "u1", "final", "지금 뭐 하고 있어?"));
    h.frame(phase(4, "listening", "playing", "g1"));
    h.frame(phase(5, "listening", "cut", "g1"));
    expect(h.phases()).toEqual(["listening", "user", "listening", "speaking", "interrupted"]);
    // Stopped is a moment: with nothing else from the host the call is listening again.
    await vi.advanceTimersByTimeAsync(1199);
    expect(h.phases().at(-1)).toBe("interrupted");
    await vi.advanceTimersByTimeAsync(1);
    expect(h.phases().at(-1)).toBe("listening");
    h.frame(caption(6, "user", "u2", "append", "다시"));
    expect(h.phases().at(-1)).toBe("user");
    // A second cut is shown again, and the person's words still come first.
    h.frame(caption(7, "user", "u2", "final", "다시 말해줘"));
    h.frame(phase(8, "listening", "playing", "g2"));
    h.frame(phase(9, "listening", "cut", "g2"));
    expect(h.phases().at(-1)).toBe("interrupted");
    h.frame(caption(10, "user", "u3", "append", "아니"));
    expect(h.phases().at(-1)).toBe("user");
    h.controller.abort();
    await h.done;
    // Nothing fires after the session ended.
    const count = h.phases().length;
    await vi.advanceTimersByTimeAsync(5000);
    expect(h.phases()).toHaveLength(count);
  } finally {
    vi.useRealTimers();
  }
});

it("leaves no listener behind when the socket ends the session while it is being subscribed to", async () => {
  for (const during of ["messages", "closed"] as const) {
    const h = session();
    const removed: string[] = [];
    h.socket.messages = (fn: (raw: string) => void) => {
      if (during === "messages")
        fn(JSON.stringify({ v: 2, ...binding, seq: 1, payload: { kind: "closed", code: "revoked", recoverable: false } }));
      return { remove: vi.fn(() => removed.push("messages")) };
    };
    h.socket.closed = ((fn: () => void) => {
      if (during === "closed") fn();
      return { remove: vi.fn(() => removed.push("closed")) };
    }) as typeof h.socket.closed;
    h.offer();
    await expect(h.done).rejects.toMatchObject({ code: during === "messages" ? "not_allowed" : "disconnected" });
    expect(h.watchers.size).toBe(0);
    expect(removed).toEqual(during === "messages" ? ["messages"] : ["messages", "closed"]);
  }
});

it("refuses frames the host's own validation would refuse", () => {
  const frame = (extra: object, payload: object) =>
    decodeLiveV2Frame(JSON.stringify({ v: 2, ...binding, seq: 1, payload, ...extra }), binding);
  const said = caption(1, "assistant", "a1", "append", "네").payload;
  expect(frame({}, said)).not.toBeNull();
  // Counters are the host's u32: a larger one would park the reducer past every real frame.
  expect(frame({ seq: 0xffff_ffff }, said)).not.toBeNull();
  expect(frame({ seq: 0x1_0000_0000 }, said)).toBeNull();
  expect(frame({ scopeRevision: 0x1_0000_0000 }, said)).toBeNull();
  expect(frame({}, { ...said, rev: 0x1_0000_0000 })).toBeNull();
  expect(frame({}, snapshot(0x1_0000_0000).payload)).toBeNull();
  expect(frame({}, snapshot(0xffff_ffff).payload)).not.toBeNull();
  expect(frame({}, { ...work(1, "running").payload, revision: 0x1_0000_0000 })).toBeNull();
  // Text that is added or replaced is present; only assistant output is interrupted.
  const bare = (role: string, op: string) => caption(1, role, "s1", op).payload;
  expect(frame({}, bare("assistant", "append"))).toBeNull();
  expect(frame({}, bare("assistant", "replace"))).toBeNull();
  expect(frame({}, bare("assistant", "final"))).not.toBeNull();
  expect(frame({}, bare("assistant", "interrupt"))).not.toBeNull();
  expect(frame({}, bare("user", "interrupt"))).toBeNull();
  // Every segment of a snapshot carries its complete text.
  expect(frame({}, snapshot(1, { recentFinals: [{ firstSeq: 1, caption: bare("assistant", "final") }] }).payload)).toBeNull();
  expect(frame({}, snapshot(1, { recentFinals: [{ firstSeq: 0x1_0000_0000, caption: said }] }).payload)).toBeNull();
  expect(decodeLiveV2Started(JSON.stringify({ ...started, scopeRevision: 0x1_0000_0000 }))).toBeNull();
});

it("treats what the host says on purpose as final and only a silent drop as retryable", async () => {
  const closedBy = async (code: string) => {
    const h = session();
    h.offer();
    await h.opened.promise;
    h.connect();
    h.frame({ v: 2, ...binding, seq: 1, payload: { kind: "closed", code, recoverable: false } });
    return h.done;
  };
  // A scope that moved ends this session as a drop the person restarts; it is not retried here.
  await expect(closedBy("scope_changed")).rejects.toMatchObject({ code: "disconnected", transient: false });
  await expect(closedBy("disconnected")).rejects.toMatchObject({ code: "disconnected", transient: false });
  await expect(closedBy("host_offline")).rejects.toMatchObject({ code: "host_offline", transient: false });
  expect(liveV2Cause("scope_changed")).toBe("disconnected");
  const fatal = session();
  fatal.offer();
  await fatal.opened.promise;
  fatal.connect();
  // A close that arrives past a gap still ends the session.
  fatal.frame({ v: 2, ...binding, seq: 7, payload: { kind: "error", code: "provider_error", recoverable: false } });
  await expect(fatal.done).rejects.toMatchObject({ code: "start_failed", transient: false });
  const dropped = session();
  dropped.offer();
  await dropped.opened.promise;
  dropped.connect();
  dropped.bridge.fail();
  await expect(dropped.done).rejects.toMatchObject({ code: "disconnected", transient: true });
  const early = session();
  early.offer();
  await early.opened.promise;
  early.bridge.fail();
  await expect(early.done).rejects.toMatchObject({ code: "disconnected", transient: false });
});

it("reports a phone without WebRTC before any offer, and never after one", async () => {
  const bare = session();
  bare.bridge.receive(JSON.stringify({ unsupported: true }));
  await expect(bare.done).resolves.toBe("unsupported");
  expect(bare.io.post).not.toHaveBeenCalled();
  expect(bare.io.open).not.toHaveBeenCalled();
  expect(bare.io.phase).not.toHaveBeenCalled();
  const offered = session();
  offered.offer();
  await offered.opened.promise;
  offered.bridge.receive(JSON.stringify({ unsupported: true }));
  await expect(offered.done).rejects.toMatchObject({ code: "start_failed", transient: false });
});

it("takes nothing from a frame of an older scope", async () => {
  const h = session({ ...started, scopeRevision: 2 });
  h.offer();
  await h.opened.promise;
  h.connect();
  h.frame({
    ...snapshot(0, {
      activeSegments: [{ firstSeq: 0, caption: caption(0, "assistant", "a1", "append", "이전 대상").payload }],
      generations: [{ turnId: "t", outputGeneration: "g-old", cut: false }],
    }),
    scopeRevision: 1,
  });
  h.handle.current?.interrupt();
  expect(h.controls.filter((c) => c.kind === "interrupt")).toEqual([]);
  expect(h.phases()).toEqual(["listening"]);
  h.controller.abort();
  await h.done;
});

it("keeps the call when the host refuses one control, and binds controls to the scope it acknowledged", async () => {
  const h = session({ ...started, scopeRevision: 1 });
  h.offer();
  await h.opened.promise;
  h.connect();
  const at = (seq: number, scopeRevision: number, payload: object) =>
    h.frame({ v: 2, ...binding, seq, scopeRevision, payload });
  at(1, 1, phase(1, "listening", "playing", "g1").payload);
  h.handle.current?.interrupt();
  expect(h.controls.at(-1)).toMatchObject({ kind: "interrupt", scopeRevision: 1 });
  // A refused control comes back as a recoverable error (a stale generation, a scope the host
  // already left, an input it does not take). None of them ends the call.
  for (const [seq, code] of [[2, "invalid_frame"], [3, "scope_changed"], [4, "not_allowed"]] as const)
    at(seq, 1, { kind: "error", code, recoverable: true });
  expect(h.handle.current).not.toBeNull();
  expect(h.socket.close).not.toHaveBeenCalled();
  // The host moved to scope revision 2: every later control carries it, and an older frame
  // that arrives late does not bring the old revision back.
  at(5, 2, phase(5, "listening", "playing", "g2").payload);
  at(6, 1, phase(6, "listening", "idle").payload);
  h.frame(work(6, "needs_confirmation", { requestId: "r1" }));
  at(6, 2, work(6, "needs_confirmation", { requestId: "r1" }).payload);
  h.handle.current?.decide("r1", false);
  expect(h.controls.at(-1)).toMatchObject({ kind: "decide", scopeRevision: 2 });
  h.handle.current?.interrupt();
  expect(h.controls.at(-1)).toMatchObject({ kind: "interrupt", scopeRevision: 2, args: { outputGeneration: "g2" } });
  // This phone reports no playback position: it never sends a control the session did not accept.
  const sent = new Set(h.controls.map((control) => control.kind));
  expect([...sent].sort()).toEqual(["decide", "interrupt"]);
  h.controller.abort();
  await expect(h.done).resolves.toBe("ended");
});

it("reads a scope refusal at start as a refusal", async () => {
  const refused = session({ code: "scope_changed", recoverable: false }, 403);
  refused.offer();
  await expect(refused.done).rejects.toMatchObject({ code: "not_allowed", transient: false });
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

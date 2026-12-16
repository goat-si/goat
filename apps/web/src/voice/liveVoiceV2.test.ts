// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveV2ClientFrame, LiveV2Status } from "@goat2/contracts-rs";
import { createLiveTimeline, reduceLiveTimeline, type LiveTimeline } from "@goat2/client/live-transcript";
import { resetLiveVoiceCapabilitiesForTest } from "./liveVoiceCapabilities.ts";
import { DEFAULT_LIVE_VOICE_PREFERENCES, writeLiveVoicePreferences } from "./liveVoicePreferences.ts";
import { livePlayout } from "./liveVoicePlayback.ts";
import {
  approveLiveVoiceActivity,
  declineLiveVoiceActivity,
  followLiveVoiceThread,
  getLiveVoiceSnapshot,
  restartLiveVoiceCall,
  sendLiveVoiceTypedInput,
  startLiveVoiceSession,
  stopLiveVoiceSession,
} from "./liveVoiceSession.ts";
import { getLiveTimelineItems } from "./liveVoiceTimeline.ts";
import { FakeSocket } from "./voiceTestFakes.ts";
import {
  applyLiveV2Effect,
  decodeLiveV2ServerFrame,
  encodeLiveV2ClientFrame,
  LIVE_V2_SERVER_MAX_BYTES,
  LiveV2Channel,
  LiveV2ProviderQueue,
  liveV2TargetRef,
  parseLiveV2Capabilities,
  parseLiveV2Started,
  pickLiveV2Transport,
  type LiveV2Effect,
} from "./liveVoiceV2.ts";

const descriptor = {
  transports: ["openai_webrtc", "gemini_pcm", "local_stt"],
  providers: ["openai", "gemini", "local"],
  canType: true,
  canSaveSummary: false,
  workScopes: ["thread", "bot"],
  playbackFeedback: true,
  observations: ["thread"],
};
const frame = (seq: number, payload: object, extra: object = {}) => JSON.stringify({ v: 2, sessionId: "s1", epoch: "e1", seq, scopeRevision: 0, payload, ...extra });
const caption = (rev: number, op: string, text: string | undefined, extra: object = {}) => ({
  kind: "caption",
  turnId: "t1",
  role: "assistant",
  segmentId: "seg1",
  utteranceId: "u1",
  outputGeneration: "g1",
  rev,
  op,
  ...(text === undefined ? {} : { text }),
  ...extra,
});

describe("Live v2 negotiation", () => {
  it("accepts a well-formed descriptor and treats anything else as a v1-only host", () => {
    expect(parseLiveV2Capabilities(descriptor)).toEqual(descriptor);
    expect(parseLiveV2Capabilities(undefined)).toBeNull();
    expect(parseLiveV2Capabilities({ ...descriptor, transports: ["carrier_pigeon"] })).toBeNull();
    expect(parseLiveV2Capabilities({ ...descriptor, canType: "yes" })).toBeNull();
    expect(parseLiveV2Capabilities({ transports: ["local_stt"] })).toBeNull();
  });

  it("keeps an explicit preference on its own provider and never switches provider by itself", () => {
    const caps = parseLiveV2Capabilities(descriptor);
    expect(pickLiveV2Transport("byok_realtime", caps)).toBe("openai_webrtc");
    expect(pickLiveV2Transport("composable_pipeline", caps)).toBe("local_stt");
    // Codex is not offered on v2 by this host: an explicit Codex preference stays on v1.
    expect(pickLiveV2Transport("codex_webrtc_v3_byos", caps)).toBeNull();
    expect(pickLiveV2Transport("auto", caps)).toBe("openai_webrtc");
    expect(pickLiveV2Transport("auto", parseLiveV2Capabilities({ ...descriptor, transports: ["local_stt", "gemini_pcm"] }))).toBe("local_stt");
    expect(pickLiveV2Transport("auto", parseLiveV2Capabilities({ ...descriptor, unavailableReason: "overloaded" }))).toBeNull();
    expect(pickLiveV2Transport("auto", null)).toBeNull();
  });

  it("names the target by kind and id, and refuses a start answer for another transport", () => {
    expect(liveV2TargetRef("thread_live", "thr-1", null)).toBe("thread:thr-1");
    expect(liveV2TargetRef("bot_live", "thr-1", "main")).toBe("bot:main");
    expect(liveV2TargetRef("bot_live", "thr-1", null)).toBeNull();
    const started = {
      sessionId: "s1",
      epoch: "e1",
      scopeRevision: 0,
      acceptedFeatures: { canType: true, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: [] },
      media: { kind: "local_stt", format: "pcm16", sampleRateHz: 16_000 },
      expiresAt: 10,
    };
    expect(parseLiveV2Started(started, "local_stt")?.sessionId).toBe("s1");
    expect(parseLiveV2Started(started, "gemini_pcm")).toBeNull();
    expect(parseLiveV2Started({ ...started, epoch: "" }, "local_stt")).toBeNull();
    expect(parseLiveV2Started({ ...started, media: { kind: "codex_webrtc" } }, "codex_webrtc")).toBeNull();
  });
});

describe("Live v2 frame codec", () => {
  it("decodes every payload kind and refuses malformed frames down to the payload", () => {
    expect(decodeLiveV2ServerFrame(frame(1, caption(1, "append", "안녕")))?.payload.kind).toBe("caption");
    expect(decodeLiveV2ServerFrame(frame(1, { kind: "phase", turnId: "t1", input: "speech", output: "idle" }))?.payload.kind).toBe("phase");
    expect(decodeLiveV2ServerFrame(frame(1, { kind: "closed", code: "user_end", recoverable: false }))?.payload.kind).toBe("closed");
    const work = { kind: "work", jobId: "j1", revision: 1, state: "running", targetRef: "thread:a", title: "Run tests", links: [{ kind: "thread", targetRef: "thread:a", label: "Tests" }], actions: ["cancel"] };
    expect(decodeLiveV2ServerFrame(frame(1, work))?.payload.kind).toBe("work");
    expect(decodeLiveV2ServerFrame(frame(1, { kind: "snapshot", throughSeq: 4, activeSegments: [], recentFinals: [{ firstSeq: 1, caption: caption(1, "final", "ok") }], generations: [], jobs: [work], notices: [] }))?.payload.kind).toBe("snapshot");

    expect(decodeLiveV2ServerFrame("{")).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, caption(1, "append", "x"), { v: 1 }))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(-1, caption(1, "append", "x")))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1.5, caption(1, "append", "x")))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, caption(1, "append", "x", { role: "system" })))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, caption(1, "shout", "x")))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, { ...work, actions: ["approve", "self_destruct"] }))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, { ...work, title: "" }))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, { kind: "snapshot", throughSeq: 1, activeSegments: [{ firstSeq: 1, caption: { kind: "caption" } }], recentFinals: [], generations: [], jobs: [], notices: [] }))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, { kind: "error", code: "made_up", recoverable: true }))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, { kind: "telemetry" }))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, caption(1, "append", "x".repeat(LIVE_V2_SERVER_MAX_BYTES))))).toBeNull();
  });

  it("refuses to send a control over the host's 32 KiB limit", () => {
    const control = (text: string): LiveV2ClientFrame => ({ kind: "typed_input", sessionId: "s1", epoch: "e1", scopeRevision: 0, clientEventId: "c1", args: { text } });
    expect(encodeLiveV2ClientFrame(control("짧은 글"))).toContain("typed_input");
    expect(encodeLiveV2ClientFrame(control("가".repeat(12_000)))).toBeNull();
  });
});

describe("Live v2 channel", () => {
  function channel() {
    let timeline: LiveTimeline = createLiveTimeline({ sessionId: "s1", epoch: "e1", scopeRevision: 0 });
    let now = 0;
    const sent: Array<{ kind: string; args: Record<string, unknown>; scopeRevision: number }> = [];
    const effects: LiveV2Effect[] = [];
    const ch = new LiveV2Channel(
      { sessionId: "s1", epoch: "e1", scopeRevision: 0 },
      {
        send: (text) => {
          sent.push(JSON.parse(text) as (typeof sent)[number]);
          return true;
        },
        dispatch: (event) => (timeline = reduceLiveTimeline(timeline, event)),
        getTimeline: () => timeline,
        now: () => now,
        onEffect: (effect) => effects.push(effect),
      },
    );
    return { ch, sent, effects, timeline: () => timeline, advance: (ms: number) => (now += ms) };
  }
  const texts = (timeline: LiveTimeline) => timeline.items.filter((item) => item.kind === "utterance").map((item) => [item.text, item.state]);

  it("applies effects only for frames the reducer accepted", () => {
    const c = channel();
    expect(c.ch.receive(frame(1, caption(1, "append", "지금 세 개가 ")))).toBe(true);
    expect(c.ch.receive(frame(2, { kind: "phase", turnId: "t1", outputGeneration: "g1", input: "listening", output: "playing" }))).toBe(true);
    expect(c.effects.map((e) => e.kind)).toEqual(["phase", "playing"]);
    // A duplicate, a frame of another session and a frame of another epoch change nothing and cause nothing.
    expect(c.ch.receive(frame(2, { kind: "phase", turnId: "t1", outputGeneration: "g1", input: "listening", output: "cut" }))).toBe(false);
    expect(c.ch.receive(frame(3, { kind: "phase", turnId: "t1", input: "listening", output: "cut" }, { sessionId: "other" }))).toBe(false);
    expect(c.ch.receive(frame(3, { kind: "phase", turnId: "t1", input: "listening", output: "cut" }, { epoch: "e0" }))).toBe(false);
    expect(c.effects.map((e) => e.kind)).toEqual(["phase", "playing"]);
    expect(c.ch.receive(frame(3, { kind: "phase", turnId: "t1", outputGeneration: "g1", input: "speech", output: "cut" }))).toBe(true);
    expect(c.effects.slice(2)).toEqual([
      { kind: "phase", phase: expect.objectContaining({ output: "cut" }) },
      { kind: "cut", generation: "g1" },
    ]);
    expect(texts(c.timeline())).toEqual([
      ["지금 세 개가", "interrupted"],
      ["", "interim"],
    ]);
  });

  it("asks for a resync on a gap, does not stitch across it, and restores from the snapshot", () => {
    const c = channel();
    c.ch.receive(frame(1, caption(1, "append", "one ")));
    expect(c.ch.receive(frame(3, caption(3, "append", "three ")))).toBe(false);
    expect(c.timeline().needsResync).toBe(true);
    expect(c.sent).toEqual([expect.objectContaining({ kind: "resync", args: { afterSeq: 1 } })]);
    // More frames during the gap do not flood the host with resync requests.
    c.ch.receive(frame(4, caption(4, "append", "four ")));
    expect(c.sent).toHaveLength(1);
    c.advance(3_000);
    c.ch.receive(frame(5, caption(5, "append", "five ")));
    expect(c.sent).toHaveLength(2);
    expect(texts(c.timeline())).toEqual([["one", "streaming"]]);

    const snapshot = {
      kind: "snapshot",
      throughSeq: 5,
      activeSegments: [{ firstSeq: 1, caption: caption(5, "replace", "one two three four five ") }],
      recentFinals: [],
      generations: [{ turnId: "t1", outputGeneration: "g1", cut: false }],
      jobs: [],
      notices: [],
    };
    expect(c.ch.receive(frame(6, snapshot))).toBe(true);
    expect(c.effects.at(-1)).toMatchObject({ kind: "snapshot", cuts: [] });
    expect(c.timeline().needsResync).toBe(false);
    expect(texts(c.timeline())).toEqual([["one two three four five", "streaming"]]);
    // Replay continues strictly after throughSeq.
    expect(c.ch.receive(frame(5, caption(6, "append", "stale ")))).toBe(false);
    expect(c.ch.receive(frame(6, caption(6, "final", "one two three four five.")))).toBe(true);
    expect(texts(c.timeline())).toEqual([["one two three four five.", "final"]]);
  });

  it("latches a terminal error that arrives during a gap, once, and stops asking for resync", () => {
    const c = channel();
    c.ch.receive(frame(1, caption(1, "append", "one ")));
    // seq 2 was lost; the reducer will not accept seq 3, but the session is still over.
    expect(c.ch.receive(frame(3, { kind: "error", code: "revoked", recoverable: false }))).toBe(false);
    const terminal = c.effects.filter((e) => e.kind === "terminal") as Array<{ kind: "terminal"; status: LiveV2Status; closed: boolean }>;
    expect(terminal).toEqual([{ kind: "terminal", status: { code: "revoked", recoverable: false }, closed: false }]);
    expect(c.ch.terminal).toBe(true);
    expect(c.sent).toEqual([]);
    c.ch.receive(frame(4, { kind: "closed", code: "revoked", recoverable: false }));
    expect(c.effects.filter((e) => e.kind === "terminal")).toHaveLength(1);
  });

  it("reports a recoverable error without ending the call, and stamps controls with the session binding", () => {
    const c = channel();
    expect(c.ch.receive(frame(1, { kind: "error", code: "overloaded", recoverable: true, retryAfterMs: 500 }))).toBe(true);
    expect(c.effects).toEqual([{ kind: "soft_error", status: expect.objectContaining({ code: "overloaded", recoverable: true }) }]);
    expect(c.ch.terminal).toBe(false);
    expect(c.ch.control("decide", { requestId: "req-1", approve: false })).toBe(true);
    expect(c.ch.control("interrupt", { outputGeneration: "g1" })).toBe(true);
    const ids = c.sent.map((f) => (f as unknown as { clientEventId: string }).clientEventId);
    expect(new Set(ids).size).toBe(2);
    expect(c.sent[0]).toMatchObject({ kind: "decide", sessionId: "s1", epoch: "e1", scopeRevision: 0, args: { requestId: "req-1", approve: false } });
    expect(c.ch.control("typed_input", { text: "가".repeat(12_000) })).toBe(false);
  });
});


describe("Live v2 review regressions", () => {
  it("refuses frames the host's decoder would refuse: unknown fields, counters over u32, textless appends, user interrupts, UTF-8 size", () => {
    expect(decodeLiveV2ServerFrame(frame(1, caption(1, "append", "ok"), { extra: 1 }))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, caption(1, "append", "ok", { confidence: 0.9 })))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(4_294_967_296, caption(1, "append", "ok")))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, caption(4_294_967_296, "append", "ok")))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, caption(1, "append", undefined)))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, caption(1, "replace", undefined)))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, caption(1, "final", undefined)))).not.toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, caption(1, "interrupt", undefined, { role: "user" })))).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, { kind: "snapshot", throughSeq: 1, activeSegments: [{ firstSeq: 1, caption: { ...caption(1, "final", undefined), kind: undefined } }], recentFinals: [], generations: [], jobs: [], notices: [] }))).toBeNull();
    // 30 summaries of 3,000 Hangul syllables: under 256 Ki UTF-16 units, over 256 KiB of UTF-8.
    const job = (id: number) => ({ jobId: "j" + id, revision: 1, state: "running", targetRef: "thread:a", title: "t", summary: "가".repeat(3_000), links: [], actions: [] });
    const big = frame(1, { kind: "snapshot", throughSeq: 1, activeSegments: [], recentFinals: [], generations: [], jobs: Array.from({ length: 30 }, (_, i) => job(i)), notices: [] });
    expect(big.length).toBeLessThan(LIVE_V2_SERVER_MAX_BYTES);
    expect(new TextEncoder().encode(big).length).toBeGreaterThan(LIVE_V2_SERVER_MAX_BYTES);
    expect(decodeLiveV2ServerFrame(big)).toBeNull();
  });

  it("never picks Gemini by itself; the explicit Gemini preference maps only to Gemini", () => {
    const caps = parseLiveV2Capabilities({ ...descriptor, transports: ["gemini_pcm", "local_stt"] });
    expect(pickLiveV2Transport("auto", caps)).toBe("local_stt");
    expect(pickLiveV2Transport("auto", parseLiveV2Capabilities({ ...descriptor, transports: ["gemini_pcm"] }))).toBeNull();
    expect(pickLiveV2Transport("gemini_live", caps)).toBe("gemini_pcm");
    expect(pickLiveV2Transport("gemini_live", parseLiveV2Capabilities({ ...descriptor, transports: ["local_stt"] }))).toBeNull();
  });

  function channelWith(effects: LiveV2Effect[]) {
    let timeline: LiveTimeline = createLiveTimeline({ sessionId: "s1", epoch: "e1", scopeRevision: 0 });
    const sent: string[] = [];
    const ch = new LiveV2Channel(
      { sessionId: "s1", epoch: "e1", scopeRevision: 0 },
      { send: (text) => (sent.push(text), true), dispatch: (event) => (timeline = reduceLiveTimeline(timeline, event)), getTimeline: () => timeline, now: () => 0, onEffect: (effect) => effects.push(effect) },
    );
    return { ch, sent };
  }

  it("treats a revocation as terminal even when the frame calls it recoverable", () => {
    const effects: LiveV2Effect[] = [];
    const { ch } = channelWith(effects);
    ch.receive(frame(1, { kind: "error", code: "revoked", recoverable: true, retryAfterMs: 2_000 }));
    expect(ch.terminal).toBe(true);
    expect(effects).toEqual([{ kind: "terminal", status: { code: "revoked", recoverable: true, retryAfterMs: 2_000 }, closed: false }]);
  });

  it("does not cut the playout for an interrupt the transcript refused", () => {
    const effects: LiveV2Effect[] = [];
    const { ch } = channelWith(effects);
    ch.receive(frame(1, caption(5, "append", "first reply ")));
    // An obsolete interrupt for that segment: the sequence advances, the transcript does not change.
    expect(ch.receive(frame(2, caption(3, "interrupt", undefined)))).toBe(true);
    expect(effects.filter((effect) => effect.kind === "cut")).toEqual([]);
    expect(ch.receive(frame(3, caption(6, "interrupt", undefined)))).toBe(true);
    expect(effects.filter((effect) => effect.kind === "cut")).toEqual([{ kind: "cut", generation: "g1" }]);
  });

  it("keeps the reply that is playing when an older generation is cut, and cuts it from a snapshot that carries no phase", () => {
    livePlayout.reset({ clearSpeakerMute: true });
    const audio = { volume: 1 } as HTMLAudioElement;
    const patches: Array<Record<string, unknown>> = [];
    const deps = { patch: (patch: Record<string, unknown>) => patches.push(patch), audio: () => audio, pcm: () => null, channel: () => null, generation: { current: "g2" }, onIdle: () => {}, onTerminal: () => {} };
    applyLiveV2Effect({ kind: "playing", generation: "g2" }, deps);
    applyLiveV2Effect({ kind: "cut", generation: "g1" }, deps);
    expect(audio.volume).toBe(1);
    expect(livePlayout.state).toBe("normal");
    applyLiveV2Effect({ kind: "snapshot", cuts: ["g2"], phase: undefined }, deps);
    expect(audio.volume).toBe(0);
    expect(livePlayout.state).toBe("cut");
    livePlayout.reset({ clearSpeakerMute: true });
  });

  it("keeps provider events that arrive before the host socket, in order, and says when one is lost", () => {
    const effects: LiveV2Effect[] = [];
    const queue = new LiveV2ProviderQueue();
    expect(queue.send(null, { type: "speech_start", itemId: "u1" })).toBe(true);
    expect(queue.send(null, { type: "tool_proposal", callId: "c1", targetRef: "thread:a", goal: "Run the tests" })).toBe(true);
    const { ch, sent } = channelWith(effects);
    queue.flush(ch);
    expect(sent.map((raw) => (JSON.parse(raw) as { args: { type: string } }).args.type)).toEqual(["speech_start", "tool_proposal"]);
    // After the flush, events go straight out.
    expect(queue.send(ch, { type: "speech_end", itemId: "u1" })).toBe(true);
    expect(sent).toHaveLength(3);
    const full = new LiveV2ProviderQueue();
    for (let i = 0; i < 64; i += 1) expect(full.send(null, { type: "speech_start", itemId: "u" + i })).toBe(true);
    expect(full.send(null, { type: "speech_start", itemId: "overflow" })).toBe(false);
  });
});

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const flushPromises = async () => {
  for (let i = 0; i < 20; i += 1) await Promise.resolve();
};
const capabilitiesWith = (transport: string) => ({
  consumerOauthProxyingAllowed: false,
  modes: ["thread_live", "bot_live"],
  transports: [{ transport, available: true, authPolicy: "local_only", byokProviders: [], voices: ["marin"] }],
  activeSessionCount: 0,
  maxConcurrentSessions: 4,
});
const startedResponse = (sessionId: string, transport: string) => ({
  sessionId,
  mode: "thread_live",
  transport,
  state: "listening",
  turnId: 1,
  voices: ["marin"],
  authPolicy: "local_only",
  consumerOauthProxyingAllowed: false,
});

describe("live voice start negotiation (v2 host, v1 host, no usable host)", () => {
  beforeEach(() => {
    localStorage.clear();
    resetLiveVoiceCapabilitiesForTest();
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
    FakeSocket.instances = [];
    vi.stubGlobal("WebSocket", FakeSocket);
  });
  afterEach(async () => {
    await stopLiveVoiceSession();
    vi.unstubAllGlobals();
    delete (window as { goat2Host?: unknown }).goat2Host;
    localStorage.clear();
  });

  const liveV2 = { transports: ["local_stt"], providers: ["local"], canType: true, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: [] };
  const started = { sessionId: "v2-1", epoch: "e1", scopeRevision: 0, acceptedFeatures: { canType: true, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: [] }, media: { kind: "local_stt", format: "pcm16", sampleRateHz: 16000 }, expiresAt: 1 };
  const hostFrame = (seq: number, payload: object, extra: object = {}) => ({ v: 2, sessionId: "v2-1", epoch: "e1", seq, scopeRevision: 0, payload, ...extra });

  it("negotiates v2 from the liveV2 descriptor, binds the transcript to the session and sends typed input as a control", async () => {
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    const fetchMock = vi.fn(async (url: string, _init?: RequestInit) => {
      if (url.endsWith("/api/speech/live/capabilities")) return json({ ...capabilitiesWith("composable_pipeline"), liveV2 });
      if (url.endsWith("/api/speech/live/v2/sessions")) return json(started, 201);
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", fetchMock);
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    const posts = fetchMock.mock.calls.map(([url, init]) => ({ url: String(url), body: init?.body }));
    expect(posts.some((post) => post.url.endsWith("/api/speech/live/sessions"))).toBe(false);
    const startBody = JSON.parse(String(posts.find((post) => post.url.endsWith("/api/speech/live/v2/sessions"))?.body)) as Record<string, unknown>;
    expect(startBody).toMatchObject({ targetRef: "thread:thr-1", media: { kind: "local_stt", format: "pcm16", sampleRateHz: 16000 } });
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, sessionId: "v2-1", canType: true, state: "listening" });
    const socket = FakeSocket.instances[0]!;
    expect(socket.url).toContain("/ws/speech/live/v2/v2-1");

    // A frame of another epoch is refused from the first one; ours is accepted in sequence.
    socket.emit(hostFrame(1, { kind: "caption", turnId: "t1", role: "user", segmentId: "s1", utteranceId: "u1", rev: 1, op: "final", text: "stale" }, { epoch: "e0" }));
    socket.emit(hostFrame(1, { kind: "caption", turnId: "t1", role: "user", segmentId: "s1", utteranceId: "u1", rev: 1, op: "final", text: "배포 상태 알려줘" }));
    socket.emit(hostFrame(2, { kind: "phase", turnId: "t1", outputGeneration: "g1", input: "listening", output: "playing" }));
    expect(getLiveTimelineItems().map((item) => (item.kind === "utterance" ? item.text : item.kind))).toEqual(["배포 상태 알려줘"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "speaking", phase: { input: "listening", output: "playing" } });

    expect(sendLiveVoiceTypedInput("테스트도 돌려줘")).toBe(true);
    const control = socket.controls().at(-1) as unknown as { kind: string; sessionId: string; epoch: string; args: { text: string }; clientEventId: string };
    expect(control).toMatchObject({ kind: "typed_input", sessionId: "v2-1", epoch: "e1", args: { text: "테스트도 돌려줘" } });
    expect(control.clientEventId.length).toBeGreaterThan(0);

    // A host job that needs confirmation cannot be approved here (no exact payload on the wire); it can be declined.
    socket.emit(hostFrame(3, { kind: "work", jobId: "job-1", revision: 1, state: "needs_confirmation", targetRef: "thread:thr-1", title: "Send to release checklist", summary: "Post the test results", links: [], requestId: "req-1", actions: ["approve", "decline"] }));
    await approveLiveVoiceActivity("job-1", 1);
    expect(socket.controls().some((c) => (c as unknown as { kind: string }).kind === "decide")).toBe(false);
    declineLiveVoiceActivity("job-1", 7);
    expect(socket.controls().some((c) => (c as unknown as { kind: string }).kind === "decide")).toBe(false);
    declineLiveVoiceActivity("job-1", 1);
    expect(socket.controls().at(-1)).toMatchObject({ kind: "decide", args: { requestId: "req-1", approve: false } });

    // A terminal error ends the call with its cause, and the socket closing afterwards starts no reconnect.
    socket.emit(hostFrame(9, { kind: "error", code: "revoked", recoverable: false }));
    socket.onclose?.();
    await flushPromises();
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "revoked" });
    expect(fetchMock.mock.calls.filter(([url]) => String(url).endsWith("/api/speech/live/v2/sessions"))).toHaveLength(1);
  });

  it("stays on v1 when the host advertises no usable v2 descriptor, and shows a v2 refusal as an error without falling back", async () => {
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    const v1Only = vi.fn(async (url: string) => {
      if (url.endsWith("/api/speech/live/capabilities")) return json({ ...capabilitiesWith("composable_pipeline"), liveV2: { transports: ["local_stt"] } });
      if (url.endsWith("/api/speech/live/sessions")) return json(startedResponse("v1-1", "composable_pipeline"), 201);
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", v1Only);
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 1, sessionId: "v1-1" });
    expect(v1Only.mock.calls.some(([url]) => String(url).includes("/v2/"))).toBe(false);
    await stopLiveVoiceSession();

    resetLiveVoiceCapabilitiesForTest();
    const refused = vi.fn(async (url: string) => {
      if (url.endsWith("/api/speech/live/capabilities")) return json({ ...capabilitiesWith("composable_pipeline"), liveV2 });
      if (url.endsWith("/api/speech/live/v2/sessions")) return json({ message: "Live v2 is paused on this host" }, 503);
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", refused);
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "overloaded", error: "Live v2 is paused on this host" });
    expect(refused.mock.calls.some(([url]) => String(url).endsWith("/api/speech/live/sessions"))).toBe(false);
  });

  it("shows setup needed when the host has no usable connection", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        if (url.endsWith("/api/speech/live/capabilities")) {
          return json({ ...capabilitiesWith("composable_pipeline"), transports: [{ transport: "composable_pipeline", available: false, authPolicy: "local_only", byokProviders: [], voices: [] }] });
        }
        return json({ ok: true });
      }),
    );
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "setup_needed" });
    expect(FakeSocket.instances).toHaveLength(0);
  });

  it("restarts on the opened thread when a follow cannot reach the host, honours retry-after, and refuses Gemini on a host without it", async () => {
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    const starts: string[] = [];
    let holdFirst: Promise<void> | null = new Promise<void>(() => {});
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      if (url.endsWith("/api/speech/live/capabilities")) return json({ ...capabilitiesWith("composable_pipeline"), liveV2 });
      if (url.endsWith("/api/speech/live/v2/sessions")) {
        starts.push((JSON.parse(String(init?.body)) as { targetRef: string }).targetRef);
        if (holdFirst) await holdFirst;
        return json(started, 201);
      }
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", fetchMock);
    void startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    await flushPromises();
    expect(starts).toEqual(["thread:thr-1"]);
    // The person opens another thread while the first start is still on its way: the host was never told about
    // thr-2, so the session restarts on it instead of showing a target the host is not bound to.
    holdFirst = null;
    expect(followLiveVoiceThread("thr-2", "Thread two")).toBe(true);
    await flushPromises();
    await flushPromises();
    expect(starts).toEqual(["thread:thr-1", "thread:thr-2"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ activeThreadId: "thr-2", targetMode: "follow", state: "listening" });

    // The host asks to wait before another attempt: the manual retry stays off until then.
    const socket = FakeSocket.instances.at(-1)!;
    socket.emit(hostFrame(1, { kind: "error", code: "overloaded", recoverable: false, retryAfterMs: 60_000 }));
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "overloaded" });
    expect(getLiveVoiceSnapshot().retryAtMs).not.toBeNull();
    await restartLiveVoiceCall();
    expect(starts).toHaveLength(2);
    await stopLiveVoiceSession();

    resetLiveVoiceCapabilitiesForTest();
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "gemini_live" });
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "transport_unavailable" });
    expect(starts).toHaveLength(2);
  });
});

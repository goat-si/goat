// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveV2ClientFrame, LiveV2Status } from "@goat2/contracts-rs";
import { createLiveTimeline, reduceLiveTimeline, type LiveTimeline } from "@goat2/client/live-transcript";
import { fetchLiveVoiceCapabilities, getLiveVoiceCapabilitiesSnapshot, liveV2DescriptorOf, resetLiveVoiceCapabilitiesForTest } from "./liveVoiceCapabilities.ts";
import { DEFAULT_LIVE_VOICE_PREFERENCES, LIVE_V2_SWITCH_STORAGE_KEY, writeLiveVoicePreferences } from "./liveVoicePreferences.ts";
import { livePlayout } from "./liveVoicePlayback.ts";
import { approveLiveVoiceActivity, declineLiveVoiceActivity, followLiveVoiceThread, getLiveVoiceSnapshot, restartLiveVoiceCall, sendLiveVoiceTypedInput, startLiveVoiceSession, stopLiveVoiceSession, switchLiveVoiceTarget } from "./liveVoiceSession.ts";
import { getLiveTimelineItems } from "./liveVoiceTimeline.ts";
import { FakeSocket } from "./voiceTestFakes.ts";
import { applyLiveV2Effect, decodeLiveV2ServerFrame, encodeLiveV2ClientFrame, LIVE_V2_SERVER_MAX_BYTES, LiveV2Channel, liveV2TargetRef, parseLiveV2Capabilities, parseLiveV2Started, pickLiveV2Transport, type LiveV2Effect } from "./liveVoiceV2.ts";
import { LiveV2ProviderQueue } from "./liveVoiceV2ProviderQueue.ts";

const descriptor = { transports: ["openai_webrtc", "gemini_pcm", "local_stt"], providers: ["openai", "gemini", "local"], canType: true, canSaveSummary: false, workScopes: ["thread", "bot"], playbackFeedback: true, observations: ["thread"] };
const baseStarted = { sessionId: "s1", epoch: "e1", scopeRevision: 1, acceptedFeatures: { canType: true, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: [] }, media: { kind: "local_stt", format: "pcm16", sampleRateHz: 16_000 }, expiresAt: 10 };
const frame = (seq: number, payload: object, extra: object = {}) => JSON.stringify({ v: 2, sessionId: "s1", epoch: "e1", seq, scopeRevision: 1, payload, ...extra });
const caption = (rev: number, op: string, text: string | undefined, extra: object = {}) => ({ kind: "caption", turnId: "t1", role: "assistant", segmentId: "seg1", utteranceId: "u1", outputGeneration: "g1", rev, op, ...(text === undefined ? {} : { text }), ...extra });
const snapPayload = (throughSeq: number, extra: object = {}) => ({ kind: "snapshot", throughSeq, activeSegments: [], recentFinals: [], generations: [], jobs: [], notices: [], ...extra });
const phasePayload = (output: string, extra: object = {}) => ({ kind: "phase", turnId: "t1", input: "listening", output, ...extra });
const untagged = (payload: Record<string, unknown>) => Object.fromEntries(Object.entries(payload).filter(([key]) => key !== "kind"));
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const flushPromises = async (rounds = 1) => { for (let i = 0; i < 20 * rounds; i += 1) await Promise.resolve(); };
const capabilitiesWith = (transport: string) => ({ consumerOauthProxyingAllowed: false, modes: ["thread_live", "bot_live"], transports: [{ transport, available: true, authPolicy: "local_only", byokProviders: [], voices: ["marin"] }], activeSessionCount: 0, maxConcurrentSessions: 4 });
const startedResponse = (sessionId: string, transport: string) => ({ sessionId, mode: "thread_live", transport, state: "listening", turnId: 1, voices: ["marin"], authPolicy: "local_only", consumerOauthProxyingAllowed: false });
const setTransport = (liveTransport: (typeof DEFAULT_LIVE_VOICE_PREFERENCES)["liveTransport"]) => writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport });
const startThread = (threadId = "thr-1") => startLiveVoiceSession({ scopeKey: threadId, mode: "thread_live", threadId });

function makeChannel(opts: { workScopes?: string[]; playbackFeedback?: boolean; targetRef?: string; withBinding?: boolean } = {}) {
  let timeline: LiveTimeline = createLiveTimeline({ sessionId: "s1", epoch: "e1", scopeRevision: 1 });
  let now = 0;
  const sentRaw: string[] = [];
  const effects: LiveV2Effect[] = [];
  const ch = new LiveV2Channel(
    {
      sessionId: "s1", epoch: "e1", scopeRevision: 1,
      ...(opts.withBinding ? { targetRef: opts.targetRef ?? "thread:a", acceptedFeatures: { canType: false, canSaveSummary: false, workScopes: (opts.workScopes ?? ["thread"]) as never, playbackFeedback: opts.playbackFeedback ?? false, observations: ["thread"] } } : {}),
    },
    { send: (text) => (sentRaw.push(text), true), dispatch: (event) => (timeline = reduceLiveTimeline(timeline, event)), getTimeline: () => timeline, now: () => now, onEffect: (effect) => effects.push(effect) },
  );
  const sent = () => sentRaw.map((raw) => JSON.parse(raw) as { kind: string; args: Record<string, unknown>; scopeRevision: number; clientEventId?: string });
  return { ch, sentRaw, sent, effects, timeline: () => timeline, advance: (ms: number) => (now += ms) };
}

const makeEffectDeps = (overrides: Partial<Parameters<typeof applyLiveV2Effect>[1]> = {}): Parameters<typeof applyLiveV2Effect>[1] => ({
  patch: () => {}, audio: () => null, pcm: () => null, channel: () => null, generation: { current: "g2" }, onIdle: () => {}, onTerminal: () => {}, onScopeRefused: () => {}, ...overrides,
});

describe("Live v2 negotiation", () => {
  it("accepts a well-formed descriptor and treats anything else as a v1-only host", () => {
    expect(parseLiveV2Capabilities(descriptor)).toEqual(descriptor);
    for (const bad of [undefined, { ...descriptor, transports: ["carrier_pigeon"] }, { ...descriptor, canType: "yes" }, { transports: ["local_stt"] }, { ...descriptor, canFly: true }]) {
      expect(parseLiveV2Capabilities(bad)).toBeNull();
    }
  });

  it("refuses a start answer for another transport", () => {
    expect(parseLiveV2Started(baseStarted, "local_stt")?.sessionId).toBe("s1");
    expect(parseLiveV2Started(baseStarted, "gemini_pcm")).toBeNull();
    expect(parseLiveV2Started({ ...baseStarted, epoch: "" }, "local_stt")).toBeNull();
    expect(parseLiveV2Started({ ...baseStarted, media: { kind: "codex_webrtc" } }, "codex_webrtc")).toBeNull();
  });

  it("accepts the expiry the host really sends (a time in milliseconds) and refuses what its decoder would refuse", () => {
    const started = { ...baseStarted, expiresAt: 1_800_000_000_000 };
    expect(parseLiveV2Started(started, "local_stt")?.expiresAt).toBe(1_800_000_000_000);
    expect(parseLiveV2Started({ ...started, expiresAt: Number.MAX_SAFE_INTEGER }, "local_stt")).not.toBeNull();
    for (const bad of [
      { ...started, expiresAt: 9_007_199_254_740_992 }, { ...started, expiresAt: -1 }, { ...started, expiresAt: 1.5 },
      { ...started, scopeRevision: 4_294_967_296 }, { ...started, region: "eu" },
      { ...started, media: { ...started.media, codec: "opus" } },
      { ...started, acceptedFeatures: { ...started.acceptedFeatures, canDance: true } },
    ]) expect(parseLiveV2Started(bad, "local_stt")).toBeNull();
  });
});

describe("Live v2 frame codec", () => {
  it("decodes every payload kind and refuses malformed frames down to the payload", () => {
    const work = { kind: "work", jobId: "j1", revision: 1, state: "running", targetRef: "thread:a", title: "Run tests", links: [{ kind: "thread", targetRef: "thread:a", label: "Tests" }], actions: ["cancel"] };
    for (const [payload, kind] of [
      [caption(1, "append", "안녕"), "caption"],
      [phasePayload("idle", { input: "speech" }), "phase"],
      [{ kind: "closed", code: "user_end", recoverable: false }, "closed"],
      [work, "work"],
      [snapPayload(4, { recentFinals: [{ firstSeq: 1, caption: untagged(caption(1, "final", "ok")) }], jobs: [untagged(work)] }), "snapshot"],
    ] as const) expect(decodeLiveV2ServerFrame(frame(1, payload))?.payload.kind).toBe(kind);

    for (const bad of [
      "{", frame(1, caption(1, "append", "x"), { v: 1 }), frame(-1, caption(1, "append", "x")), frame(1.5, caption(1, "append", "x")),
      frame(1, caption(1, "append", "x", { role: "system" })), frame(1, caption(1, "shout", "x")),
      frame(1, { ...work, actions: ["approve", "self_destruct"] }), frame(1, { ...work, title: "" }),
      frame(1, snapPayload(1, { activeSegments: [{ firstSeq: 1, caption: { kind: "caption" } }] })),
      frame(1, { kind: "error", code: "made_up", recoverable: true }), frame(1, { kind: "telemetry" }),
      frame(1, caption(1, "append", "x".repeat(LIVE_V2_SERVER_MAX_BYTES))),
    ]) expect(decodeLiveV2ServerFrame(bad)).toBeNull();
  });

  it("refuses to send a control over the host's 32 KiB limit", () => {
    const control = (text: string): LiveV2ClientFrame => ({ kind: "typed_input", sessionId: "s1", epoch: "e1", scopeRevision: 1, clientEventId: "c1", args: { text } });
    expect(encodeLiveV2ClientFrame(control("짧은 글"))).toContain("typed_input");
    expect(encodeLiveV2ClientFrame(control("가".repeat(12_000)))).toBeNull();
  });
});

describe("Live v2 channel", () => {
  const texts = (timeline: LiveTimeline) => timeline.items.filter((item) => item.kind === "utterance").map((item) => [item.text, item.state]);

  it("applies effects only for frames the reducer accepted", () => {
    const c = makeChannel();
    expect(c.ch.receive(frame(1, caption(1, "append", "지금 세 개가 ")))).toBe(true);
    expect(c.ch.receive(frame(2, phasePayload("playing", { outputGeneration: "g1" })))).toBe(true);
    expect(c.effects.map((e) => e.kind)).toEqual(["phase", "playing"]);
    expect(c.ch.receive(frame(2, phasePayload("cut", { outputGeneration: "g1" })))).toBe(false);
    expect(c.ch.receive(frame(3, phasePayload("cut"), { sessionId: "other" }))).toBe(false);
    expect(c.ch.receive(frame(3, phasePayload("cut"), { epoch: "e0" }))).toBe(false);
    expect(c.effects.map((e) => e.kind)).toEqual(["phase", "playing"]);
    expect(c.ch.receive(frame(3, phasePayload("cut", { outputGeneration: "g1", input: "speech" })))).toBe(true);
    expect(c.effects.slice(2)).toEqual([{ kind: "phase", phase: expect.objectContaining({ output: "cut" }) }, { kind: "cut", generation: "g1", current: false }]);
    expect(texts(c.timeline())).toEqual([["지금 세 개가", "interrupted"], ["", "interim"]]);
  });

  it("asks for a resync on a gap, does not stitch across it, and restores from the snapshot", () => {
    const c = makeChannel();
    c.ch.receive(frame(1, caption(1, "append", "one ")));
    expect(c.ch.receive(frame(3, caption(3, "append", "three ")))).toBe(false);
    expect(c.timeline().needsResync).toBe(true);
    expect(c.sent()).toEqual([expect.objectContaining({ kind: "resync", args: { afterSeq: 1 } })]);
    c.ch.receive(frame(4, caption(4, "append", "four ")));
    expect(c.sent()).toHaveLength(1);
    c.advance(3_000);
    c.ch.receive(frame(5, caption(5, "append", "five ")));
    expect(c.sent()).toHaveLength(2);
    expect(texts(c.timeline())).toEqual([["one", "streaming"]]);

    const snapshot = snapPayload(5, {
      activeSegments: [{ firstSeq: 1, caption: untagged(caption(5, "replace", "one two three four five ")) }],
      generations: [{ turnId: "t1", outputGeneration: "g1", cut: false }],
    });
    expect(c.ch.receive(frame(6, snapshot))).toBe(true);
    expect(c.effects.at(-1)).toMatchObject({ kind: "snapshot", cuts: [] });
    expect(c.timeline().needsResync).toBe(false);
    expect(texts(c.timeline())).toEqual([["one two three four five", "streaming"]]);
    expect(c.ch.receive(frame(5, caption(6, "append", "stale ")))).toBe(false);
    expect(c.ch.receive(frame(6, caption(6, "final", "one two three four five.")))).toBe(true);
    expect(texts(c.timeline())).toEqual([["one two three four five.", "final"]]);
  });

  it("latches a terminal error that arrives during a gap, once, and stops asking for resync", () => {
    const c = makeChannel();
    c.ch.receive(frame(1, caption(1, "append", "one ")));
    expect(c.ch.receive(frame(3, { kind: "error", code: "revoked", recoverable: false }))).toBe(false);
    const terminal = c.effects.filter((e) => e.kind === "terminal") as Array<{ kind: "terminal"; status: LiveV2Status; closed: boolean }>;
    expect(terminal).toEqual([{ kind: "terminal", status: { code: "revoked", recoverable: false }, closed: false }]);
    expect(c.ch.terminal).toBe(true);
    expect(c.sent()).toEqual([]);
    c.ch.receive(frame(4, { kind: "closed", code: "revoked", recoverable: false }));
    expect(c.effects.filter((e) => e.kind === "terminal")).toHaveLength(1);
  });

  it("reports a recoverable error without ending the call, and stamps controls with the session binding", () => {
    const c = makeChannel();
    expect(c.ch.receive(frame(1, { kind: "error", code: "overloaded", recoverable: true, retryAfterMs: 500 }))).toBe(true);
    expect(c.effects).toEqual([{ kind: "soft_error", status: expect.objectContaining({ code: "overloaded", recoverable: true }) }]);
    expect(c.ch.terminal).toBe(false);
    expect(c.ch.control("decide", { requestId: "req-1", approve: false })).toBe(true);
    expect(c.ch.control("interrupt", { outputGeneration: "g1" })).toBe(true);
    const sent = c.sent();
    expect(new Set(sent.map((f) => f.clientEventId)).size).toBe(2);
    expect(sent[0]).toMatchObject({ kind: "decide", sessionId: "s1", epoch: "e1", scopeRevision: 1, args: { requestId: "req-1", approve: false } });
    expect(c.ch.control("typed_input", { text: "가".repeat(12_000) })).toBe(false);
  });
});

describe("Live v2 review regressions", () => {
  afterEach(() => livePlayout.reset({ clearSpeakerMute: true }));

  it("refuses frames the host's decoder would refuse: unknown fields, counters over u32, textless appends, user interrupts, UTF-8 size", () => {
    for (const bad of [
      frame(1, caption(1, "append", "ok"), { extra: 1 }),
      frame(1, caption(1, "append", "ok", { confidence: 0.9 })),
      frame(4_294_967_296, caption(1, "append", "ok")),
      frame(1, caption(4_294_967_296, "append", "ok")),
      frame(1, caption(1, "append", undefined)),
      frame(1, caption(1, "replace", undefined)),
      frame(1, caption(1, "interrupt", undefined, { role: "user" })),
      frame(1, snapPayload(1, { activeSegments: [{ firstSeq: 1, caption: { ...caption(1, "final", undefined), kind: undefined } }] })),
    ]) expect(decodeLiveV2ServerFrame(bad)).toBeNull();
    expect(decodeLiveV2ServerFrame(frame(1, caption(1, "final", undefined)))).not.toBeNull();
    const job = (id: number) => ({ jobId: "j" + id, revision: 1, state: "running", targetRef: "thread:a", title: "t", summary: "가".repeat(3_000), links: [], actions: [] });
    const big = frame(1, snapPayload(1, { jobs: Array.from({ length: 30 }, (_, i) => job(i)) }));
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

  it("keeps the call when the host refuses one control, as the landed host does, and reports heard audio only where it was accepted", () => {
    const c = makeChannel({ withBinding: true });
    c.ch.receive(frame(1, { kind: "error", code: "not_allowed", recoverable: true }));
    c.ch.receive(frame(2, { kind: "error", code: "scope_changed", recoverable: true }));
    c.ch.receive(frame(3, { kind: "error", code: "invalid_frame", recoverable: true }));
    expect(c.ch.terminal).toBe(false);
    expect(c.effects.map((e) => e.kind)).toEqual(["soft_error", "soft_error", "soft_error"]);

    const patches: Array<Record<string, unknown>> = [];
    const pcm = { cut: vi.fn(), heardMs: () => 120, enqueue: vi.fn(), setGain: vi.fn(), close: vi.fn() };
    const noFeedback = makeChannel({ withBinding: true, workScopes: [], playbackFeedback: false });
    const withFeedback = makeChannel({ withBinding: true, workScopes: [], playbackFeedback: true });
    let active = noFeedback.ch;
    const deps = makeEffectDeps({ patch: (p) => patches.push(p), pcm: () => pcm as never, channel: () => active, generation: { current: "g1" } });
    for (const effect of c.effects) applyLiveV2Effect(effect, deps);
    expect(patches).toEqual([{ noticeCause: "not_allowed" }, { noticeCause: "scope_changed" }]);

    applyLiveV2Effect({ kind: "cut", generation: "g1", current: false }, deps);
    expect(noFeedback.sentRaw).toEqual([]);
    active = withFeedback.ch;
    applyLiveV2Effect({ kind: "cut", generation: "g1", current: false }, deps);
    expect(withFeedback.sent()).toEqual([expect.objectContaining({ kind: "playback", args: { outputGeneration: "g1", heardMs: 120 } })]);

    const refused = makeChannel({ withBinding: true });
    refused.ch.receive(frame(1, { kind: "error", code: "not_allowed", recoverable: false }));
    expect(refused.ch.terminal).toBe(true);
    const closed = makeChannel({ withBinding: true });
    closed.ch.receive(frame(1, { kind: "closed", code: "scope_changed", recoverable: false }));
    expect(closed.ch.terminal).toBe(true);
    expect([...refused.effects, ...closed.effects].map((e) => e.kind)).toEqual(["terminal", "terminal"]);
  });

  it("treats a revocation as terminal even when the frame calls it recoverable", () => {
    const c = makeChannel({ withBinding: true });
    c.ch.receive(frame(1, { kind: "error", code: "revoked", recoverable: true, retryAfterMs: 2_000 }));
    expect(c.ch.terminal).toBe(true);
    expect(c.effects).toEqual([{ kind: "terminal", status: { code: "revoked", recoverable: true, retryAfterMs: 2_000 }, closed: false }]);
  });

  it("does not cut the playout for an interrupt the transcript refused", () => {
    const c = makeChannel({ withBinding: true });
    c.ch.receive(frame(1, caption(5, "append", "first reply ")));
    expect(c.ch.receive(frame(2, caption(3, "interrupt", undefined)))).toBe(true);
    expect(c.effects.filter((e) => e.kind === "cut")).toEqual([]);
    expect(c.ch.receive(frame(3, caption(6, "interrupt", undefined)))).toBe(true);
    expect(c.effects.filter((e) => e.kind === "cut")).toEqual([{ kind: "cut", generation: "g1", current: false }]);
  });

  it("an interrupt that names no generation silences the reply of the segment it names, never the newer reply that is playing", () => {
    const c = makeChannel({ withBinding: true });
    const audio = { volume: 1 } as HTMLAudioElement;
    const generation = { current: "g0" };
    const deps = makeEffectDeps({ audio: () => audio, generation });
    const play = () => { for (const effect of c.effects.splice(0)) applyLiveV2Effect(effect, deps); };

    c.ch.receive(frame(1, caption(1, "append", "first reply ")));
    c.ch.receive(frame(2, phasePayload("playing", { outputGeneration: "g1" })));
    c.ch.receive(frame(3, caption(1, "append", "second reply ", { segmentId: "seg2", utteranceId: "u2", turnId: "t2", outputGeneration: "g2" })));
    c.ch.receive(frame(4, phasePayload("playing", { turnId: "t2", outputGeneration: "g2" })));
    play();
    expect(generation.current).toBe("g2");

    expect(c.ch.receive(frame(5, caption(2, "interrupt", undefined, { outputGeneration: undefined, heardChars: 5 })))).toBe(true);
    expect(c.effects).toEqual([{ kind: "cut", generation: "g1", current: false }]);
    play();
    expect(audio.volume).toBe(1);
    expect(livePlayout.state).toBe("normal");

    expect(c.ch.receive(frame(6, caption(3, "interrupt", undefined, { outputGeneration: undefined, heardChars: 3 })))).toBe(true);
    expect(c.effects).toEqual([]);

    expect(c.ch.receive(frame(7, caption(2, "interrupt", undefined, { segmentId: "seg2", utteranceId: "u2", turnId: "t2", outputGeneration: undefined })))).toBe(true);
    expect(c.effects).toEqual([{ kind: "cut", generation: "g2", current: false }]);
    play();
    expect(audio.volume).toBe(0);
    expect(livePlayout.state).toBe("cut");
  });

  it("leaves the playout alone for a cut that names neither a generation nor the reply that is playing", () => {
    const audio = { volume: 1 } as HTMLAudioElement;
    const deps = makeEffectDeps({ audio: () => audio });
    applyLiveV2Effect({ kind: "playing", generation: "g2" }, deps);
    applyLiveV2Effect({ kind: "cut", generation: undefined, current: false }, deps);
    expect(audio.volume).toBe(1);
    applyLiveV2Effect({ kind: "cut", generation: undefined, current: true }, deps);
    expect(audio.volume).toBe(0);
  });

  it("keeps the reply that is playing when an older generation is cut, and cuts it from a snapshot that carries no phase", () => {
    const audio = { volume: 1 } as HTMLAudioElement;
    const deps = makeEffectDeps({ audio: () => audio });
    applyLiveV2Effect({ kind: "playing", generation: "g2" }, deps);
    applyLiveV2Effect({ kind: "cut", generation: "g1", current: false }, deps);
    expect(audio.volume).toBe(1);
    expect(livePlayout.state).toBe("normal");
    applyLiveV2Effect({ kind: "snapshot", cuts: ["g2"], phase: undefined, playing: undefined }, deps);
    expect(audio.volume).toBe(0);
    expect(livePlayout.state).toBe("cut");
  });

  it("keeps provider events that arrive before the host socket, in order, and says when one is lost", () => {
    const queue = new LiveV2ProviderQueue();
    expect(queue.send(null, { type: "speech_start", itemId: "u1" })).toBe(true);
    expect(queue.send(null, { type: "tool_proposal", callId: "c1", targetRef: "thread:a", goal: "Run the tests" })).toBe(true);
    const c = makeChannel({ withBinding: true });
    queue.flush(c.ch);
    expect(c.sent().map((f) => f.args.type)).toEqual(["speech_start", "tool_proposal"]);
    expect(queue.send(c.ch, { type: "speech_end", itemId: "u1" })).toBe(true);
    expect(c.sentRaw).toHaveLength(3);
    const full = new LiveV2ProviderQueue();
    for (let i = 0; i < 64; i += 1) expect(full.send(null, { type: "speech_start", itemId: "u" + i })).toBe(true);
    expect(full.send(null, { type: "speech_start", itemId: "overflow" })).toBe(false);
  });

  it("reports an event as delivered only when the host socket took it, and as lost when the session ends first", () => {
    const proposal = (callId: string) => ({ type: "tool_proposal" as const, callId, targetRef: "thread:a", goal: "Run the tests" });
    const queue = new LiveV2ProviderQueue();
    const settled: Array<[string, boolean]> = [];
    expect(queue.send(null, proposal("c1"), (delivered) => settled.push(["c1", delivered]))).toBe(true);
    expect(settled).toEqual([]);
    const c = makeChannel({ withBinding: true });
    queue.flush(c.ch);
    expect(settled).toEqual([["c1", true]]);
    expect(c.sentRaw).toHaveLength(1);
    expect(queue.send(c.ch, proposal("c2"), (delivered) => settled.push(["c2", delivered]))).toBe(true);
    expect(settled.at(-1)).toEqual(["c2", true]);

    const lost = new LiveV2ProviderQueue();
    lost.send(null, proposal("c3"), (delivered) => settled.push(["c3", delivered]));
    lost.clear();
    expect(settled.at(-1)).toEqual(["c3", false]);
    lost.flush(c.ch);
    lost.clear();
    expect(settled.filter(([id]) => id === "c3")).toHaveLength(1);

    const readOnly = makeChannel({ withBinding: true, workScopes: [] });
    const early = new LiveV2ProviderQueue();
    early.send(null, proposal("c4"), (delivered) => settled.push(["c4", delivered]));
    early.flush(readOnly.ch);
    expect(settled.at(-1)).toEqual(["c4", false]);
    expect(readOnly.sentRaw).toEqual([]);
  });

  it("refuses an event no socket can carry instead of letting it hold back the events behind it", () => {
    const types = (c: ReturnType<typeof makeChannel>) => c.sent().map((f) => `${f.args.type}:${f.args.itemId ?? ""}`);
    const huge = { type: "delta" as const, itemId: "big", role: "assistant" as const, delta: "가".repeat(12_000) };
    const open = makeChannel({ withBinding: true });
    const direct = new LiveV2ProviderQueue();
    const settled: boolean[] = [];
    expect(direct.send(open.ch, huge, (d) => settled.push(d))).toBe(false);
    expect(settled).toEqual([false]);
    expect(direct.send(open.ch, { type: "speech_start", itemId: "u1" })).toBe(true);
    expect(types(open)).toEqual(["speech_start:u1"]);

    const early = new LiveV2ProviderQueue();
    expect(early.send(null, huge, (d) => settled.push(d))).toBe(false);
    expect(settled).toEqual([false, false]);

    const envelope = (delta: string) => JSON.stringify({ kind: "provider_event", sessionId: "s", epoch: "e", scopeRevision: 1, clientEventId: "c", args: { type: "delta", itemId: "edge", role: "assistant", delta } }).length;
    const edge = { type: "delta" as const, itemId: "edge", role: "assistant" as const, delta: "x".repeat(32 * 1024 - envelope("")) };
    expect(encodeLiveV2ClientFrame({ kind: "provider_event", sessionId: "s", epoch: "e", scopeRevision: 1, clientEventId: "c", args: edge })).not.toBeNull();
    expect(early.send(null, { type: "speech_start", itemId: "a" })).toBe(true);
    expect(early.send(null, edge, (d) => settled.push(d))).toBe(true);
    expect(early.send(null, { type: "speech_end", itemId: "a" })).toBe(true);
    const late = makeChannel({ withBinding: true });
    early.flush(late.ch);
    expect(types(late)).toEqual(["speech_start:a", "speech_end:a"]);
    expect(settled).toEqual([false, false, false]);
    expect(early.send(late.ch, { type: "speech_start", itemId: "b" })).toBe(true);
    expect(types(late)).toEqual(["speech_start:a", "speech_end:a", "speech_start:b"]);
  });

  it("refuses a snapshot whose nested captions or jobs carry fields the host's decoder would refuse", () => {
    const work = { jobId: "j1", revision: 1, state: "running", targetRef: "thread:a", title: "Run tests", links: [], actions: ["cancel"] };
    const nested = untagged(caption(1, "final", "ok"));
    const snapshot = (parts: object) => frame(1, snapPayload(4, parts));
    expect(decodeLiveV2ServerFrame(snapshot({ recentFinals: [{ firstSeq: 1, caption: nested }], jobs: [work] }))).not.toBeNull();
    for (const bad of [
      { recentFinals: [{ firstSeq: 1, caption: caption(1, "final", "ok") }] },
      { activeSegments: [{ firstSeq: 1, caption: { ...nested, kind: "caption" } }] },
      { jobs: [{ ...work, kind: "work" }] },
      { recentFinals: [{ firstSeq: 1, caption: { ...nested, confidence: 0.9 } }] },
      { recentFinals: [{ firstSeq: 1, caption: nested, speaker: "a" }] },
      { jobs: [{ ...work, priority: 1 }] },
      { jobs: [{ ...work, links: [{ kind: "thread", targetRef: "thread:a", label: "Tests", href: "x" }] }] },
      { generations: [{ turnId: "t1", outputGeneration: "g1", cut: false, at: 1 }] },
      { notices: [{ noticeId: "n1", jobId: "j1", text: "done", level: "info" }] },
    ]) expect(decodeLiveV2ServerFrame(snapshot(bad))).toBeNull();
  });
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

  const liveV2 = { transports: ["local_stt"], providers: ["local"], canType: false, canSaveSummary: false, workScopes: [], playbackFeedback: false, observations: [] };
  const ownerFeatures = (canType: boolean) => ({ canType, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: ["thread"] });
  const started = { sessionId: "v2-1", epoch: "e1", scopeRevision: 1, acceptedFeatures: ownerFeatures(false), media: { kind: "local_stt", format: "pcm16", sampleRateHz: 16000 }, expiresAt: 1_800_000_000_000 };
  const geminiStarted = { ...started, acceptedFeatures: ownerFeatures(true), media: { kind: "gemini_pcm", format: "pcm16", sampleRateHz: 24_000 } };
  const hostFrame = (seq: number, payload: object, extra: object = {}) => ({ v: 2, sessionId: "v2-1", epoch: "e1", seq, scopeRevision: 1, payload, ...extra });
  const workConfirm = (extra: object = {}) => ({ kind: "work", jobId: "job-1", revision: 1, state: "needs_confirmation", targetRef: "thread:thr-1", title: "Send to release checklist", links: [], requestId: "req-1", actions: ["approve", "decline"], ...extra });

  function stubV2Fetch(handlers: { v2Caps?: () => Response | Promise<Response>; v1Caps?: () => Response | Promise<Response>; v2Sessions?: (init?: RequestInit) => Response | Promise<Response>; v1Sessions?: (init?: RequestInit) => Response | Promise<Response>; ticket?: () => Response | Promise<Response> } = {}) {
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      if (url.endsWith("/api/speech/live/v2/capabilities")) return handlers.v2Caps ? handlers.v2Caps() : json(liveV2);
      if (url.endsWith("/api/speech/live/capabilities")) return handlers.v1Caps ? handlers.v1Caps() : json(capabilitiesWith("composable_pipeline"));
      if (url.endsWith("/api/speech/live/v2/sessions")) return handlers.v2Sessions ? handlers.v2Sessions(init) : json(started, 201);
      if (url.endsWith("/api/speech/live/sessions")) return handlers.v1Sessions ? handlers.v1Sessions(init) : json(startedResponse("v1-1", "composable_pipeline"), 201);
      if (url.endsWith("/auth/ws-ticket")) return handlers.ticket ? handlers.ticket() : json({ ticket: "t" });
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", fetchMock);
    return fetchMock;
  }

  it("negotiates v2 from the host's v2 capabilities route, binds the transcript to the session and sends typed input as a control", async () => {
    setTransport("gemini_live");
    const fetchMock = stubV2Fetch({
      v2Caps: () => json({ ...liveV2, transports: ["gemini_pcm", "local_stt"], providers: ["gemini", "local"] }),
      v2Sessions: () => json(geminiStarted, 201),
    });
    await startThread();
    const posts = fetchMock.mock.calls.map(([url, init]) => ({ url: String(url), body: init?.body }));
    expect(posts.some((post) => post.url.endsWith("/api/speech/live/sessions"))).toBe(false);
    expect(JSON.parse(String(posts.find((post) => post.url.endsWith("/api/speech/live/v2/sessions"))?.body))).toMatchObject({ targetRef: "thread:thr-1", media: { kind: "gemini_pcm", format: "pcm16", sampleRateHz: 16000 } });
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, sessionId: "v2-1", canType: true, state: "listening" });
    const socket = FakeSocket.instances[0]!;
    expect(socket.url).toContain("/ws/speech/live/v2/v2-1");

    socket.emit(hostFrame(1, { kind: "caption", turnId: "t1", role: "user", segmentId: "s1", utteranceId: "u1", rev: 1, op: "final", text: "stale" }, { epoch: "e0" }));
    socket.emit(hostFrame(1, { kind: "caption", turnId: "t1", role: "user", segmentId: "s1", utteranceId: "u1", rev: 1, op: "final", text: "배포 상태 알려줘" }));
    socket.emit(hostFrame(2, phasePayload("playing", { outputGeneration: "g1" })));
    expect(getLiveTimelineItems().map((item) => (item.kind === "utterance" ? item.text : item.kind))).toEqual(["배포 상태 알려줘"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "speaking", phase: { input: "listening", output: "playing" } });

    expect(sendLiveVoiceTypedInput("테스트도 돌려줘")).toBe(true);
    const control = socket.controls().at(-1) as unknown as { kind: string; sessionId: string; epoch: string; args: { text: string }; clientEventId: string };
    expect(control).toMatchObject({ kind: "typed_input", sessionId: "v2-1", epoch: "e1", args: { text: "테스트도 돌려줘" } });
    expect(control.clientEventId.length).toBeGreaterThan(0);

    socket.emit(hostFrame(3, workConfirm({ summary: "Post the test results" })));
    await approveLiveVoiceActivity("job-1", 1);
    expect(socket.controls().some((c) => (c as unknown as { kind: string }).kind === "decide")).toBe(false);
    declineLiveVoiceActivity("job-1", 7);
    expect(socket.controls().some((c) => (c as unknown as { kind: string }).kind === "decide")).toBe(false);
    declineLiveVoiceActivity("job-1", 1);
    expect(socket.controls().at(-1)).toMatchObject({ kind: "decide", args: { requestId: "req-1", approve: false } });

    socket.emit(hostFrame(9, { kind: "error", code: "revoked", recoverable: false }));
    socket.onclose?.();
    await flushPromises();
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "revoked" });
    expect(fetchMock.mock.calls.filter(([url]) => String(url).endsWith("/api/speech/live/v2/sessions"))).toHaveLength(1);
    expect(fetchMock.mock.calls.map(([url]) => String(url)).filter((url) => url.includes("/v2/sessions/"))).toEqual([expect.stringMatching(/\/v2-1\/stop$/)]);
  });

  it("goes back to the v1 wire as soon as the kill switch is set, whatever was loaded before", async () => {
    setTransport("composable_pipeline");
    const starts: string[] = [];
    stubV2Fetch({
      v2Sessions: () => (starts.push("v2"), json(started, 201)),
      v1Sessions: () => (starts.push("v1"), json(startedResponse("v1-1", "composable_pipeline"), 201)),
    });
    await startThread();
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, canType: false });
    const v2Socket = FakeSocket.instances.at(-1)!;
    v2Socket.emit(hostFrame(1, workConfirm()));

    localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "0");
    const sentBefore = v2Socket.sent.length;
    declineLiveVoiceActivity("job-1", 1);
    expect(v2Socket.sent).toHaveLength(sentBefore);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "transport_unavailable" });
    v2Socket.emit(hostFrame(2, { kind: "caption", turnId: "t1", role: "user", segmentId: "s1", utteranceId: "u1", rev: 1, op: "final", text: "late" }));
    expect(getLiveTimelineItems().some((item) => item.kind === "utterance")).toBe(false);

    await startThread();
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 1, sessionId: "v1-1", v2Transport: null });
    expect(starts).toEqual(["v2", "v1"]);
    expect(liveV2DescriptorOf(getLiveVoiceCapabilitiesSnapshot())).toBeNull();
    localStorage.removeItem(LIVE_V2_SWITCH_STORAGE_KEY);
    expect(liveV2DescriptorOf(getLiveVoiceCapabilitiesSnapshot())).toEqual(liveV2);
  });

  it("posts no v2 start when the kill switch is set while the call is still being set up", async () => {
    setTransport("byok_realtime");
    let openMicrophone: () => void = () => {};
    const track = { stop: vi.fn(), enabled: true };
    vi.stubGlobal("RTCPeerConnection", class {
      ontrack: unknown = null;
      createDataChannel() { return { readyState: "connecting", close: vi.fn(), send: vi.fn(), onopen: null, onmessage: null }; }
      addTrack = vi.fn(); createOffer = vi.fn(async () => ({ type: "offer", sdp: "v=0\r\na=offer\r\n" }));
      setLocalDescription = vi.fn(async () => {}); setRemoteDescription = vi.fn(async () => {}); close = vi.fn();
    });
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      value: { getUserMedia: vi.fn(() => new Promise((resolve) => (openMicrophone = () => resolve({ getAudioTracks: () => [track], getTracks: () => [track] })))) },
    });
    const fetchMock = stubV2Fetch({ v2Caps: () => json({ ...liveV2, transports: ["openai_webrtc"], providers: ["openai"] }), v1Caps: () => json(capabilitiesWith("byok_realtime")) });
    try {
      const starting = startThread();
      await flushPromises(3);
      expect(getLiveVoiceSnapshot()).toMatchObject({ state: "connecting", protocol: 2 });
      localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "0");
      openMicrophone();
      await starting;
      expect(fetchMock.mock.calls.some(([url]) => String(url).includes("/api/speech/live/v2/sessions"))).toBe(false);
      expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "transport_unavailable" });
      expect(track.stop).toHaveBeenCalled();
    } finally {
      delete (navigator as { mediaDevices?: unknown }).mediaDevices;
    }
  });

  it("stays on the v1 wire while the kill switch is set, without asking the host's v2 route", async () => {
    localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "0");
    setTransport("composable_pipeline");
    const fetchMock = stubV2Fetch();
    await startThread();
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 1, sessionId: "v1-1", state: "listening", v2Transport: null });
    expect(fetchMock.mock.calls.some(([url]) => String(url).includes("/v2/"))).toBe(false);
    await stopLiveVoiceSession();
    setTransport("gemini_live");
    await startThread();
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "transport_unavailable" });
  });

  it("keeps a call on v1 when its target cannot be named on the v2 wire", async () => {
    for (const [mode, tid, bid] of [["thread_live", "thread:new", null], ["thread_live", "node-7:thr-1", null], ["thread_live", " thr-1", null], ["bot_live", null, "main:tab"]] as const) {
      expect(liveV2TargetRef(mode, tid, bid)).toBeNull();
    }
    setTransport("composable_pipeline");
    const fetchMock = stubV2Fetch();
    await startThread("thread:new");
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 1, sessionId: "v1-1", state: "listening" });
    expect(fetchMock.mock.calls.some(([url]) => String(url).endsWith("/api/speech/live/v2/sessions"))).toBe(false);
  });

  it("treats a missing, refused, unreachable or malformed v2 capabilities answer as a v1-only host", async () => {
    const probe = async (v2: () => Promise<Response>) => {
      const result = await fetchLiveVoiceCapabilities((async (input: RequestInfo | URL) =>
        String(input).endsWith("/api/speech/live/v2/capabilities") ? v2() : json(capabilitiesWith("composable_pipeline"))) as typeof fetch);
      return result.kind === "ok" ? result.liveV2 : "offline";
    };
    expect(await probe(async () => json(liveV2))).toEqual(liveV2);
    for (const bad of [
      async () => json({ error: "not_found" }, 404),
      async () => new Response(null, { status: 401 }),
      async () => Promise.reject(new TypeError("network")),
      async () => new Response("<html>", { status: 200 }),
      async () => json({ ...liveV2, transports: ["carrier_pigeon"] }),
    ]) expect(await probe(bad)).toBeNull();
    const unavailable = await probe(async () => json({ ...liveV2, transports: [], providers: [], unavailableReason: "transport_unavailable" }));
    expect(unavailable).toMatchObject({ unavailableReason: "transport_unavailable" });
    expect(pickLiveV2Transport("auto", unavailable as never)).toBeNull();
  });

  it("reads the cause of a refused v2 start from the host's status, and asks again only when this call just released the microphone", async () => {
    setTransport("composable_pipeline");
    const answers: Array<() => Response> = [];
    let posts = 0;
    stubV2Fetch({ v2Sessions: () => ((posts += 1), (answers.shift() ?? (() => json(started, 201)))()) });
    const busy = () => json({ code: "mic_busy", recoverable: true }, 409);
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(Date.now() + 60_000);
    try {
      answers.push(busy);
      await startThread();
      expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "mic_busy" });
      expect(posts).toBe(1);
      answers.push(() => json({ code: "not_allowed", recoverable: false }, 403));
      await restartLiveVoiceCall();
      expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "not_allowed" });
      answers.push(() => json({ code: "provider_error", recoverable: false }, 502));
      await restartLiveVoiceCall();
      expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "provider_error" });
      expect(posts).toBe(3);
    } finally {
      vi.useRealTimers();
    }

    await restartLiveVoiceCall();
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", sessionId: "v2-1" });
    posts = 0;
    answers.push(busy, busy);
    vi.useFakeTimers();
    try {
      const switching = switchLiveVoiceTarget({ scopeKey: "thr-2", mode: "thread_live", threadId: "thr-2", targetMode: "pinned" });
      await vi.advanceTimersByTimeAsync(1_000);
      await switching;
    } finally {
      vi.useRealTimers();
    }
    expect(posts).toBe(3);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", activeThreadId: "thr-2", errorCause: null });
  });

  it("restarts a Gemini call on the opened thread instead of asking the host to move it", async () => {
    setTransport("gemini_live");
    const starts: string[] = [];
    stubV2Fetch({
      v2Caps: () => json({ ...liveV2, transports: ["gemini_pcm"], providers: ["gemini"] }),
      v2Sessions: (init) => {
        starts.push((JSON.parse(String(init?.body)) as { targetRef: string }).targetRef);
        return json({ ...started, media: { kind: "gemini_pcm", format: "pcm16", sampleRateHz: 24_000 } }, 201);
      },
    });
    await startThread();
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", v2Transport: "gemini_pcm" });
    const first = FakeSocket.instances.at(-1)!;
    expect(followLiveVoiceThread("thr-2", "Thread two")).toBe(true);
    await flushPromises(6);
    expect(first.controls().some((control) => (control as unknown as { kind: string }).kind === "select_scope")).toBe(false);
    expect(first.controls().at(-1)).toMatchObject({ kind: "stop" });
    expect(starts).toEqual(["thread:thr-1", "thread:thr-2"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", activeThreadId: "thr-2", errorCause: null });
  });

  it("releases a session the host created for a start that was superseded, by its stop route", async () => {
    setTransport("composable_pipeline");
    let sessions = 0;
    let giveFirstTicket: (response: Response) => void = () => {};
    let tickets = 0;
    const fetchMock = stubV2Fetch({
      v2Sessions: () => json({ ...started, sessionId: (sessions += 1) === 1 ? "v2-orphan" : "v2-1" }, 201),
      ticket: () => ((tickets += 1) === 1 ? new Promise<Response>((resolve) => (giveFirstTicket = resolve)) : json({ ticket: "t" })),
    });
    void startThread();
    await flushPromises(3);
    expect(sessions).toBe(1);
    expect(followLiveVoiceThread("thr-2", "Thread two")).toBe(true);
    await flushPromises(6);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", sessionId: "v2-1", activeThreadId: "thr-2" });
    giveFirstTicket(json({ ticket: "t" }));
    await flushPromises(6);
    expect(FakeSocket.instances.some((socket) => socket.url.includes("v2-orphan"))).toBe(false);
    expect(fetchMock.mock.calls.map(([url]) => String(url)).filter((url) => url.includes("/v2/sessions/"))).toEqual([expect.stringMatching(/\/api\/speech\/live\/v2\/sessions\/v2-orphan\/stop$/)]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", sessionId: "v2-1" });
  });

  it("stays on v1 when the host advertises no usable v2 descriptor, and shows a v2 refusal as an error without falling back", async () => {
    setTransport("composable_pipeline");
    const v1Only = stubV2Fetch({ v2Caps: () => json({ error: "not_found" }, 404) });
    await startThread();
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 1, sessionId: "v1-1" });
    expect(v1Only.mock.calls.some(([url]) => String(url).includes("/v2/sessions"))).toBe(false);
    await stopLiveVoiceSession();

    resetLiveVoiceCapabilitiesForTest();
    const refused = stubV2Fetch({ v2Sessions: () => json({ message: "Live v2 is paused on this host" }, 503) });
    await startThread();
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "overloaded", error: "Live v2 is paused on this host" });
    expect(refused.mock.calls.some(([url]) => String(url).endsWith("/api/speech/live/sessions"))).toBe(false);
  });

  it("shows setup needed when the host has no usable connection", async () => {
    stubV2Fetch({
      v2Caps: () => json({ ok: true }),
      v1Caps: () => json({ ...capabilitiesWith("composable_pipeline"), transports: [{ transport: "composable_pipeline", available: false, authPolicy: "local_only", byokProviders: [], voices: [] }] }),
    });
    await startThread();
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "setup_needed" });
    expect(FakeSocket.instances).toHaveLength(0);
  });

  it("starts on the thread the person opened while the wire was still being negotiated, and never on the one they left", async () => {
    setTransport("composable_pipeline");
    const starts: string[] = [];
    let releaseCapabilities: () => void = () => {};
    const capabilitiesHeld = new Promise<void>((resolve) => (releaseCapabilities = resolve));
    stubV2Fetch({
      v1Caps: async () => (await capabilitiesHeld, json(capabilitiesWith("composable_pipeline"))),
      v2Sessions: (init) => (starts.push((JSON.parse(String(init?.body)) as { targetRef: string }).targetRef), json(started, 201)),
      v1Sessions: () => (starts.push("v1"), json(startedResponse("v1-1", "composable_pipeline"), 201)),
    });
    void startThread();
    await flushPromises();
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "connecting", protocol: 1, activeThreadId: "thr-1" });
    expect(followLiveVoiceThread("thr-2", "Thread two")).toBe(true);
    releaseCapabilities();
    await flushPromises(6);
    expect(starts).toEqual(["thread:thr-2"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, sessionId: "v2-1", activeThreadId: "thr-2", targetMode: "follow", state: "listening" });
  });

  it("restarts on the opened thread when a follow cannot reach the host, honours retry-after, and refuses Gemini on a host without it", async () => {
    setTransport("composable_pipeline");
    const starts: string[] = [];
    let holdFirst: Promise<void> | null = new Promise<void>(() => {});
    stubV2Fetch({
      v2Sessions: async (init) => {
        starts.push((JSON.parse(String(init?.body)) as { targetRef: string }).targetRef);
        if (holdFirst) await holdFirst;
        return json(started, 201);
      },
    });
    void startThread();
    await flushPromises(2);
    expect(starts).toEqual(["thread:thr-1"]);
    holdFirst = null;
    expect(followLiveVoiceThread("thr-2", "Thread two")).toBe(true);
    await flushPromises(2);
    expect(starts).toEqual(["thread:thr-1", "thread:thr-2"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ activeThreadId: "thr-2", targetMode: "follow", state: "listening" });

    const socket = FakeSocket.instances.at(-1)!;
    socket.emit(hostFrame(1, { kind: "error", code: "overloaded", recoverable: false, retryAfterMs: 60_000 }));
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "overloaded" });
    expect(getLiveVoiceSnapshot().retryAtMs).not.toBeNull();
    await restartLiveVoiceCall();
    expect(starts).toHaveLength(2);
    await stopLiveVoiceSession();

    resetLiveVoiceCapabilitiesForTest();
    setTransport("gemini_live");
    await startThread();
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "transport_unavailable" });
    expect(starts).toHaveLength(2);
  });
});

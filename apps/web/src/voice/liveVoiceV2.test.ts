// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveV2ClientFrame, LiveV2Status } from "@goat2/contracts-rs";
import { createLiveTimeline, reduceLiveTimeline, type LiveTimeline } from "@goat2/client/live-transcript";
import { fetchLiveVoiceCapabilities, getLiveVoiceCapabilitiesSnapshot, liveV2DescriptorOf, resetLiveVoiceCapabilitiesForTest } from "./liveVoiceCapabilities.ts";
import { DEFAULT_LIVE_VOICE_PREFERENCES, LIVE_V2_SWITCH_STORAGE_KEY, writeLiveVoicePreferences } from "./liveVoicePreferences.ts";
import { livePlayout } from "./liveVoicePlayback.ts";
import {
  approveLiveVoiceActivity,
  declineLiveVoiceActivity,
  followLiveVoiceThread,
  getLiveVoiceSnapshot,
  registerLiveVoiceWorkspaceBridge,
  restartLiveVoiceCall,
  sendLiveVoiceTypedInput,
  startLiveVoiceSession,
  stopLiveVoiceSession,
  switchLiveVoiceTarget,
  triggerLiveVoiceBargeIn,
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
const frame = (seq: number, payload: object, extra: object = {}) => JSON.stringify({ v: 2, sessionId: "s1", epoch: "e1", seq, scopeRevision: 1, payload, ...extra });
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
/** The same struct as it appears inside a snapshot: without the payload's "kind" tag. */
const untagged = (payload: Record<string, unknown>) => Object.fromEntries(Object.entries(payload).filter(([key]) => key !== "kind"));

describe("Live v2 negotiation", () => {
  it("accepts a well-formed descriptor and treats anything else as a v1-only host", () => {
    expect(parseLiveV2Capabilities(descriptor)).toEqual(descriptor);
    expect(parseLiveV2Capabilities(undefined)).toBeNull();
    expect(parseLiveV2Capabilities({ ...descriptor, transports: ["carrier_pigeon"] })).toBeNull();
    expect(parseLiveV2Capabilities({ ...descriptor, canType: "yes" })).toBeNull();
    expect(parseLiveV2Capabilities({ transports: ["local_stt"] })).toBeNull();
    // The contract's descriptor is closed (deny_unknown_fields): a field this build does not know is not v2.
    expect(parseLiveV2Capabilities({ ...descriptor, canFly: true })).toBeNull();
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

  it("keeps the Codex route on v1 unless this browser opted in, and never trades Codex for another provider", () => {
    const codexFirst = parseLiveV2Capabilities({ ...descriptor, transports: ["codex_webrtc", "openai_webrtc", "local_stt"] });
    try {
      localStorage.removeItem(LIVE_V2_SWITCH_STORAGE_KEY);
      // Default: auto's first route is Codex, which stays on v1 (null), not OpenAI on v2.
      expect(pickLiveV2Transport("auto", codexFirst)).toBeNull();
      expect(pickLiveV2Transport("codex_webrtc_v3_byos", codexFirst)).toBeNull();
      expect(pickLiveV2Transport("byok_realtime", codexFirst)).toBe("openai_webrtc");
      expect(pickLiveV2Transport("composable_pipeline", codexFirst)).toBe("local_stt");
      localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "1");
      expect(pickLiveV2Transport("auto", codexFirst)).toBe("codex_webrtc");
      expect(pickLiveV2Transport("codex_webrtc_v3_byos", codexFirst)).toBe("codex_webrtc");
    } finally {
      localStorage.removeItem(LIVE_V2_SWITCH_STORAGE_KEY);
    }
  });

  it("names the target in the host's canonical forms, and refuses a start answer for another transport", () => {
    // crates/goat2-host-mcp-dispatch/src/live_actions/scope.rs: thread:<id>, bot:<id> (its default session),
    // bot:<id>:thread:<id> (one of its chat tabs).
    expect(liveV2TargetRef("thread_live", "thr-1", null)).toBe("thread:thr-1");
    expect(liveV2TargetRef("bot_live", "bot-session", "main", "bot-session")).toBe("bot:main");
    expect(liveV2TargetRef("bot_live", null, "main")).toBe("bot:main");
    expect(liveV2TargetRef("bot_live", "tab-2", "main", "bot-session")).toBe("bot:main:thread:tab-2");
    // The session thread is not known on this page: the explicit form, which the host also resolves.
    expect(liveV2TargetRef("bot_live", "tab-2", "main")).toBe("bot:main:thread:tab-2");
    expect(liveV2TargetRef("bot_live", "thr-1", null)).toBeNull();
    // A remote bot's machine-scoped chat cannot be named on this host's wire: the call stays on v1.
    expect(liveV2TargetRef("bot_live", "node-7:tab-2", "main", "bot-session")).toBeNull();
    const started = {
      sessionId: "s1",
      epoch: "e1",
      scopeRevision: 1,
      acceptedFeatures: { canType: true, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: [] },
      media: { kind: "local_stt", format: "pcm16", sampleRateHz: 16_000 },
      expiresAt: 10,
    };
    expect(parseLiveV2Started(started, "local_stt")?.sessionId).toBe("s1");
    expect(parseLiveV2Started(started, "gemini_pcm")).toBeNull();
    expect(parseLiveV2Started({ ...started, epoch: "" }, "local_stt")).toBeNull();
    expect(parseLiveV2Started({ ...started, media: { kind: "codex_webrtc" } }, "codex_webrtc")).toBeNull();
  });

  it("accepts the expiry the host really sends (a time in milliseconds) and refuses what its decoder would refuse", () => {
    const started = {
      sessionId: "s1",
      epoch: "e1",
      scopeRevision: 1,
      acceptedFeatures: { canType: true, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: [] },
      media: { kind: "local_stt", format: "pcm16", sampleRateHz: 16_000 },
      // The value of the contract's own fixture (crates/goat2-contracts/tests/live_voice_v2.rs): far over u32.
      expiresAt: 1_800_000_000_000,
    };
    expect(parseLiveV2Started(started, "local_stt")?.expiresAt).toBe(1_800_000_000_000);
    expect(parseLiveV2Started({ ...started, expiresAt: Number.MAX_SAFE_INTEGER }, "local_stt")).not.toBeNull();
    // 2^53 is past what a JSON number carries exactly; the contract refuses it too.
    expect(parseLiveV2Started({ ...started, expiresAt: 9_007_199_254_740_992 }, "local_stt")).toBeNull();
    expect(parseLiveV2Started({ ...started, expiresAt: -1 }, "local_stt")).toBeNull();
    expect(parseLiveV2Started({ ...started, expiresAt: 1.5 }, "local_stt")).toBeNull();
    // scopeRevision stays a u32 counter.
    expect(parseLiveV2Started({ ...started, scopeRevision: 4_294_967_296 }, "local_stt")).toBeNull();
    // deny_unknown_fields, at every level of the answer.
    expect(parseLiveV2Started({ ...started, region: "eu" }, "local_stt")).toBeNull();
    expect(parseLiveV2Started({ ...started, media: { ...started.media, codec: "opus" } }, "local_stt")).toBeNull();
    expect(parseLiveV2Started({ ...started, acceptedFeatures: { ...started.acceptedFeatures, canDance: true } }, "local_stt")).toBeNull();
  });
});

describe("Live v2 frame codec", () => {
  it("decodes every payload kind and refuses malformed frames down to the payload", () => {
    expect(decodeLiveV2ServerFrame(frame(1, caption(1, "append", "안녕")))?.payload.kind).toBe("caption");
    expect(decodeLiveV2ServerFrame(frame(1, { kind: "phase", turnId: "t1", input: "speech", output: "idle" }))?.payload.kind).toBe("phase");
    expect(decodeLiveV2ServerFrame(frame(1, { kind: "closed", code: "user_end", recoverable: false }))?.payload.kind).toBe("closed");
    const work = { kind: "work", jobId: "j1", revision: 1, state: "running", targetRef: "thread:a", title: "Run tests", links: [{ kind: "thread", targetRef: "thread:a", label: "Tests" }], actions: ["cancel"] };
    expect(decodeLiveV2ServerFrame(frame(1, work))?.payload.kind).toBe("work");
    expect(decodeLiveV2ServerFrame(frame(1, { kind: "snapshot", throughSeq: 4, activeSegments: [], recentFinals: [{ firstSeq: 1, caption: untagged(caption(1, "final", "ok")) }], generations: [], jobs: [untagged(work)], notices: [] }))?.payload.kind).toBe("snapshot");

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
    const control = (text: string): LiveV2ClientFrame => ({ kind: "typed_input", sessionId: "s1", epoch: "e1", scopeRevision: 1, clientEventId: "c1", args: { text } });
    expect(encodeLiveV2ClientFrame(control("짧은 글"))).toContain("typed_input");
    expect(encodeLiveV2ClientFrame(control("가".repeat(12_000)))).toBeNull();
  });
});

describe("Live v2 channel", () => {
  function channel() {
    let timeline: LiveTimeline = createLiveTimeline({ sessionId: "s1", epoch: "e1", scopeRevision: 1 });
    let now = 0;
    const sent: Array<{ kind: string; args: Record<string, unknown>; scopeRevision: number }> = [];
    const effects: LiveV2Effect[] = [];
    const ch = new LiveV2Channel(
      { sessionId: "s1", epoch: "e1", scopeRevision: 1 },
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
      { kind: "cut", generation: "g1", current: false },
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
      activeSegments: [{ firstSeq: 1, caption: untagged(caption(5, "replace", "one two three four five ")) }],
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
    expect(c.sent[0]).toMatchObject({ kind: "decide", sessionId: "s1", epoch: "e1", scopeRevision: 1, args: { requestId: "req-1", approve: false } });
    expect(c.ch.control("typed_input", { text: "가".repeat(12_000) })).toBe(false);
  });
});


describe("Live v2 scope change (select_scope)", () => {
  type Sent = { kind: string; scopeRevision: number; args: Record<string, unknown> };
  function moving(workScopes: string[] = ["thread"]) {
    let timeline: LiveTimeline = createLiveTimeline({ sessionId: "s1", epoch: "e1", scopeRevision: 1 });
    const sent: Sent[] = [];
    const effects: LiveV2Effect[] = [];
    const ch = new LiveV2Channel(
      {
        sessionId: "s1",
        epoch: "e1",
        scopeRevision: 1,
        targetRef: "thread:a",
        acceptedFeatures: { canType: true, canSaveSummary: false, workScopes: workScopes as never, playbackFeedback: false, observations: ["thread"] },
      },
      {
        send: (text) => (sent.push(JSON.parse(text) as Sent), true),
        dispatch: (event) => (timeline = reduceLiveTimeline(timeline, event)),
        getTimeline: () => timeline,
        now: () => 0,
        onEffect: (effect) => effects.push(effect),
      },
    );
    return { ch, sent, effects };
  }
  /** The host's answer to a completed move: a snapshot stamped with the new revision (events.rs change_scope). */
  const acknowledged = (seq: number, revision: number) =>
    frame(seq, { kind: "snapshot", throughSeq: seq, activeSegments: [], recentFinals: [], generations: [], jobs: [], notices: [] }, { scopeRevision: revision });

  it("holds every control until the host acknowledges the new revision, then sends it stamped with that revision", () => {
    const c = moving();
    expect(c.ch.selectScope("thread:b")).toBe(true);
    expect(c.sent).toEqual([expect.objectContaining({ kind: "select_scope", scopeRevision: 1, args: { targetRef: "thread:b" } })]);
    expect(c.ch.target).toBe("thread:b");
    expect(c.ch.control("typed_input", { text: "그 스레드도 봐줘" })).toBe(true);
    expect(c.ch.control("interrupt", { outputGeneration: "g1" })).toBe(true);
    // An approval of the old scope and a proposal for the old target would be refused at the new revision.
    expect(c.ch.control("decide", { requestId: "req-old", approve: false })).toBe(true);
    const lost = vi.fn();
    const kept = vi.fn();
    expect(c.ch.deliver("provider_event", { type: "tool_proposal", callId: "c-old", targetRef: "thread:a", goal: "old" }, lost)).toBe("held");
    expect(c.ch.deliver("provider_event", { type: "tool_proposal", callId: "c-new", targetRef: "thread:b", goal: "new" }, kept)).toBe("held");
    // A frame of the old revision does not end the wait: the host may still be resolving the new target.
    expect(c.ch.receive(frame(1, caption(1, "append", "still the old scope ")))).toBe(true);
    expect(c.sent).toHaveLength(1);
    expect(lost).not.toHaveBeenCalled();

    expect(c.ch.receive(acknowledged(2, 2))).toBe(true);
    expect(c.ch.switching).toBe(false);
    expect(c.sent.slice(1).map((f) => [f.kind, f.scopeRevision])).toEqual([
      ["typed_input", 2],
      ["interrupt", 2],
      ["provider_event", 2],
    ]);
    expect(c.sent.at(-1)?.args).toMatchObject({ callId: "c-new", targetRef: "thread:b" });
    expect(lost).toHaveBeenCalledWith(false);
    expect(kept).toHaveBeenCalledWith(true);
    // From now on controls go out at once, with the new revision.
    c.ch.control("typed_input", { text: "고마워" });
    expect(c.sent.at(-1)).toMatchObject({ kind: "typed_input", scopeRevision: 2 });
  });

  it("sends a second move only after the first is acknowledged, never two at once", () => {
    const c = moving();
    c.ch.selectScope("thread:b");
    c.ch.selectScope("thread:c");
    expect(c.sent.filter((f) => f.kind === "select_scope")).toHaveLength(1);
    expect(c.ch.target).toBe("thread:c");
    c.ch.control("typed_input", { text: "for c" });
    c.ch.receive(acknowledged(1, 2));
    expect(c.sent.map((f) => [f.kind, f.scopeRevision, f.args["targetRef"]])).toEqual([
      ["select_scope", 1, "thread:b"],
      ["select_scope", 2, "thread:c"],
    ]);
    expect(c.ch.switching).toBe(true);
    c.ch.receive(acknowledged(2, 3));
    expect(c.sent.at(-1)).toMatchObject({ kind: "typed_input", scopeRevision: 3, args: { text: "for c" } });
  });

  it("reports a refused move once, drops what was held, and raises no notice of its own", () => {
    const c = moving();
    c.ch.selectScope("thread:b");
    const held = vi.fn();
    expect(c.ch.deliver("typed_input", { text: "held" }, held)).toBe("held");
    expect(c.ch.receive(frame(1, { kind: "error", code: "not_allowed", recoverable: true }))).toBe(true);
    expect(c.effects).toEqual([{ kind: "scope_refused" }]);
    expect(held).toHaveBeenCalledWith(false);
    expect(c.ch.switching).toBe(false);
    expect(c.ch.target).toBe("thread:a");
    expect(c.sent.map((f) => f.kind)).toEqual(["select_scope"]);
  });

  it("drops what was held when the session ends during a move", () => {
    const c = moving();
    c.ch.selectScope("thread:b");
    const held = vi.fn();
    c.ch.deliver("typed_input", { text: "held" }, held);
    c.ch.receive(frame(1, { kind: "closed", code: "revoked", recoverable: false }));
    expect(held).toHaveBeenCalledWith(false);
    expect(c.ch.switching).toBe(false);
    expect(c.sent.map((f) => f.kind)).toEqual(["select_scope"]);
  });

  it("proposes work only for the bound target of a session that may propose there", () => {
    const owner = moving();
    expect(owner.ch.canPropose("thread:a")).toBe(true);
    expect(owner.ch.canPropose("thread:b")).toBe(false);
    owner.ch.selectScope("thread:b");
    expect(owner.ch.canPropose("thread:b")).toBe(true);
    expect(owner.ch.canPropose("thread:a")).toBe(false);
    // A paired phone or a peer scope: reads only (live_actions/mod.rs capabilities).
    expect(moving([]).ch.canPropose("thread:a")).toBe(false);
    expect(moving(["thread"]).ch.canPropose("bot:main")).toBe(false);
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
    let timeline: LiveTimeline = createLiveTimeline({ sessionId: "s1", epoch: "e1", scopeRevision: 1 });
    const sent: string[] = [];
    const ch = new LiveV2Channel(
      { sessionId: "s1", epoch: "e1", scopeRevision: 1 },
      { send: (text) => (sent.push(text), true), dispatch: (event) => (timeline = reduceLiveTimeline(timeline, event)), getTimeline: () => timeline, now: () => 0, onEffect: (effect) => effects.push(effect) },
    );
    return { ch, sent };
  }

  it("keeps the call when the host refuses one control, as the landed host does, and reports heard audio only where it was accepted", () => {
    const effects: LiveV2Effect[] = [];
    const { ch } = channelWith(effects);
    // The host answers a refused control with a recoverable error and keeps the session (v2.rs drive).
    ch.receive(frame(1, { kind: "error", code: "not_allowed", recoverable: true }));
    ch.receive(frame(2, { kind: "error", code: "scope_changed", recoverable: true }));
    ch.receive(frame(3, { kind: "error", code: "invalid_frame", recoverable: true }));
    expect(ch.terminal).toBe(false);
    expect(effects.map((effect) => effect.kind)).toEqual(["soft_error", "soft_error", "soft_error"]);
    const patches: Array<Record<string, unknown>> = [];
    const pcm = { cut: vi.fn(), heardMs: () => 120, enqueue: vi.fn(), setGain: vi.fn(), close: vi.fn() };
    const sent: string[] = [];
    const channelOf = (playbackFeedback: boolean) =>
      new LiveV2Channel(
        { sessionId: "s1", epoch: "e1", scopeRevision: 1, acceptedFeatures: { canType: false, canSaveSummary: false, workScopes: [], playbackFeedback, observations: [] } },
        { send: (text) => (sent.push(text), true), dispatch: (event) => reduceLiveTimeline(createLiveTimeline(), event), getTimeline: () => createLiveTimeline(), now: () => 0, onEffect: () => {} },
      );
    let active = channelOf(false);
    const deps = { patch: (patch: Record<string, unknown>) => patches.push(patch), audio: () => null, pcm: () => pcm as never, channel: () => active, generation: { current: "g1" }, onIdle: () => {}, onTerminal: () => {}, onScopeRefused: () => {} };
    for (const effect of effects) applyLiveV2Effect(effect, deps);
    // The person is told what the host refused; a control that merely no longer applied raises nothing.
    expect(patches).toEqual([{ noticeCause: "not_allowed" }, { noticeCause: "scope_changed" }]);
    // A session that did not accept playback feedback gets no playback control: the host would refuse it.
    applyLiveV2Effect({ kind: "cut", generation: "g1", current: false }, deps);
    expect(sent).toEqual([]);
    active = channelOf(true);
    applyLiveV2Effect({ kind: "cut", generation: "g1", current: false }, deps);
    expect(sent.map((raw) => (JSON.parse(raw) as { kind: string; args: unknown }))).toEqual([expect.objectContaining({ kind: "playback", args: { outputGeneration: "g1", heardMs: 120 } })]);
    livePlayout.reset({ clearSpeakerMute: true });

    // The same codes end the session when the host says they do, and a closed frame always does.
    const ended: LiveV2Effect[] = [];
    const refused = channelWith(ended);
    refused.ch.receive(frame(1, { kind: "error", code: "not_allowed", recoverable: false }));
    expect(refused.ch.terminal).toBe(true);
    const closed = channelWith(ended);
    closed.ch.receive(frame(1, { kind: "closed", code: "scope_changed", recoverable: false }));
    expect(closed.ch.terminal).toBe(true);
    expect(ended.map((effect) => effect.kind)).toEqual(["terminal", "terminal"]);
  });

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
    expect(effects.filter((effect) => effect.kind === "cut")).toEqual([{ kind: "cut", generation: "g1", current: false }]);
  });

  it("an interrupt that names no generation silences the reply of the segment it names, never the newer reply that is playing", () => {
    livePlayout.reset({ clearSpeakerMute: true });
    const effects: LiveV2Effect[] = [];
    const { ch } = channelWith(effects);
    const audio = { volume: 1 } as HTMLAudioElement;
    const generation = { current: "g0" };
    const deps = { patch: () => {}, audio: () => audio, pcm: () => null, channel: () => null, generation, onIdle: () => {}, onTerminal: () => {}, onScopeRefused: () => {} };
    const play = (from: number) => {
      for (const effect of effects.splice(from)) applyLiveV2Effect(effect, deps);
    };
    // Reply one (g1) was spoken, then reply two (g2) started and is the one playing.
    ch.receive(frame(1, caption(1, "append", "first reply ")));
    ch.receive(frame(2, { kind: "phase", turnId: "t1", outputGeneration: "g1", input: "listening", output: "playing" }));
    ch.receive(frame(3, caption(1, "append", "second reply ", { segmentId: "seg2", utteranceId: "u2", turnId: "t2", outputGeneration: "g2" })));
    ch.receive(frame(4, { kind: "phase", turnId: "t2", outputGeneration: "g2", input: "listening", output: "playing" }));
    play(0);
    expect(generation.current).toBe("g2");
    // A late interrupt of reply one, without outputGeneration: the transcript marks seg1, the playout of g2 stays.
    expect(ch.receive(frame(5, caption(2, "interrupt", undefined, { outputGeneration: undefined, heardChars: 5 })))).toBe(true);
    expect(effects).toEqual([{ kind: "cut", generation: "g1", current: false }]);
    play(0);
    expect(audio.volume).toBe(1);
    expect(livePlayout.state).toBe("normal");
    // A later revision of the same interrupt only realigns the cut segment: no second cut, of any reply.
    expect(ch.receive(frame(6, caption(3, "interrupt", undefined, { outputGeneration: undefined, heardChars: 3 })))).toBe(true);
    expect(effects).toEqual([]);
    // The interrupt of the reply that is playing does cut it.
    expect(ch.receive(frame(7, caption(2, "interrupt", undefined, { segmentId: "seg2", utteranceId: "u2", turnId: "t2", outputGeneration: undefined })))).toBe(true);
    expect(effects).toEqual([{ kind: "cut", generation: "g2", current: false }]);
    play(0);
    expect(audio.volume).toBe(0);
    expect(livePlayout.state).toBe("cut");
    livePlayout.reset({ clearSpeakerMute: true });
  });

  it("leaves the playout alone for a cut that names neither a generation nor the reply that is playing", () => {
    livePlayout.reset({ clearSpeakerMute: true });
    const audio = { volume: 1 } as HTMLAudioElement;
    const deps = { patch: () => {}, audio: () => audio, pcm: () => null, channel: () => null, generation: { current: "g2" }, onIdle: () => {}, onTerminal: () => {}, onScopeRefused: () => {} };
    applyLiveV2Effect({ kind: "playing", generation: "g2" }, deps);
    applyLiveV2Effect({ kind: "cut", generation: undefined, current: false }, deps);
    expect(audio.volume).toBe(1);
    // A phase cut without a generation is about the output of now.
    applyLiveV2Effect({ kind: "cut", generation: undefined, current: true }, deps);
    expect(audio.volume).toBe(0);
    livePlayout.reset({ clearSpeakerMute: true });
  });

  it("keeps the reply that is playing when an older generation is cut, and cuts it from a snapshot that carries no phase", () => {
    livePlayout.reset({ clearSpeakerMute: true });
    const audio = { volume: 1 } as HTMLAudioElement;
    const patches: Array<Record<string, unknown>> = [];
    const deps = { patch: (patch: Record<string, unknown>) => patches.push(patch), audio: () => audio, pcm: () => null, channel: () => null, generation: { current: "g2" }, onIdle: () => {}, onTerminal: () => {}, onScopeRefused: () => {} };
    applyLiveV2Effect({ kind: "playing", generation: "g2" }, deps);
    applyLiveV2Effect({ kind: "cut", generation: "g1", current: false }, deps);
    expect(audio.volume).toBe(1);
    expect(livePlayout.state).toBe("normal");
    applyLiveV2Effect({ kind: "snapshot", cuts: ["g2"], phase: undefined, playing: undefined }, deps);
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

  it("reports an event as delivered only when the host socket took it, and as lost when the session ends first", () => {
    const effects: LiveV2Effect[] = [];
    const proposal = (callId: string) => ({ type: "tool_proposal" as const, callId, targetRef: "thread:a", goal: "Run the tests" });
    const queue = new LiveV2ProviderQueue();
    const settled: Array<[string, boolean]> = [];
    // The provider's channel is open, the host's socket is not: the proposal waits and nothing is reported.
    expect(queue.send(null, proposal("c1"), (delivered) => settled.push(["c1", delivered]))).toBe(true);
    expect(settled).toEqual([]);
    const { ch, sent } = channelWith(effects);
    queue.flush(ch);
    expect(settled).toEqual([["c1", true]]);
    expect(sent).toHaveLength(1);
    // With the socket open the answer is immediate.
    expect(queue.send(ch, proposal("c2"), (delivered) => settled.push(["c2", delivered]))).toBe(true);
    expect(settled.at(-1)).toEqual(["c2", true]);

    // A socket that never opens (failed authentication): the session ends and the waiting proposal was not delivered.
    const lost = new LiveV2ProviderQueue();
    lost.send(null, proposal("c3"), (delivered) => settled.push(["c3", delivered]));
    lost.clear();
    expect(settled.at(-1)).toEqual(["c3", false]);
    // Settled exactly once: a later flush or clear reports nothing more.
    lost.flush(ch);
    lost.clear();
    expect(settled.filter(([id]) => id === "c3")).toHaveLength(1);
  });

  it("refuses an event no socket can carry instead of letting it hold back the events behind it", () => {
    const effects: LiveV2Effect[] = [];
    const types = (sent: string[]) => sent.map((raw) => (JSON.parse(raw) as { args: { type: string; itemId?: string } }).args).map((args) => args.type + ":" + (args.itemId ?? ""));
    const huge = { type: "delta" as const, itemId: "big", role: "assistant" as const, delta: "가".repeat(12_000) };

    // With the socket open: refused at once, reported as lost, and the next event goes straight out.
    const open = channelWith(effects);
    const direct = new LiveV2ProviderQueue();
    const settled: boolean[] = [];
    expect(direct.send(open.ch, huge, (delivered) => settled.push(delivered))).toBe(false);
    expect(settled).toEqual([false]);
    expect(direct.send(open.ch, { type: "speech_start", itemId: "u1" })).toBe(true);
    expect(types(open.sent)).toEqual(["speech_start:u1"]);

    // Before the socket opens: an event over the limit is never kept.
    const early = new LiveV2ProviderQueue();
    expect(early.send(null, huge, (delivered) => settled.push(delivered))).toBe(false);
    expect(settled).toEqual([false, false]);

    // An event that fits the smallest envelope but not this session's is dropped at the flush, and the
    // events behind it still go out, in order.
    const envelope = (delta: string) => JSON.stringify({ kind: "provider_event", sessionId: "s", epoch: "e", scopeRevision: 1, clientEventId: "c", args: { type: "delta", itemId: "edge", role: "assistant", delta } }).length;
    const edge = { type: "delta" as const, itemId: "edge", role: "assistant" as const, delta: "x".repeat(32 * 1024 - envelope("")) };
    expect(encodeLiveV2ClientFrame({ kind: "provider_event", sessionId: "s", epoch: "e", scopeRevision: 1, clientEventId: "c", args: edge })).not.toBeNull();
    expect(early.send(null, { type: "speech_start", itemId: "a" })).toBe(true);
    expect(early.send(null, edge, (delivered) => settled.push(delivered))).toBe(true);
    expect(early.send(null, { type: "speech_end", itemId: "a" })).toBe(true);
    const late = channelWith(effects);
    early.flush(late.ch);
    expect(types(late.sent)).toEqual(["speech_start:a", "speech_end:a"]);
    expect(settled).toEqual([false, false, false]);
    expect(early.send(late.ch, { type: "speech_start", itemId: "b" })).toBe(true);
    expect(types(late.sent)).toEqual(["speech_start:a", "speech_end:a", "speech_start:b"]);
  });

  it("refuses a snapshot whose nested captions or jobs carry fields the host's decoder would refuse", () => {
    const work = { jobId: "j1", revision: 1, state: "running", targetRef: "thread:a", title: "Run tests", links: [], actions: ["cancel"] };
    const nested = untagged(caption(1, "final", "ok"));
    const snapshot = (parts: object) => frame(1, { kind: "snapshot", throughSeq: 4, activeSegments: [], recentFinals: [], generations: [], jobs: [], notices: [], ...parts });
    expect(decodeLiveV2ServerFrame(snapshot({ recentFinals: [{ firstSeq: 1, caption: nested }], jobs: [work] }))).not.toBeNull();
    // Inside a snapshot the structs carry no payload tag: "kind" is an unknown field there.
    expect(decodeLiveV2ServerFrame(snapshot({ recentFinals: [{ firstSeq: 1, caption: caption(1, "final", "ok") }] }))).toBeNull();
    expect(decodeLiveV2ServerFrame(snapshot({ activeSegments: [{ firstSeq: 1, caption: { ...nested, kind: "caption" } }] }))).toBeNull();
    expect(decodeLiveV2ServerFrame(snapshot({ jobs: [{ ...work, kind: "work" }] }))).toBeNull();
    expect(decodeLiveV2ServerFrame(snapshot({ recentFinals: [{ firstSeq: 1, caption: { ...nested, confidence: 0.9 } }] }))).toBeNull();
    expect(decodeLiveV2ServerFrame(snapshot({ recentFinals: [{ firstSeq: 1, caption: nested, speaker: "a" }] }))).toBeNull();
    expect(decodeLiveV2ServerFrame(snapshot({ jobs: [{ ...work, priority: 1 }] }))).toBeNull();
    expect(decodeLiveV2ServerFrame(snapshot({ jobs: [{ ...work, links: [{ kind: "thread", targetRef: "thread:a", label: "Tests", href: "x" }] }] }))).toBeNull();
    expect(decodeLiveV2ServerFrame(snapshot({ generations: [{ turnId: "t1", outputGeneration: "g1", cut: false, at: 1 }] }))).toBeNull();
    expect(decodeLiveV2ServerFrame(snapshot({ notices: [{ noticeId: "n1", jobId: "j1", text: "done", level: "info" }] }))).toBeNull();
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
    // The v2 wire is on by default: nothing in storage, as in a fresh browser.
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

  // What the landed host sends (crates/goat2-host-speech/src/speech/realtime/{http,v2}.rs at c4cd423907): discovery is
  // media only (every feature off), a start answers at scope revision 1, and the local owner's thread scope gets work
  // and thread reads, with typing only on the Codex and Gemini routes and no playback feedback from this bridge.
  const liveV2 = { transports: ["local_stt"], providers: ["local"], canType: false, canSaveSummary: false, workScopes: [], playbackFeedback: false, observations: [] };
  const ownerFeatures = (canType: boolean) => ({ canType, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: ["thread"] });
  const started = { sessionId: "v2-1", epoch: "e1", scopeRevision: 1, acceptedFeatures: ownerFeatures(false), media: { kind: "local_stt", format: "pcm16", sampleRateHz: 16000 }, expiresAt: 1_800_000_000_000 };
  const geminiStarted = { ...started, acceptedFeatures: ownerFeatures(true), media: { kind: "gemini_pcm", format: "pcm16", sampleRateHz: 24_000 } };
  const hostFrame = (seq: number, payload: object, extra: object = {}) => ({ v: 2, sessionId: "v2-1", epoch: "e1", seq, scopeRevision: 1, payload, ...extra });

  it("negotiates v2 from the host's v2 capabilities route, binds the transcript to the session and sends typed input as a control", async () => {
    // Typing is a Gemini (or Codex) feature on the landed host: this call runs on Gemini.
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "gemini_live" });
    const fetchMock = vi.fn(async (url: string, _init?: RequestInit) => {
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json({ ...liveV2, transports: ["gemini_pcm", "local_stt"], providers: ["gemini", "local"] });
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
      if (url.endsWith("/api/speech/live/v2/sessions")) return json(geminiStarted, 201);
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", fetchMock);
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    const posts = fetchMock.mock.calls.map(([url, init]) => ({ url: String(url), body: init?.body }));
    expect(posts.some((post) => post.url.endsWith("/api/speech/live/sessions"))).toBe(false);
    const startBody = JSON.parse(String(posts.find((post) => post.url.endsWith("/api/speech/live/v2/sessions"))?.body)) as Record<string, unknown>;
    expect(startBody).toMatchObject({ targetRef: "thread:thr-1", media: { kind: "gemini_pcm", format: "pcm16", sampleRateHz: 16000 } });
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
    // The v2 wire has no stop route: the session ended with its socket, and nothing is posted under it.
    expect(fetchMock.mock.calls.some(([url]) => String(url).includes("/api/speech/live/v2/sessions/"))).toBe(false);
  });

  it("goes back to the v1 wire as soon as the kill switch is set, whatever was loaded before", async () => {
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    const starts: string[] = [];
    const fetchMock = vi.fn(async (url: string) => {
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
      if (url.endsWith("/api/speech/live/v2/sessions")) {
        starts.push("v2");
        return json(started, 201);
      }
      if (url.endsWith("/api/speech/live/sessions")) {
        starts.push("v1");
        return json(startedResponse("v1-1", "composable_pipeline"), 201);
      }
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", fetchMock);
    // By default the descriptor is loaded and a call runs on v2.
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, canType: false });
    const v2Socket = FakeSocket.instances.at(-1)!;
    v2Socket.emit(hostFrame(1, { kind: "work", jobId: "job-1", revision: 1, state: "needs_confirmation", targetRef: "thread:thr-1", title: "Send to release checklist", links: [], requestId: "req-1", actions: ["approve", "decline"] }));
    // The kill switch is set without a reload, in the middle of that call: nothing more travels on the v2
    // wire, in either direction, and the call ends with a cause instead of going on half alive.
    localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "0");
    const sentBefore = v2Socket.sent.length;
    declineLiveVoiceActivity("job-1", 1);
    expect(v2Socket.sent).toHaveLength(sentBefore);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "transport_unavailable" });
    v2Socket.emit(hostFrame(2, { kind: "caption", turnId: "t1", role: "user", segmentId: "s1", utteranceId: "u1", rev: 1, op: "final", text: "late" }));
    expect(getLiveTimelineItems().some((item) => item.kind === "utterance")).toBe(false);
    // The loaded descriptor is still in the store; the next call does not use it.
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 1, sessionId: "v1-1", v2Transport: null });
    expect(starts).toEqual(["v2", "v1"]);
    expect(liveV2DescriptorOf(getLiveVoiceCapabilitiesSnapshot())).toBeNull();
    localStorage.removeItem(LIVE_V2_SWITCH_STORAGE_KEY);
    expect(liveV2DescriptorOf(getLiveVoiceCapabilitiesSnapshot())).toEqual(liveV2);
  });

  it("posts no v2 start when the kill switch is set while the call is still being set up", async () => {
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "byok_realtime" });
    let openMicrophone: () => void = () => {};
    const track = { stop: vi.fn(), enabled: true };
    vi.stubGlobal(
      "RTCPeerConnection",
      class {
        ontrack: unknown = null;
        createDataChannel() {
          return { readyState: "connecting", close: vi.fn(), send: vi.fn(), onopen: null, onmessage: null };
        }
        addTrack = vi.fn();
        createOffer = vi.fn(async () => ({ type: "offer", sdp: "v=0\r\na=offer\r\n" }));
        setLocalDescription = vi.fn(async () => {});
        setRemoteDescription = vi.fn(async () => {});
        close = vi.fn();
      },
    );
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      // The permission prompt is open: the start waits here, after the wire was chosen.
      value: { getUserMedia: vi.fn(() => new Promise((resolve) => (openMicrophone = () => resolve({ getAudioTracks: () => [track], getTracks: () => [track] })))) },
    });
    const fetchMock = vi.fn(async (url: string) => {
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json({ ...liveV2, transports: ["openai_webrtc"], providers: ["openai"] });
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("byok_realtime"));
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", fetchMock);
    try {
      const starting = startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
      for (let i = 0; i < 3; i += 1) await flushPromises();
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
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    const fetchMock = vi.fn(async (url: string) => {
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
      if (url.endsWith("/api/speech/live/sessions")) return json(startedResponse("v1-1", "composable_pipeline"), 201);
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", fetchMock);
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 1, sessionId: "v1-1", state: "listening", v2Transport: null });
    expect(fetchMock.mock.calls.some(([url]) => String(url).includes("/v2/"))).toBe(false);
    // Gemini exists only on v2: with the switch off it is not available, and nothing is substituted for it.
    await stopLiveVoiceSession();
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "gemini_live" });
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "transport_unavailable" });
  });

  it("keeps a call on v1 when its target cannot be named on the v2 wire", async () => {
    expect(liveV2TargetRef("thread_live", "thread:new", null)).toBeNull();
    expect(liveV2TargetRef("thread_live", "node-7:thr-1", null)).toBeNull();
    expect(liveV2TargetRef("thread_live", " thr-1", null)).toBeNull();
    expect(liveV2TargetRef("bot_live", null, "main:tab")).toBeNull();
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    const fetchMock = vi.fn(async (url: string) => {
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
      if (url.endsWith("/api/speech/live/sessions")) return json(startedResponse("v1-1", "composable_pipeline"), 201);
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", fetchMock);
    // The empty composer's unsaved thread: the host's resolver would refuse "thread:thread:new".
    await startLiveVoiceSession({ scopeKey: "thread:new", mode: "thread_live", threadId: "thread:new" });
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
    expect(await probe(async () => json({ error: "not_found" }, 404))).toBeNull();
    expect(await probe(async () => new Response(null, { status: 401 }))).toBeNull();
    expect(await probe(async () => Promise.reject(new TypeError("network")))).toBeNull();
    expect(await probe(async () => new Response("<html>", { status: 200 }))).toBeNull();
    expect(await probe(async () => json({ ...liveV2, transports: ["carrier_pigeon"] }))).toBeNull();
    // The host says so itself when no connection is ready: the descriptor is kept, and nothing is picked from it.
    const unavailable = await probe(async () => json({ ...liveV2, transports: [], providers: [], unavailableReason: "transport_unavailable" }));
    expect(unavailable).toMatchObject({ unavailableReason: "transport_unavailable" });
    expect(pickLiveV2Transport("auto", unavailable as never)).toBeNull();
  });

  it("reads the cause of a refused v2 start from the host's status, and asks again only when this call just released the microphone", async () => {
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    const answers: Array<() => Response> = [];
    let posts = 0;
    const fetchMock = vi.fn(async (url: string) => {
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
      if (url.endsWith("/api/speech/live/v2/sessions")) {
        posts += 1;
        return (answers.shift() ?? (() => json(started, 201)))();
      }
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", fetchMock);
    const busy = () => json({ code: "mic_busy", recoverable: true }, 409);
    // A fresh call, long after this page last released a session: another capture really holds the microphone.
    // No second attempt, and the cause is the host's.
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(Date.now() + 60_000);
    try {
      answers.push(busy);
      await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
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

    // A running call moves to another target: its old session may hold the host's microphone for a moment.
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
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "gemini_live" });
    const starts: string[] = [];
    const gemini = { ...liveV2, transports: ["gemini_pcm"], providers: ["gemini"] };
    const geminiStarted = { ...started, media: { kind: "gemini_pcm", format: "pcm16", sampleRateHz: 24_000 } };
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        if (url.endsWith("/api/speech/live/v2/capabilities")) return json(gemini);
        if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
        if (url.endsWith("/api/speech/live/v2/sessions")) {
          starts.push((JSON.parse(String(init?.body)) as { targetRef: string }).targetRef);
          return json(geminiStarted, 201);
        }
        if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
        return json({ ok: true });
      }),
    );
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", v2Transport: "gemini_pcm" });
    const first = FakeSocket.instances.at(-1)!;
    expect(followLiveVoiceThread("thr-2", "Thread two")).toBe(true);
    for (let i = 0; i < 6; i += 1) await flushPromises();
    // The host would end a Gemini session with scope_changed on a move: the old session is stopped and a new one starts.
    expect(first.controls().some((control) => (control as unknown as { kind: string }).kind === "select_scope")).toBe(false);
    expect(first.controls().at(-1)).toMatchObject({ kind: "stop" });
    expect(starts).toEqual(["thread:thr-1", "thread:thr-2"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", activeThreadId: "thr-2", errorCause: null });
  });

  /** A v2 thread call on the on-device route, with the host's answers recorded. */
  async function startMovableCall() {
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    const starts: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
        if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
        if (url.endsWith("/api/speech/live/v2/sessions")) {
          starts.push((JSON.parse(String(init?.body)) as { targetRef: string }).targetRef);
          return json({ ...started, sessionId: "v2-" + starts.length }, 201);
        }
        if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
        return json({ ok: true });
      }),
    );
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, state: "listening", targetMode: "follow" });
    return { starts, socket: FakeSocket.instances.at(-1)! };
  }
  const kinds = (socket: FakeSocket) => socket.controls().map((control) => (control as unknown as { kind: string; scopeRevision: number }).kind);

  it("moves a running call with select_scope and sends what the person did meanwhile only at the host's new revision", async () => {
    const { starts, socket } = await startMovableCall();
    socket.emit(hostFrame(1, { kind: "phase", turnId: "t1", outputGeneration: "g1", input: "listening", output: "playing" }));
    expect(followLiveVoiceThread("thr-2", "Thread two")).toBe(true);
    expect(socket.controls().at(-1)).toMatchObject({ kind: "select_scope", scopeRevision: 1, args: { targetRef: "thread:thr-2" } });
    expect(getLiveVoiceSnapshot()).toMatchObject({ activeThreadId: "thr-2", sessionId: "v2-1" });
    // Stop speaking while the host resolves the new thread: before the fix this interrupt went out at revision 1
    // and the host, once moved, refused it with scope_changed.
    await triggerLiveVoiceBargeIn();
    expect(kinds(socket)).toEqual(["select_scope"]);
    socket.emit(hostFrame(2, { kind: "snapshot", throughSeq: 2, activeSegments: [], recentFinals: [], generations: [], jobs: [], notices: [] }, { scopeRevision: 2 }));
    expect(socket.controls().at(-1)).toMatchObject({ kind: "interrupt", scopeRevision: 2, args: { outputGeneration: "g1" } });
    expect(getLiveVoiceSnapshot()).toMatchObject({ noticeCause: null, sessionId: "v2-1", activeThreadId: "thr-2" });
    expect(starts).toEqual(["thread:thr-1"]);
  });

  it("starts a new session on the opened thread when the host refuses the move or never answers it", async () => {
    const { starts, socket } = await startMovableCall();
    expect(followLiveVoiceThread("thr-2", "Thread two")).toBe(true);
    socket.emit(hostFrame(1, { kind: "error", code: "not_allowed", recoverable: true }));
    for (let i = 0; i < 6; i += 1) await flushPromises();
    expect(starts).toEqual(["thread:thr-1", "thread:thr-2"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", sessionId: "v2-2", activeThreadId: "thr-2", noticeCause: null, targetMode: "follow" });

    // No answer at all: after the host's own resolve bound the call moves by restarting.
    const second = FakeSocket.instances.at(-1)!;
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      expect(followLiveVoiceThread("thr-3", "Thread three")).toBe(true);
      expect(second.controls().at(-1)).toMatchObject({ kind: "select_scope", args: { targetRef: "thread:thr-3" } });
      await vi.advanceTimersByTimeAsync(11_000);
      expect(starts).toHaveLength(2);
      await vi.advanceTimersByTimeAsync(1_500);
    } finally {
      vi.useRealTimers();
    }
    for (let i = 0; i < 6; i += 1) await flushPromises();
    expect(starts).toEqual(["thread:thr-1", "thread:thr-2", "thread:thr-3"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", activeThreadId: "thr-3" });
  });

  it("starts Bot Live on the bot's canonical target: the bot for its default chat, the tab for another chat", async () => {
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    const starts: string[] = [];
    const unregister = registerLiveVoiceWorkspaceBridge({
      getContextSource: (input) => ({
        mode: input.mode,
        activeThreadId: input.threadId,
        activeBotId: input.botId,
        activeBotName: null,
        client: { getSnapshot: () => ({ state: { cards: {}, threads: {}, bots: { main: { botId: "main", sessionThreadId: "bot-session" } } } }) } as never,
      }),
      dispatchConfirmedMessage: vi.fn(async () => ({ ok: true as const })),
    });
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
        if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
        if (url.endsWith("/api/speech/live/v2/sessions")) {
          starts.push((JSON.parse(String(init?.body)) as { targetRef: string }).targetRef);
          return json({ ...started, acceptedFeatures: { ...started.acceptedFeatures, workScopes: ["bot"] } }, 201);
        }
        if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
        return json({ ok: true });
      }),
    );
    try {
      await startLiveVoiceSession({ scopeKey: "bot-session", mode: "bot_live", threadId: "bot-session", botId: "main", botName: "GOAT" });
      expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, state: "listening" });
      await startLiveVoiceSession({ scopeKey: "tab-2", mode: "bot_live", threadId: "tab-2", botId: "main", botName: "GOAT" });
      // The target menu's "bot" entry names no chat: the bot's default one.
      await startLiveVoiceSession({ scopeKey: "bot:main", mode: "bot_live", botId: "main", botName: "GOAT" });
      expect(starts).toEqual(["bot:main", "bot:main:thread:tab-2", "bot:main"]);
    } finally {
      unregister();
    }
  });

  it("releases a session the host created for a start that was superseded, through its socket", async () => {
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    let sessions = 0;
    let giveFirstTicket: (response: Response) => void = () => {};
    let tickets = 0;
    const fetchMock = vi.fn(async (url: string) => {
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
      if (url.endsWith("/api/speech/live/v2/sessions")) return json({ ...started, sessionId: (sessions += 1) === 1 ? "v2-orphan" : "v2-1" }, 201);
      if (url.endsWith("/auth/ws-ticket")) {
        // The first start already has its answer and waits for its socket ticket when it is replaced.
        if ((tickets += 1) === 1) return new Promise<Response>((resolve) => (giveFirstTicket = resolve));
        return json({ ticket: "t" });
      }
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", fetchMock);
    void startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    for (let i = 0; i < 3; i += 1) await flushPromises();
    expect(sessions).toBe(1);
    expect(followLiveVoiceThread("thr-2", "Thread two")).toBe(true);
    for (let i = 0; i < 6; i += 1) await flushPromises();
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", sessionId: "v2-1", activeThreadId: "thr-2" });
    // Nobody will attach to the first session. Left alone, the host would hold its microphone lock for the
    // whole attach window: the session is ended by attaching its socket and closing it at once.
    giveFirstTicket(json({ ticket: "t" }));
    for (let i = 0; i < 6; i += 1) await flushPromises();
    const orphan = FakeSocket.instances.find((socket) => socket.url.includes("/ws/speech/live/v2/v2-orphan"));
    expect(orphan?.readyState).toBe(3);
    expect(orphan?.sent).toEqual([]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", sessionId: "v2-1" });
    expect(fetchMock.mock.calls.some(([url]) => String(url).includes("/api/speech/live/v2/sessions/"))).toBe(false);
  });

  it("stays on v1 when the host advertises no usable v2 descriptor, and shows a v2 refusal as an error without falling back", async () => {
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    const v1Only = vi.fn(async (url: string) => {
      // An older host has no v2 route at all.
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json({ error: "not_found" }, 404);
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
      if (url.endsWith("/api/speech/live/sessions")) return json(startedResponse("v1-1", "composable_pipeline"), 201);
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", v1Only);
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 1, sessionId: "v1-1" });
    expect(v1Only.mock.calls.some(([url]) => String(url).includes("/v2/sessions"))).toBe(false);
    await stopLiveVoiceSession();

    resetLiveVoiceCapabilitiesForTest();
    const refused = vi.fn(async (url: string) => {
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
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

  it("starts on the thread the person opened while the wire was still being negotiated, and never on the one they left", async () => {
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    const starts: string[] = [];
    let releaseCapabilities: () => void = () => {};
    const capabilitiesHeld = new Promise<void>((resolve) => (releaseCapabilities = resolve));
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
      if (url.endsWith("/api/speech/live/capabilities")) {
        await capabilitiesHeld;
        return json(capabilitiesWith("composable_pipeline"));
      }
      if (url.endsWith("/api/speech/live/v2/sessions")) {
        starts.push((JSON.parse(String(init?.body)) as { targetRef: string }).targetRef);
        return json(started, 201);
      }
      if (url.endsWith("/api/speech/live/sessions")) {
        starts.push("v1");
        return json(startedResponse("v1-1", "composable_pipeline"), 201);
      }
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", fetchMock);
    void startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    await flushPromises();
    // The host has not said yet which wire it speaks: the snapshot still shows the default.
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "connecting", protocol: 1, activeThreadId: "thr-1" });
    expect(followLiveVoiceThread("thr-2", "Thread two")).toBe(true);
    releaseCapabilities();
    for (let i = 0; i < 6; i += 1) await flushPromises();
    // One start, on the thread the screen names. The attempt for thr-1 never reached the host.
    expect(starts).toEqual(["thread:thr-2"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, sessionId: "v2-1", activeThreadId: "thr-2", targetMode: "follow", state: "listening" });
  });

  it("restarts on the opened thread when a follow cannot reach the host, honours retry-after, and refuses Gemini on a host without it", async () => {
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    const starts: string[] = [];
    let holdFirst: Promise<void> | null = new Promise<void>(() => {});
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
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

// @vitest-environment jsdom
// Live v2 binding on web: canonical targets, the Codex hold on v1, and scope changes (select_scope) that wait for the
// host's acknowledged revision before any other control goes out.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLiveTimeline, reduceLiveTimeline, type LiveTimeline } from "@goat2/client/live-transcript";
import { resetLiveVoiceCapabilitiesForTest } from "./liveVoiceCapabilities.ts";
import { DEFAULT_LIVE_VOICE_PREFERENCES, LIVE_V2_SWITCH_STORAGE_KEY, writeLiveVoicePreferences } from "./liveVoicePreferences.ts";
import {
  followLiveVoiceThread,
  getLiveVoiceSnapshot,
  registerLiveVoiceWorkspaceBridge,
  startLiveVoiceSession,
  stopLiveVoiceSession,
  triggerLiveVoiceBargeIn,
} from "./liveVoiceSession.ts";
import { FakeSocket } from "./voiceTestFakes.ts";
import { LiveV2Channel, liveV2TargetRef, parseLiveV2Capabilities, pickLiveV2Transport, type LiveV2Effect } from "./liveVoiceV2.ts";

const descriptor = { transports: ["openai_webrtc", "local_stt"], providers: ["openai", "local"], canType: false, canSaveSummary: false, workScopes: [], playbackFeedback: false, observations: [] };
const frame = (seq: number, payload: object, extra: object = {}) => JSON.stringify({ v: 2, sessionId: "s1", epoch: "e1", seq, scopeRevision: 1, payload, ...extra });
const caption = (rev: number, op: string, text: string) => ({ kind: "caption", turnId: "t1", role: "assistant", segmentId: "seg1", utteranceId: "u1", outputGeneration: "g1", rev, op, text });

describe("Live v2 targets", () => {
  const threeRoutes = { ...descriptor, transports: ["openai_webrtc", "gemini_pcm", "local_stt"], providers: ["openai", "gemini", "local"] };
  it("keeps an explicit preference on its own provider and never switches provider by itself", () => {
    // A browser that opted every route into v2 ("1"); the default holds OpenAI on v1 (liveVoiceV2Scope.test.ts).
    localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "1");
    const caps = parseLiveV2Capabilities(threeRoutes);
    expect(pickLiveV2Transport("byok_realtime", caps)).toBe("openai_webrtc");
    expect(pickLiveV2Transport("composable_pipeline", caps)).toBe("local_stt");
    // Codex is not offered on v2 by this host: an explicit Codex preference stays on v1.
    expect(pickLiveV2Transport("codex_webrtc_v3_byos", caps)).toBeNull();
    expect(pickLiveV2Transport("auto", caps)).toBe("openai_webrtc");
    expect(pickLiveV2Transport("auto", parseLiveV2Capabilities({ ...threeRoutes, transports: ["local_stt", "gemini_pcm"] }))).toBe("local_stt");
    expect(pickLiveV2Transport("auto", parseLiveV2Capabilities({ ...threeRoutes, unavailableReason: "overloaded" }))).toBeNull();
    expect(pickLiveV2Transport("auto", null)).toBeNull();
    localStorage.removeItem(LIVE_V2_SWITCH_STORAGE_KEY);
  });

  it("keeps the Codex and OpenAI routes on v1 unless this browser opted in, and never trades them for another provider", () => {
    const codexFirst = parseLiveV2Capabilities({ ...descriptor, transports: ["codex_webrtc", "openai_webrtc", "local_stt"] });
    try {
      localStorage.removeItem(LIVE_V2_SWITCH_STORAGE_KEY);
      // Default: auto's first route is Codex, which stays on v1 (null), not OpenAI on v2.
      expect(pickLiveV2Transport("auto", codexFirst)).toBeNull();
      expect(pickLiveV2Transport("codex_webrtc_v3_byos", codexFirst)).toBeNull();
      // OpenAI too: v2 turns its sends into host jobs this page cannot approve yet.
      expect(pickLiveV2Transport("byok_realtime", codexFirst)).toBeNull();
      expect(pickLiveV2Transport("auto", parseLiveV2Capabilities({ ...descriptor, transports: ["openai_webrtc", "local_stt"] }))).toBeNull();
      expect(pickLiveV2Transport("composable_pipeline", codexFirst)).toBe("local_stt");
      expect(pickLiveV2Transport("gemini_live", parseLiveV2Capabilities({ ...descriptor, transports: ["gemini_pcm"] }))).toBe("gemini_pcm");
      localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "1");
      expect(pickLiveV2Transport("auto", codexFirst)).toBe("codex_webrtc");
      expect(pickLiveV2Transport("codex_webrtc_v3_byos", codexFirst)).toBe("codex_webrtc");
      expect(pickLiveV2Transport("byok_realtime", codexFirst)).toBe("openai_webrtc");
      // The kill switch wins over everything.
      localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "0");
      expect(pickLiveV2Transport("composable_pipeline", codexFirst)).toBeNull();
    } finally {
      localStorage.removeItem(LIVE_V2_SWITCH_STORAGE_KEY);
    }
  });

  it("names the target in the host's canonical forms", () => {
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
  });
});

describe("Live v2 scope change (select_scope)", () => {
  type Sent = { kind: string; scopeRevision: number; args: Record<string, unknown> };
  function moving(workScopes: string[] = ["thread"], socket = { open: true }) {
    const settledMoves: number[] = [];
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
        send: (text) => socket.open && (sent.push(JSON.parse(text) as Sent), true),
        dispatch: (event) => (timeline = reduceLiveTimeline(timeline, event)),
        getTimeline: () => timeline,
        now: () => 0,
        onEffect: (effect) => effects.push(effect),
        onScopeSettled: () => settledMoves.push(sent.length),
      },
    );
    return { ch, sent, effects, settledMoves };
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
    // A proposal for the old target is refused at once: once moved, the host would refuse it.
    expect(c.ch.deliver("provider_event", { type: "tool_proposal", callId: "c-old", targetRef: "thread:a", goal: "old" }, lost)).toBe("refused");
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
    expect(lost).not.toHaveBeenCalled(); // refused at once: the caller reports it, the channel never settles it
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

  it("restarts when the next move cannot be sent, instead of releasing controls to a target nobody chose", () => {
    const socket = { open: true };
    const c = moving(["thread"], socket);
    c.ch.selectScope("thread:b");
    c.ch.selectScope("thread:c");
    const held = vi.fn();
    c.ch.deliver("typed_input", { text: "for c" }, held);
    socket.open = false;
    c.ch.receive(acknowledged(1, 2));
    expect(c.effects).toEqual([{ kind: "scope_refused" }]);
    expect(held).toHaveBeenCalledWith(false);
    expect(c.sent.map((f) => f.kind)).toEqual(["select_scope"]);
    expect(c.settledMoves).toEqual([]);
  });

  it("tells its owner once a move has settled, after what it held went out, so events kept elsewhere can follow", () => {
    const c = moving();
    c.ch.selectScope("thread:b");
    c.ch.control("typed_input", { text: "held" });
    c.ch.receive(acknowledged(1, 2));
    expect(c.settledMoves).toEqual([3 - 1]);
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

describe("a running v2 call on a moving target (v2 host)", () => {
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

  // What the landed host sends (realtime/{http,v2}.rs at c4cd423907): discovery is media only, a start answers at
  // scope revision 1, and the local owner's thread scope gets work and thread reads.
  const liveV2 = { transports: ["local_stt"], providers: ["local"], canType: false, canSaveSummary: false, workScopes: [], playbackFeedback: false, observations: [] };
  const started = { sessionId: "v2-1", epoch: "e1", scopeRevision: 1, acceptedFeatures: { canType: false, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: ["thread"] }, media: { kind: "local_stt", format: "pcm16", sampleRateHz: 16000 }, expiresAt: 1_800_000_000_000 };
  const hostFrame = (seq: number, payload: object, extra: object = {}) => ({ v: 2, sessionId: "v2-1", epoch: "e1", seq, scopeRevision: 1, payload, ...extra });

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
        if (url.endsWith("/api/speech/live/sessions")) return json({ sessionId: "v1-1", mode: "thread_live", transport: "composable_pipeline", state: "listening", turnId: 1, voices: ["marin"], authPolicy: "local_only", consumerOauthProxyingAllowed: false }, 201);
        if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
        return json({ ok: true });
      }),
    );
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, state: "listening", targetMode: "follow" });
    return { starts, socket: FakeSocket.instances.at(-1)! };
  }
  const kinds = (socket: FakeSocket) => socket.controls().map((control) => (control as unknown as { kind: string; scopeRevision: number }).kind);

  it("restarts on the v1 wire when the person follows into a bot's chat, which the host never binds as a thread", async () => {
    const unregister = registerLiveVoiceWorkspaceBridge({
      getContextSource: (input) => ({
        mode: input.mode,
        activeThreadId: input.threadId,
        activeBotId: null,
        activeBotName: null,
        client: { getSnapshot: () => ({ state: { cards: { "thr-1": { id: "thr-1", kind: "user" }, "bot-chat": { id: "bot-chat", kind: "bot", botId: "main" } }, threads: {}, bots: {} } }) } as never,
      }),
      dispatchConfirmedMessage: vi.fn(async () => ({ ok: true as const })),
    });
    try {
      const { starts, socket } = await startMovableCall();
      const v1Starts = () => (fetch as unknown as { mock: { calls: unknown[][] } }).mock.calls.filter(([url]) => String(url).endsWith("/api/speech/live/sessions")).length;
      expect(followLiveVoiceThread("bot-chat", "GOAT")).toBe(true);
      for (let i = 0; i < 6; i += 1) await flushPromises();
      // Before the fix the call sent select_scope "thread:bot-chat", which the host answers by ending it (revoked).
      expect(kinds(socket)).not.toContain("select_scope");
      expect(starts).toEqual(["thread:thr-1"]);
      expect(v1Starts()).toBe(1);
      expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 1, activeThreadId: "bot-chat" });
    } finally {
      unregister();
    }
  });

  it("ends a v2 call that carries no traffic soon after the kill switch is set", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    try {
      const { socket } = await startMovableCall();
      localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "0");
      vi.advanceTimersByTime(2_100);
      expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "transport_unavailable" });
      expect(kinds(socket)).toEqual([]);
    } finally {
      vi.useRealTimers();
    }
  });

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
});

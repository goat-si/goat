// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLiveTimeline, reduceLiveTimeline, type LiveTimeline } from "@goat2/client/live-transcript";
import { liveV2Usable, resetLiveVoiceCapabilitiesForTest } from "./liveVoiceCapabilities.ts";
import { DEFAULT_LIVE_VOICE_PREFERENCES, LIVE_V2_SWITCH_STORAGE_KEY, writeLiveVoicePreferences } from "./liveVoicePreferences.ts";
import { followLiveVoiceThread, getLiveVoiceSnapshot, registerLiveVoiceWorkspaceBridge, startLiveVoiceSession, stopLiveVoiceSession, triggerLiveVoiceBargeIn } from "./liveVoiceSession.ts";
import { FakeSocket } from "./voiceTestFakes.ts";
import { rowIsInCurrentScope, sendLiveVoiceCorrection } from "./liveVoiceCorrection.ts";
import { addLiveMarker, dispatchLiveTimeline, getLiveTimelineItems, liveTimelineNow, resetLiveTimeline, rolloverLiveTimeline } from "./liveVoiceTimeline.ts";
import { evaluateLiveVoiceToolCall } from "./liveVoiceTools.ts";
import { readLiveVoiceThreadPreview, recentLiveVoiceTargets } from "./liveVoicePanelData.ts";
import { liveBotSwitchTarget } from "./liveVoiceHeaderTarget.ts";
import { liveTargetIsRemote } from "./liveVoiceV2Binding.ts";
import { LiveV2Channel, liveV2TargetRef, parseLiveV2Capabilities, pickLiveV2Transport, type LiveV2Effect } from "./liveVoiceV2.ts";
import { LiveV2ProviderQueue } from "./liveVoiceV2ProviderQueue.ts";

const descriptor = { transports: ["openai_webrtc", "local_stt"], providers: ["openai", "local"], canType: false, canSaveSummary: false, workScopes: [], playbackFeedback: false, observations: [] };
const frame = (seq: number, payload: object, extra: object = {}) => JSON.stringify({ v: 2, sessionId: "s1", epoch: "e1", seq, scopeRevision: 1, payload, ...extra });
const caption = (rev: number, op: string, text: string) => ({ kind: "caption", turnId: "t1", role: "assistant", segmentId: "seg1", utteranceId: "u1", outputGeneration: "g1", rev, op, text });
const emptySnapPayload = (throughSeq: number) => ({ kind: "snapshot", throughSeq, activeSegments: [], recentFinals: [], generations: [], jobs: [], notices: [] });
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const flushPromises = async (rounds = 1) => { for (let i = 0; i < 20 * rounds; i += 1) await Promise.resolve(); };
const capabilitiesWith = (transport: string) => ({ consumerOauthProxyingAllowed: false, modes: ["thread_live", "bot_live"], transports: [{ transport, available: true, authPolicy: "local_only", byokProviders: [], voices: ["marin"] }], activeSessionCount: 0, maxConcurrentSessions: 4 });
const makeV1Started = (mode = "thread_live") => ({ sessionId: "v1-1", mode, transport: "composable_pipeline", state: "listening", turnId: 1, voices: ["marin"], authPolicy: "local_only", consumerOauthProxyingAllowed: false });
const makeClient = (cards: Record<string, unknown>, bots: Record<string, unknown> = {}) => ({ getSnapshot: () => ({ state: { cards, threads: {}, bots } }) }) as never;
const setTransport = (liveTransport: (typeof DEFAULT_LIVE_VOICE_PREFERENCES)["liveTransport"]) => writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport });

describe("Live v2 targets", () => {
  const threeRoutes = { ...descriptor, transports: ["openai_webrtc", "gemini_pcm", "local_stt"], providers: ["openai", "gemini", "local"] };

  it("counts a host as offering Live on v2 only through a route this browser may use", () => {
    const codexOnly = parseLiveV2Capabilities({ ...descriptor, transports: ["codex_webrtc"], providers: ["codex"] });
    try {
      localStorage.removeItem(LIVE_V2_SWITCH_STORAGE_KEY);
      expect(liveV2Usable(codexOnly)).toBe(true);
      expect(liveV2Usable(parseLiveV2Capabilities({ ...descriptor, transports: ["gemini_pcm"], providers: ["gemini"] }))).toBe(true);
      localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "0");
      expect(liveV2Usable(codexOnly)).toBe(false);
    } finally {
      localStorage.removeItem(LIVE_V2_SWITCH_STORAGE_KEY);
    }
  });

  it("keeps an explicit preference on its own provider and never switches provider by itself", () => {
    const caps = parseLiveV2Capabilities(threeRoutes);
    for (const [pref, input, expected] of [
      ["byok_realtime", caps, "openai_webrtc"],
      ["composable_pipeline", caps, "local_stt"],
      ["codex_webrtc_v3_byos", caps, null],
      ["auto", caps, "openai_webrtc"],
      ["auto", parseLiveV2Capabilities({ ...threeRoutes, transports: ["local_stt", "gemini_pcm"] }), "local_stt"],
      ["auto", parseLiveV2Capabilities({ ...threeRoutes, unavailableReason: "overloaded" }), null],
      ["auto", null, null],
    ] as const) expect(pickLiveV2Transport(pref, input)).toBe(expected);
  });

  it("runs the Codex and OpenAI routes on v2 by default, whatever an older opt-in left behind, until the kill switch is set", () => {
    const codexFirst = parseLiveV2Capabilities({ ...descriptor, transports: ["codex_webrtc", "openai_webrtc", "local_stt"] });
    try {
      for (const stored of [null, "1"]) {
        if (stored === null) localStorage.removeItem(LIVE_V2_SWITCH_STORAGE_KEY);
        else localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, stored);
        expect(pickLiveV2Transport("auto", codexFirst)).toBe("codex_webrtc");
        expect(pickLiveV2Transport("codex_webrtc_v3_byos", codexFirst)).toBe("codex_webrtc");
        expect(pickLiveV2Transport("byok_realtime", codexFirst)).toBe("openai_webrtc");
        expect(pickLiveV2Transport("composable_pipeline", codexFirst)).toBe("local_stt");
      }
      localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "0");
      for (const pref of ["auto", "codex_webrtc_v3_byos", "byok_realtime", "composable_pipeline"] as const) expect(pickLiveV2Transport(pref, codexFirst)).toBeNull();
    } finally {
      localStorage.removeItem(LIVE_V2_SWITCH_STORAGE_KEY);
    }
  });

  it("names the target in the host's canonical forms", () => {
    for (const [mode, threadId, botId, botSession, expected] of [
      ["thread_live", "thr-1", null, undefined, "thread:thr-1"],
      ["bot_live", "bot-session", "main", "bot-session", "bot:main"],
      ["bot_live", null, "main", undefined, "bot:main"],
      ["bot_live", "tab-2", "main", "bot-session", "bot:main:thread:tab-2"],
      ["bot_live", "tab-2", "main", undefined, "bot:main:thread:tab-2"],
      ["bot_live", "thr-1", null, undefined, null],
      ["bot_live", "node-7:tab-2", "main", "bot-session", null],
    ] as const) expect(liveV2TargetRef(mode, threadId, botId, botSession)).toBe(expected);
  });
});

describe("Live v2 scope change (select_scope)", () => {
  type Sent = { kind: string; scopeRevision: number; args: Record<string, unknown> };
  function moving(workScopes: string[] = ["thread"], socket = { open: true }, afterMove: () => void = () => {}) {
    const settledMoves: number[] = [];
    let timeline: LiveTimeline = createLiveTimeline({ sessionId: "s1", epoch: "e1", scopeRevision: 1 });
    const sent: Sent[] = [];
    const effects: LiveV2Effect[] = [];
    const ch = new LiveV2Channel(
      { sessionId: "s1", epoch: "e1", scopeRevision: 1, targetRef: "thread:a", acceptedFeatures: { canType: true, canSaveSummary: false, workScopes: workScopes as never, playbackFeedback: false, observations: ["thread"] } },
      {
        send: (text) => socket.open && (sent.push(JSON.parse(text) as Sent), true),
        dispatch: (event) => (timeline = reduceLiveTimeline(timeline, event)),
        getTimeline: () => timeline,
        now: () => 0,
        onEffect: (effect) => effects.push(effect),
        onScopeSettled: () => { settledMoves.push(sent.length); afterMove(); },
      },
    );
    return { ch, sent, effects, settledMoves };
  }
  const acknowledged = (seq: number, revision: number) => frame(seq, emptySnapPayload(seq), { scopeRevision: revision });

  it("holds every control until the host acknowledges the new revision, then sends it stamped with that revision", () => {
    const c = moving();
    expect(c.ch.selectScope("thread:b")).toBe(true);
    expect(c.sent).toEqual([expect.objectContaining({ kind: "select_scope", scopeRevision: 1, args: { targetRef: "thread:b" } })]);
    expect(c.ch.target).toBe("thread:b");
    expect(c.ch.control("typed_input", { text: "그 스레드도 봐줘" })).toBe(true);
    expect(c.ch.control("interrupt", { outputGeneration: "g1" })).toBe(true);
    expect(c.ch.control("decide", { requestId: "req-old", approve: false })).toBe(true);
    const lost = vi.fn();
    const kept = vi.fn();
    expect(c.ch.deliver("provider_event", { type: "tool_proposal", callId: "c-old", targetRef: "thread:a", goal: "old" }, lost)).toBe("refused");
    expect(c.ch.deliver("provider_event", { type: "tool_proposal", callId: "c-new", targetRef: "thread:b", goal: "new" }, kept)).toBe("held");
    expect(c.ch.receive(frame(1, caption(1, "append", "still the old scope ")))).toBe(true);
    expect(c.sent).toHaveLength(1);
    expect(lost).not.toHaveBeenCalled();

    expect(c.ch.receive(acknowledged(2, 2))).toBe(true);
    expect(c.ch.switching).toBe(false);
    expect(c.sent.slice(1).map((f) => [f.kind, f.scopeRevision])).toEqual([["typed_input", 2], ["interrupt", 2], ["provider_event", 2]]);
    expect(c.sent.at(-1)?.args).toMatchObject({ callId: "c-new", targetRef: "thread:b" });
    expect(lost).not.toHaveBeenCalled();
    expect(kept).toHaveBeenCalledWith(true);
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
    expect(c.sent.map((f) => [f.kind, f.scopeRevision, f.args["targetRef"]])).toEqual([["select_scope", 1, "thread:b"], ["select_scope", 2, "thread:c"]]);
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
    expect(c.settledMoves).toEqual([2]);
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

  it.each(["acknowledged", "torn down"] as const)("settles each of 65 provider events of a move exactly once when it is %s, in order", (end) => {
    const queue = new LiveV2ProviderQueue();
    const c = moving(["thread"], { open: true }, () => queue.flush(c.ch));
    const settled = new Map<string, boolean[]>();
    c.ch.selectScope("thread:b");
    for (let i = 0; i < 65; i += 1) {
      const id = "u" + i;
      expect(queue.send(c.ch, { type: "speech_start", itemId: id }, (delivered) => settled.set(id, [...(settled.get(id) ?? []), delivered]))).toBe(true);
    }
    expect(c.sent.map((f) => f.kind)).toEqual(["select_scope"]);
    if (end === "acknowledged") {
      c.ch.receive(acknowledged(1, 2));
      expect(c.sent.slice(1).map((f) => [f.scopeRevision, f.args["itemId"]])).toEqual(Array.from({ length: 65 }, (_, i) => [2, "u" + i]));
    } else {
      c.ch.abandonScopeSwitch();
      queue.clear();
      expect(c.sent).toHaveLength(1);
    }
    expect([...settled.values()]).toEqual(Array.from({ length: 65 }, () => [end === "acknowledged"]));
  });

  it("proposes work only for the bound target of a session that may propose there", () => {
    const owner = moving();
    expect(owner.ch.canPropose("thread:a")).toBe(true);
    expect(owner.ch.canPropose("thread:b")).toBe(false);
    owner.ch.selectScope("thread:b");
    expect(owner.ch.canPropose("thread:b")).toBe(true);
    expect(owner.ch.canPropose("thread:a")).toBe(false);
    expect(moving([]).ch.canPropose("thread:a")).toBe(false);
    expect(moving(["thread"]).ch.canPropose("bot:main")).toBe(false);
  });
});

describe("a running v2 call on a moving target (v2 host)", () => {
  const remoteKey = ':remote:["node-7","peer-raw"]';
  const remoteBotKey = ':remote:["hub-1","hub-chat"]';
  const cards = {
    "thr-1": { id: "thr-1", kind: "user" }, "thr-2": { id: "thr-2", kind: "user" }, "thr-3": { id: "thr-3", kind: "user" },
    "bot-chat": { id: "bot-chat", kind: "bot", botId: "main" },
    "peer-thr": { id: "peer-thr", kind: "user", machine: { nodeId: "node-7", name: "studio" } },
    [remoteKey]: { id: "peer-raw", kind: "user", machine: { nodeId: "node-7", name: "studio" } },
    [remoteBotKey]: { id: "hub-chat", kind: "bot", botId: "hub-main", machine: { nodeId: "hub-1", name: "hub" } },
  };
  const liveV2 = { transports: ["local_stt"], providers: ["local"], canType: false, canSaveSummary: false, workScopes: [], playbackFeedback: false, observations: [] };
  const started = { sessionId: "v2-1", epoch: "e1", scopeRevision: 1, acceptedFeatures: { canType: false, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: ["thread"] }, media: { kind: "local_stt", format: "pcm16", sampleRateHz: 16000 }, expiresAt: 1_800_000_000_000 };
  const hostFrame = (seq: number, payload: object, extra: object = {}) => ({ v: 2, sessionId: "v2-1", epoch: "e1", seq, scopeRevision: 1, payload, ...extra });
  const kinds = (socket: FakeSocket) => socket.controls().map((c) => (c as unknown as { kind: string }).kind);

  let unregister: () => void = () => {};
  const registerBridge = (overrideCards: Record<string, unknown> = cards, bots: Record<string, unknown> = {}) =>
    registerLiveVoiceWorkspaceBridge({
      getContextSource: (input) => ({ mode: input.mode, activeThreadId: input.threadId, activeBotId: input.botId, activeBotName: null, client: makeClient(overrideCards, bots) }),
      dispatchConfirmedMessage: vi.fn(async () => ({ ok: true as const })),
    });

  function stubScopeFetch(opts: { v2Caps?: object; v1Transport?: string; onV2Session?: (init?: RequestInit) => Response; onV1Session?: () => Response; onUrl?: (url: string) => void } = {}) {
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      opts.onUrl?.(url);
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json(opts.v2Caps ?? liveV2);
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith(opts.v1Transport ?? "composable_pipeline"));
      if (url.endsWith("/api/speech/live/v2/sessions")) return opts.onV2Session ? opts.onV2Session(init) : json(started, 201);
      if (url.endsWith("/api/speech/live/sessions")) return opts.onV1Session ? opts.onV1Session() : json(makeV1Started(), 201);
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", fetchMock);
    return fetchMock;
  }

  beforeEach(() => {
    localStorage.clear();
    resetLiveVoiceCapabilitiesForTest();
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
    FakeSocket.instances = [];
    vi.stubGlobal("WebSocket", FakeSocket);
    unregister = registerBridge();
  });
  afterEach(async () => {
    await stopLiveVoiceSession();
    unregister();
    vi.unstubAllGlobals();
    delete (window as { goat2Host?: unknown }).goat2Host;
    localStorage.clear();
  });

  async function startMovableCall(preference: "composable_pipeline" | "gemini_live" = "composable_pipeline", transport = "local_stt", canType = false) {
    setTransport(preference);
    const media = transport === "gemini_pcm" ? { kind: "gemini_pcm", format: "pcm16", sampleRateHz: 24_000 } : started.media;
    const starts: string[] = [];
    stubScopeFetch({
      v2Caps: { ...liveV2, transports: [transport], providers: [transport === "gemini_pcm" ? "gemini" : "local"] },
      onV2Session: (init) => {
        starts.push((JSON.parse(String(init?.body)) as { targetRef: string }).targetRef);
        return json({ ...started, acceptedFeatures: { ...started.acceptedFeatures, canType }, media, sessionId: "v2-" + starts.length }, 201);
      },
    });
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, state: "listening", targetMode: "follow" });
    return { starts, socket: FakeSocket.instances.at(-1)! };
  }

  it.each([
    ["an on-device call", "composable_pipeline", "local_stt"],
    ["a Gemini call (Gemini has no v1 route)", "gemini_live", "gemini_pcm"],
  ] as const)("restarts %s on v2 under the bot's target when the person follows into a bot's chat", async (_case, preference, transport) => {
    const { starts, socket } = await startMovableCall(preference, transport);
    expect(followLiveVoiceThread("bot-chat", "GOAT")).toBe(true);
    await flushPromises(6);
    expect(kinds(socket)).not.toContain("select_scope");
    expect(starts).toEqual(["thread:thr-1", "bot:main:thread:bot-chat"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, state: "listening", activeThreadId: "bot-chat", errorCause: null });
  });

  it.each([
    ["peer machine card", "peer-thr"],
    ["remote-keyed card", remoteKey],
  ])("ends a call that follows into a %s instead of binding a same-id local thread on v2", async (_label, target) => {
    const { starts, socket } = await startMovableCall();
    expect(followLiveVoiceThread(target, "On the studio")).toBe(true);
    await flushPromises(6);
    expect(kinds(socket)).not.toContain("select_scope");
    expect(starts).toEqual(["thread:thr-1"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "remote_machine" });
  });

  it.each([
    ["a thread another machine holds", { scopeKey: remoteKey, mode: "thread_live" as const, threadId: remoteKey }],
    ["a Hub bot's chat seen from a secondary", { scopeKey: remoteBotKey, mode: "bot_live" as const, threadId: remoteBotKey, botId: "hub-main" }],
  ])("never starts %s as a local v1 call this host cannot serve", async (_case, input) => {
    localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "0");
    setTransport("composable_pipeline");
    const posted: string[] = [];
    stubScopeFetch({ onUrl: (url) => posted.push(url), onV1Session: () => json(makeV1Started(input.mode), 201) });
    await startLiveVoiceSession(input);
    await flushPromises(6);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "remote_machine" });
    expect(posted.some((url) => url.endsWith("/api/speech/live/sessions"))).toBe(false);
  });

  it("offers no inline correction on v2, where the host replays the transcript on a scope change", async () => {
    const { socket } = await startMovableCall("composable_pipeline", "local_stt", true);
    expect(sendLiveVoiceCorrection("PR 4532 머지해줘")).toBe(false);
    expect(kinds(socket)).not.toContain("typed_input");
  });

  it("activates nothing once the kill switch is set while the start answer is read", async () => {
    localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "1");
    setTransport("byok_realtime");
    const setRemoteDescription = vi.fn(async () => {});
    vi.stubGlobal("RTCPeerConnection", class {
      ontrack: unknown = null;
      createDataChannel() { return { readyState: "connecting", close: vi.fn(), send: vi.fn(), onopen: null, onmessage: null }; }
      addTrack = vi.fn(); createOffer = vi.fn(async () => ({ type: "offer", sdp: "v=0\r\na=offer\r\n" }));
      setLocalDescription = vi.fn(async () => {}); setRemoteDescription = setRemoteDescription; close = vi.fn();
    });
    const track = { stop: vi.fn(), enabled: true };
    Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: { getUserMedia: vi.fn(async () => ({ getAudioTracks: () => [track], getTracks: () => [track] })) } });
    const openaiStarted = { ...started, acceptedFeatures: { ...started.acceptedFeatures }, media: { kind: "openai_webrtc", answer: "v=0\r\na=answer\r\n" } };
    const fetchMock = stubScopeFetch({
      v2Caps: { ...liveV2, transports: ["openai_webrtc"], providers: ["openai"] },
      v1Transport: "byok_realtime",
      onV2Session: () => Object.assign(json(openaiStarted, 201), { json: async () => (localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "0"), openaiStarted) }),
    });
    try {
      await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
      await flushPromises(6);
      expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "transport_unavailable" });
      expect(setRemoteDescription).not.toHaveBeenCalled();
      expect(FakeSocket.instances).toHaveLength(0);
      expect(fetchMock.mock.calls.some(([url, init]) => String(url).endsWith("/api/speech/live/v2/sessions/v2-1/stop") && init?.method === "POST")).toBe(true);
    } finally {
      delete (navigator as { mediaDevices?: unknown }).mediaDevices;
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
    await triggerLiveVoiceBargeIn();
    expect(kinds(socket)).toEqual(["select_scope"]);
    socket.emit(hostFrame(2, emptySnapPayload(2), { scopeRevision: 2 }));
    expect(socket.controls().at(-1)).toMatchObject({ kind: "interrupt", scopeRevision: 2, args: { outputGeneration: "g1" } });
    expect(getLiveVoiceSnapshot()).toMatchObject({ noticeCause: null, sessionId: "v2-1", activeThreadId: "thr-2" });
    expect(starts).toEqual(["thread:thr-1"]);
  });

  it("starts a new session on the opened thread when the host refuses the move or never answers it", async () => {
    const { starts, socket } = await startMovableCall();
    expect(followLiveVoiceThread("thr-2", "Thread two")).toBe(true);
    socket.emit(hostFrame(1, { kind: "error", code: "not_allowed", recoverable: true }));
    await flushPromises(6);
    expect(starts).toEqual(["thread:thr-1", "thread:thr-2"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", sessionId: "v2-2", activeThreadId: "thr-2", noticeCause: null, targetMode: "follow" });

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
    await flushPromises(6);
    expect(starts).toEqual(["thread:thr-1", "thread:thr-2", "thread:thr-3"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", activeThreadId: "thr-3" });
  });

  it("starts Bot Live on the bot's canonical target: the bot for its default chat, the tab for another chat", async () => {
    setTransport("composable_pipeline");
    const starts: string[] = [];
    const unregisterBot = registerBridge({}, { main: { botId: "main", sessionThreadId: "bot-session" } });
    stubScopeFetch({
      onV2Session: (init) => {
        starts.push((JSON.parse(String(init?.body)) as { targetRef: string }).targetRef);
        return json({ ...started, acceptedFeatures: { ...started.acceptedFeatures, workScopes: ["bot"] } }, 201);
      },
    });
    try {
      await startLiveVoiceSession({ scopeKey: "bot-session", mode: "bot_live", threadId: "bot-session", botId: "main", botName: "GOAT" });
      expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, state: "listening" });
      await startLiveVoiceSession({ scopeKey: "tab-2", mode: "bot_live", threadId: "tab-2", botId: "main", botName: "GOAT" });
      await startLiveVoiceSession({ scopeKey: "bot:main", mode: "bot_live", botId: "main", botName: "GOAT" });
      expect(starts).toEqual(["bot:main", "bot:main:thread:tab-2", "bot:main"]);
    } finally {
      unregisterBot();
    }
  });
});

describe("which transcript rows a correction may come from", () => {
  afterEach(() => resetLiveTimeline());

  it("only rows that first appeared in the current scope generation, however they are placed or timed", () => {
    resetLiveTimeline();
    const at = liveTimelineNow();
    dispatchLiveTimeline({ kind: "speech_start", role: "user", itemId: "early", atMs: at });
    addLiveMarker("target_changed", "B");
    for (let i = 0; i < 205; i += 1) dispatchLiveTimeline({ kind: "transcript", role: "assistant", itemId: "a" + i, mode: "final", text: "줄 " + i, atMs: at });
    dispatchLiveTimeline({ kind: "transcript", role: "user", itemId: "early", mode: "final", text: "A에서 한 말", sourceKind: "audio", atMs: at });
    dispatchLiveTimeline({ kind: "transcript", role: "user", itemId: "late", mode: "final", text: "B에서 한 말", sourceKind: "audio", atMs: at });
    const early = getLiveTimelineItems().find((item) => item.kind === "utterance" && item.text === "A에서 한 말");
    const late = getLiveTimelineItems().find((item) => item.kind === "utterance" && item.text === "B에서 한 말");
    expect(getLiveTimelineItems().some((item) => item.kind === "marker")).toBe(false);
    expect(early && rowIsInCurrentScope(early.id)).toBe(false);
    expect(late && rowIsInCurrentScope(late.id)).toBe(true);
    rolloverLiveTimeline();
    expect(getLiveTimelineItems().filter((item) => rowIsInCurrentScope(item.id))).toEqual([]);
  });

  it("keeps the scope generation of an open reservation through any number of later rows", () => {
    resetLiveTimeline();
    const at = liveTimelineNow();
    dispatchLiveTimeline({ kind: "speech_start", role: "user", itemId: "early", atMs: at });
    addLiveMarker("target_changed", "B");
    for (let i = 0; i < 1_001; i += 1) {
      dispatchLiveTimeline({ kind: "activity", activity: { kind: "activity", id: "card-" + i, revision: 1, activity: "thread_read", state: "done", title: { key: "liveVoiceOrb.cardThreadRead" }, startedAtMs: at } as never });
    }
    dispatchLiveTimeline({ kind: "transcript", role: "user", itemId: "early", mode: "final", text: "A에서 한 말", sourceKind: "audio", atMs: at + 1 });
    const early = getLiveTimelineItems().find((item) => item.kind === "utterance" && item.text === "A에서 한 말");
    expect(early).toBeDefined();
    expect(rowIsInCurrentScope(early!.id)).toBe(false);
  });
});

describe("Live > switch to the bot", () => {
  it("names a Hub bot's chat under its machine key, so the call is recognized as remote", () => {
    const hub = liveBotSwitchTarget({ activeBotId: "goat", activeBotName: "GOAT", activeBotChatKey: ':remote:["hub-1","hub-chat"]' }, { botId: null, botName: null });
    expect(hub).toMatchObject({ scopeKey: ':remote:["hub-1","hub-chat"]', mode: "bot_live", botId: "goat", threadId: ':remote:["hub-1","hub-chat"]' });
    expect(liveTargetIsRemote(hub!)).toBe(true);
    expect(liveBotSwitchTarget({ activeBotId: "goat", activeBotName: "GOAT", activeBotChatKey: "bot-session" }, { botId: null, botName: null })).toMatchObject({ scopeKey: "bot-session", threadId: "bot-session" });
    expect(liveBotSwitchTarget(null, { botId: "goat", botName: null })).toMatchObject({ scopeKey: "bot:goat", botId: "goat" });
  });
});

describe("remote machine thread keys in menus, approvals, tools and previews", () => {
  const remote = ':remote:["node-a","x"]';
  const remoteClient = (remoteStatus = "running") =>
    makeClient({
      x: { id: "x", kind: "user", title: "Local x", status: "idle", lastActivityAt: "2026-12-17T01:00:00Z" },
      [remote]: { id: "x", kind: "user", title: "Studio x", status: remoteStatus, machine: { nodeId: "node-a", name: "Studio" }, lastActivityAt: "2026-12-17T02:00:00Z" },
    });

  it("recent threads keep a peer machine's thread under its machine key, never as a same-id thread of this host", () => {
    expect(recentLiveVoiceTargets(remoteClient())).toEqual([{ threadId: remote, title: "Studio x" }, { threadId: "x", title: "Local x" }]);
  });

  it("a proposal for a thread another machine holds keeps the machine key through approval", () => {
    const outcome = evaluateLiveVoiceToolCall("call-1", "steer_current_thread", JSON.stringify({ text: "PR 올려줘" }), { client: remoteClient("idle"), mode: "thread_live", activeThreadId: remote, activeBotId: null, activeBotName: null });
    expect(outcome).toMatchObject({ kind: "confirm", pending: { threadId: remote, machineName: "Studio" }, card: { target: { threadId: remote } } });
  });

  it("lists threads under keys that tell a peer machine's thread from a same-id local one", () => {
    const client = remoteClient();
    const outcome = evaluateLiveVoiceToolCall("call-2", "list_active_threads", "{}", { client, mode: "thread_live", activeThreadId: remote, activeBotId: null, activeBotName: null });
    expect(outcome.kind).toBe("output");
    const output = outcome.kind === "output" ? outcome.output : "";
    expect(output).toContain("id=" + remote);
    expect(output).toMatch(/\[ACTIVE\] id=:remote:/u);
    expect(outcome.card?.rows?.map((row) => row.threadId)).toEqual([remote, "x"]);
    const delegated = evaluateLiveVoiceToolCall("call-3", "delegate_to_thread", JSON.stringify({ threadId: remote, text: "테스트 돌려줘" }), { client, mode: "bot_live", activeThreadId: null, activeBotId: "goat", activeBotName: "GOAT" });
    expect(delegated).toMatchObject({ kind: "confirm", pending: { threadId: remote, machineName: "Studio" } });
  });

  it("opens a preview's thread under the key it was opened with", () => {
    expect(readLiveVoiceThreadPreview(remoteClient(), remote)).toMatchObject({ threadId: remote, title: "Studio x", machineName: "Studio" });
  });
});

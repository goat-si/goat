// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveV2ProviderEvent } from "@goat2/contracts-rs";
import { createLiveTimeline, reduceLiveTimeline, type LiveTimeline, type LiveTimelineEvent } from "@goat2/client/live-transcript";
import { createLiveToolApprovals, createLiveWebRtcOffer, type ByokDataChannelCallbacks } from "./liveVoiceByokChannel.ts";
import { wireByokDataChannel } from "./liveVoiceByokEvents.ts";
import { getLiveActivity, getLiveTimelineItems, resetLiveTimeline, rolloverLiveTimeline, upsertLiveActivity } from "./liveVoiceTimeline.ts";
import type { LiveVoiceToolCard } from "./liveVoiceContext.ts";
import { resetLiveVoiceCapabilitiesForTest } from "./liveVoiceCapabilities.ts";
import { DEFAULT_LIVE_VOICE_PREFERENCES, LIVE_V2_SWITCH_STORAGE_KEY, writeLiveVoicePreferences } from "./liveVoicePreferences.ts";
import { getLiveVoiceSnapshot, registerLiveVoiceWorkspaceBridge, sendLiveVoiceTypedInput, startLiveVoiceSession, stopLiveVoiceSession, triggerLiveVoiceBargeIn } from "./liveVoiceSession.ts";

const created = (id: string) => ({ type: "response.created", response: { id } });
const cancelled = (id: string) => ({ type: "response.done", response: { id, status: "cancelled" } });
const delta = (responseId: string, text: string, itemId = "item-" + responseId) => ({ type: "response.output_audio_transcript.delta", response_id: responseId, item_id: itemId, content_index: 0, delta: text });
const done = (responseId: string, text: string, itemId = "item-" + responseId) => ({ type: "response.output_audio_transcript.done", response_id: responseId, item_id: itemId, content_index: 0, transcript: text });
const toolCall = (callId: string, name: string, args: unknown) => ({ type: "response.function_call_arguments.done", call_id: callId, name, arguments: typeof args === "string" ? args : JSON.stringify(args) });
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const flushPromises = async () => { for (let i = 0; i < 20; i += 1) await Promise.resolve(); };
const capabilitiesWith = (transport: string) => ({ consumerOauthProxyingAllowed: false, modes: ["thread_live", "bot_live"], transports: [{ transport, available: true, authPolicy: "local_only", byokProviders: [], voices: ["marin"] }], activeSessionCount: 0, maxConcurrentSessions: 4 });

function stubPeerConnection(opts: { onAddTrack?: (t: { enabled: boolean }) => void; onDcSend?: (raw: string) => void; onDcMessage?: (fn: ((ev: MessageEvent) => void) | null) => void; offerSdp?: string } = {}) {
  vi.stubGlobal("RTCPeerConnection", class {
    ontrack: unknown = null;
    createDataChannel() {
      return {
        readyState: "open", close: vi.fn(), send: (data: string) => opts.onDcSend?.(data),
        set onopen(fn: (() => void) | null) { if (fn) fn(); },
        set onmessage(fn: ((ev: MessageEvent) => void) | null) { opts.onDcMessage?.(fn); },
      };
    }
    addTrack = vi.fn((track: { enabled: boolean }) => opts.onAddTrack?.(track));
    createOffer = vi.fn(async () => ({ type: "offer", sdp: opts.offerSdp ?? "v=0\r\na=offer\r\n" }));
    setLocalDescription = vi.fn(async () => {});
    setRemoteDescription = vi.fn(async () => {});
    close = vi.fn();
  });
}

function harness(options: { readonly forward?: boolean | "held" | "unbound"; readonly items?: ReadonlyArray<{ readonly role: "user" | "assistant"; readonly text: string }> } = {}) {
  const sent: Array<Record<string, unknown>> = [];
  let onMessage: ((ev: MessageEvent) => void) | null = null;
  const channel = { readyState: "open", send: (raw: string) => sent.push(JSON.parse(raw) as Record<string, unknown>), close: vi.fn(), set onopen(_fn: (() => void) | null) {}, set onmessage(fn: ((ev: MessageEvent) => void) | null) { onMessage = fn; } } as unknown as RTCDataChannel;
  let timeline: LiveTimeline = createLiveTimeline();
  let now = 0;
  const cancelledIds: string[] = [];
  const started: string[] = [];
  const cards: Array<{ callId: string; card: LiveVoiceToolCard; pending: boolean }> = [];
  const forwarded: LiveV2ProviderEvent[] = [];
  const held: Array<(delivered: boolean) => void> = [];
  const client = { getSnapshot: () => ({ state: { cards: { "thr-1": { id: "thr-1", kind: "coding", title: "Bundle check", status: "running", lastActivityAt: "2026-12-14T00:00:00Z" } }, threads: {} } }) };
  const callbacks: ByokDataChannelCallbacks = {
    isCurrent: () => true,
    getState: () => ({ state: "listening", activeThreadId: "thr-1", activeBotId: null, botName: null }),
    getAudioElement: () => null,
    getContextSource: (input) => ({ client: client as never, mode: input.mode, activeThreadId: input.threadId, activeBotId: null, activeBotName: null }),
    patchState: () => {},
    now: () => (now += 10),
    timeline: (event: LiveTimelineEvent) => { timeline = reduceLiveTimeline(timeline, event); },
    toolCard: (callId, card, pending) => cards.push({ callId, card, pending: pending !== null }),
    onReplyCancelled: (id) => { cancelledIds.push(id); timeline = reduceLiveTimeline(timeline, { kind: "barge_in", atMs: (now += 10) }); },
    onReplyStarted: (id) => started.push(id),
    onEndCallRequested: () => {},
    ...(options.forward ? {
      forward: (event: LiveV2ProviderEvent, settled?: (delivered: boolean) => void) => {
        forwarded.push(event);
        if (options.forward === "held") { if (settled) held.push(settled); } else settled?.(true);
        return true;
      },
      targetRefFor: (threadId: string) => (options.forward === "unbound" ? null : "thread:" + threadId),
    } : {}),
  };
  const handle = wireByokDataChannel(channel, "thread_live", () => options.items ?? [], callbacks);
  const fire = (payload: unknown) => onMessage?.({ data: typeof payload === "string" ? payload : JSON.stringify(payload) } as MessageEvent);
  const rows = () => timeline.items.filter((item) => item.kind === "utterance").map((item) => [item.role, item.text, item.state]);
  const createdItems = () => sent.filter((ev) => ev["type"] === "conversation.item.create").map((ev) => ev["item"] as { call_id?: string; output?: string });
  return { handle, fire, rows, sent, createdItems, cancelled: cancelledIds, started, cards, forwarded, held };
}

describe("OpenAI Realtime events channel", () => {
  it("on v2 leaves the instructions and the history to the host, and keeps sending both on v1", () => {
    const items = [{ role: "user" as const, text: "Earlier turn about the release" }];
    const session = (sent: Array<Record<string, unknown>>) => sent.find((ev) => ev["type"] === "session.update")?.["session"] as Record<string, unknown> | undefined;
    const v1 = harness({ items });
    expect(session(v1.sent)).toMatchObject({ instructions: expect.stringContaining("Thread Live"), tool_choice: "auto" });
    expect(v1.createdItems()).toHaveLength(1);
    const v2 = harness({ forward: true, items });
    expect(session(v2.sent)).toBeDefined();
    expect(session(v2.sent)).not.toHaveProperty("instructions");
    expect((session(v2.sent)?.["tools"] as unknown[]).length).toBeGreaterThan(0);
    expect(v2.createdItems()).toEqual([]);
  });

  it("keeps each speaker in one block when the person's late transcription arrives inside the reply", () => {
    const h = harness();
    h.fire({ type: "input_audio_buffer.speech_started", item_id: "u1" });
    h.fire(created("r1"));
    h.fire(delta("r1", "네"));
    h.fire({ type: "conversation.item.input_audio_transcription.delta", item_id: "u1", delta: "PR" });
    h.fire(delta("r1", ", 열게요."));
    h.fire({ type: "conversation.item.input_audio_transcription.completed", item_id: "u1", transcript: "PR 열어줘" });
    h.fire(done("r1", "네, 열게요."));
    expect(h.rows()).toEqual([["user", "PR 열어줘", "final"], ["assistant", "네, 열게요.", "final"]]);
    expect(h.started).toEqual(["r1"]);
  });

  it("ignores a late cancellation of an earlier reply once the next reply started", () => {
    const h = harness();
    h.fire(created("a")); h.fire(delta("a", "First reply "));
    h.fire(created("b")); h.fire(delta("b", "Second reply "));
    h.fire(cancelled("a"));
    expect(h.cancelled).toEqual([]);
    h.fire(delta("a", "late tail ")); h.fire(delta("b", "continues."));
    expect(h.rows()).toEqual([["assistant", "First reply", "streaming"], ["assistant", "Second reply continues.", "streaming"]]);
  });

  it("drops a reply's captions when its audio was cleared before any caption was shown", () => {
    const h = harness();
    h.fire(created("r1"));
    h.fire({ type: "output_audio_buffer.cleared", response_id: "r1" });
    expect(h.cancelled).toEqual(["r1"]);
    h.fire(delta("r1", "This was never heard. ")); h.fire(done("r1", "This was never heard."));
    expect(h.rows()).toEqual([]);
    h.fire(cancelled("r1"));
    expect(h.cancelled).toEqual(["r1"]);
    h.fire(created("r2")); h.fire(delta("r2", "Go ahead."));
    expect(h.rows()).toEqual([["assistant", "Go ahead.", "streaming"]]);
  });

  it("Stop speaking cancels the reply that is playing and refuses its tail", () => {
    const h = harness();
    expect(h.handle.cancelCurrentReply()).toBeNull();
    h.fire(created("r1")); h.fire(delta("r1", "A long answer "));
    expect(h.handle.cancelCurrentReply()).toBe("r1");
    expect(h.sent.map((ev) => ev["type"]).slice(-2)).toEqual(["response.cancel", "output_audio_buffer.clear"]);
    h.fire(delta("r1", "that keeps going")); h.fire(cancelled("r1"));
    expect(h.rows()).toEqual([["assistant", "A long answer", "streaming"]]);
    expect(h.cancelled).toEqual([]);
  });

  it("turns tool calls into cards: reads are done at once, a send waits for the person and is never sent by the channel", () => {
    const h = harness();
    h.fire(created("r1"));
    h.fire(toolCall("c1", "list_active_threads", {}));
    h.fire(toolCall("c2", "steer_current_thread", { text: "Attach the results to the PR" }));
    h.fire(toolCall("c3", "read_thread_status", "{not json"));
    expect(h.cards.map((e) => [e.callId, e.card.activity, e.card.state, e.pending])).toEqual([
      ["c1", "thread_search", "done", false],
      ["c2", "thread_send", "needs_approval", true],
      ["c3", "tool", "failed", false],
    ]);
    expect(h.createdItems().map((item) => item.call_id)).toEqual(["c1", "c3"]);
  });

  it("ignores frames that are not JSON objects", () => {
    const h = harness();
    for (const raw of ["not json", "[1,2,3]", "null"]) h.fire(raw);
    expect(h.rows()).toEqual([]);
    expect(h.cards).toEqual([]);
  });

  it("on the v2 wire forwards provider events to the host and proposes sends instead of holding them", () => {
    const h = harness({ forward: true });
    h.fire({ type: "input_audio_buffer.speech_started", item_id: "u1" });
    h.fire({ type: "input_audio_buffer.speech_stopped", item_id: "u1" });
    h.fire(created("r1")); h.fire(delta("r1", "네", "i1")); h.fire(done("r1", "네.", "i1"));
    h.fire(toolCall("c9", "steer_current_thread", { text: "Run the tests" }));
    expect(h.forwarded).toEqual([
      { type: "speech_start", itemId: "u1" },
      { type: "speech_end", itemId: "u1" },
      { type: "delta", itemId: "i1", role: "assistant", delta: "네", responseId: "r1" },
      { type: "final", itemId: "i1", role: "assistant", text: "네.", responseId: "r1" },
      { type: "tool_proposal", callId: "c9", targetRef: "thread:thr-1", goal: "Run the tests" },
    ]);
    expect(h.rows()).toEqual([]);
    expect(h.cards).toEqual([]);
    expect(h.createdItems()[0]?.output).toContain("waiting_for_on_screen_approval");
  });

  it("answers a proposal for a thread the v2 session is not bound to itself, instead of sending it to be refused", () => {
    const h = harness({ forward: "unbound" });
    h.fire(toolCall("c1", "steer_current_thread", { text: "Run the tests" }));
    expect(h.forwarded).toEqual([]);
    const item = h.createdItems()[0]!;
    expect(item).toMatchObject({ call_id: "c1" });
    expect(item.output).toContain("not_available_in_this_call");
    expect(item.output).not.toContain("waiting_for_on_screen_approval");
  });

  it("tells the model a proposal waits for approval only once the host took it, and that it did not arrive when it was lost", () => {
    const h = harness({ forward: "held" });
    h.fire(toolCall("c1", "steer_current_thread", { text: "Run the tests" }));
    h.fire(toolCall("c2", "steer_current_thread", { text: "Run the tests" }));
    expect(h.forwarded.map((e) => e.type)).toEqual(["tool_proposal", "tool_proposal"]);
    const outputs = () => h.createdItems().map((item) => `${item.call_id} ${item.output}`);
    expect(outputs()).toEqual([]);
    h.held[0]?.(true);
    expect(outputs()).toEqual([expect.stringMatching(/^c1 .*waiting_for_on_screen_approval/)]);
    h.held[1]?.(false);
    expect(outputs()[1]).toMatch(/^c2 .*not_connected/);
    expect(outputs()[1]).not.toContain("waiting_for_on_screen_approval");
  });
});

describe("on-screen approval of client tools", () => {
  const card = (thread = "Bundle check"): LiveVoiceToolCard => ({ activity: "thread_send", state: "needs_approval", title: { key: "liveVoiceOrb.approveSendTitle", params: { thread } }, target: { threadId: "thr-1", title: thread } });
  const pendingFor = (callId: string, text: string) => ({ callId, toolName: "steer_current_thread" as const, threadId: "thr-1", threadTitle: "Bundle check", machineName: null, text });
  function setup(dispatch: (threadId: string, text: string) => Promise<{ ok: boolean }>) {
    resetLiveTimeline();
    const sent: string[] = [];
    const channel = { readyState: "open", send: (raw: string) => sent.push(raw) } as unknown as RTCDataChannel;
    const state = { generation: "1:0", session: 1 };
    const approvals = createLiveToolApprovals({ generation: () => state.generation, session: () => state.session, channel: () => channel, binding: () => ({ mode: "thread_live", activeThreadId: "thr-1" }), dispatchMessage: dispatch });
    const show = (callId: string, text: string) => approvals.show(callId, card(), pendingFor(callId, text), null);
    return { approvals, sent, state, show };
  }
  const waitingCards = () => getLiveTimelineItems().filter((item) => item.kind === "activity" && item.state === "needs_approval");
  const cardId = (callId: string) => getLiveTimelineItems().findLast((item) => item.kind === "activity" && !/^h\d+:/.test(item.id) && item.id.endsWith(":" + callId))?.id ?? "";
  const revOf = (id: string) => getLiveActivity(id)?.revision ?? 0;

  it("never replaces the text on a card with a second proposal of the same call id, and a click counts only for the card it saw", async () => {
    const dispatch = vi.fn(async () => ({ ok: true }));
    const { approvals, show } = setup(dispatch);
    show("c1", "Attach the results to the PR");
    show("c1", "Delete the release branch");
    const id = cardId("c1");
    expect(getLiveActivity(id)?.approval?.text).toBe("Attach the results to the PR");
    expect(waitingCards()).toHaveLength(1);
    await approvals.approve(id, revOf(id) + 1);
    expect(dispatch).not.toHaveBeenCalled();
    await approvals.approve(id, revOf(id));
    expect(dispatch).toHaveBeenCalledTimes(1);
    expect(dispatch).toHaveBeenCalledWith("thr-1", "Attach the results to the PR");
  });

  it("refuses a repeated call id after its card left the transcript, and voids the request that can no longer be read", async () => {
    const dispatch = vi.fn(async () => ({ ok: true }));
    const { approvals, sent, show } = setup(dispatch);
    show("c1", "Attach the results to the PR");
    const id = cardId("c1");
    const revision = revOf(id);
    for (let i = 0; i < 205; i += 1) upsertLiveActivity("notice:" + i, { activity: "notice", state: "done", title: { key: "liveVoiceOrb.cardNoticeFinished", params: { thread: "t" + i } } });
    expect(getLiveActivity(id)).toBeNull();
    show("c1", "Delete the release branch");
    expect(waitingCards()).toEqual([]);
    show("c2", "Run the tests");
    const next = cardId("c2");
    expect(sent.some((raw) => raw.includes('"call_id":"c1"') && raw.includes("declined"))).toBe(true);
    await approvals.approve(id, revision);
    expect(dispatch).not.toHaveBeenCalled();
    await approvals.approve(next, revOf(next));
    expect(dispatch.mock.calls).toEqual([["thr-1", "Run the tests"]]);
  });

  it("records the outcome on the card but starts no reply when the bound thread changed while the message was sent", async () => {
    let finish: (value: { ok: boolean }) => void = () => {};
    const { approvals, sent, state, show } = setup(() => new Promise((resolve) => (finish = resolve)));
    show("c2", "Run the tests");
    const id = cardId("c2");
    const approving = approvals.approve(id, revOf(id));
    expect(getLiveActivity(id)?.state).toBe("running");
    state.generation = "1:1";
    finish({ ok: true });
    await approving;
    expect(getLiveActivity(id)?.state).toBe("done");
    expect(sent.filter((raw) => raw.includes("c2"))).toEqual([]);
  });

  it("settles a send that outlived its session on its own archived card, never on a new session's card with the same call id", async () => {
    let finish: (value: { ok: boolean }) => void = () => {};
    const { approvals, sent, state, show } = setup(() => new Promise((resolve) => (finish = resolve)));
    show("c1", "Run the tests");
    const first = cardId("c1");
    const approving = approvals.approve(first, revOf(first));
    rolloverLiveTimeline();
    state.session = 2;
    state.generation = "2:0";
    show("c1", "Delete the release branch");
    const second = cardId("c1");
    finish({ ok: true });
    await approving;
    expect(getLiveActivity(second)).toMatchObject({ state: "needs_approval", approval: { text: "Delete the release branch" } });
    expect(second).not.toBe(first);
    const archived = getLiveTimelineItems().find((item) => item.kind === "activity" && /^h\d+:/.test(item.id) && item.id.endsWith(":c1"));
    expect(archived).toMatchObject({ state: "done", title: { key: "liveVoiceOrb.sentTo" } });
    expect(sent.filter((raw) => raw.includes("function_call_output"))).toEqual([]);
  });
});

describe("microphone at the start of a WebRTC call", () => {
  it("reads the mute choice when the track is attached, so muting while the microphone opens sends no audio", async () => {
    const attached: boolean[] = [];
    stubPeerConnection({ onAddTrack: (track) => attached.push(track.enabled), offerSdp: "v=0" });
    try {
      let muted = false;
      let open: () => void = () => {};
      const track = { enabled: true, stop: () => {} };
      const stream = { getAudioTracks: () => [track], getTracks: () => [track] } as unknown as MediaStream;
      const offer = createLiveWebRtcOffer({ isMuted: () => muted, providerEvents: false, openMicrophone: () => new Promise((resolve) => (open = () => resolve(stream))), onRemoteStream: () => {}, onFailed: () => {} });
      muted = true;
      open();
      expect((await offer)?.sdpOffer).toBe("v=0");
      expect(attached).toEqual([false]);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("a v2 OpenAI call before the host's event socket is open (a browser that opted in)", () => {
  let dcOnMessage: ((ev: MessageEvent) => void) | null = null;
  let sentDc: string[] = [];
  const fireDc = (payload: Record<string, unknown>) => dcOnMessage?.({ data: JSON.stringify(payload) } as MessageEvent);

  class HeldSocket {
    static readonly OPEN = 1;
    static instances: HeldSocket[] = [];
    readyState = 0; binaryType = "blob"; sent: string[] = [];
    onopen: (() => void) | null = null; onclose: (() => void) | null = null; onerror: (() => void) | null = null; onmessage: unknown = null;
    readonly url: string;
    constructor(url: string) { this.url = url; HeldSocket.instances.push(this); }
    send(data: string) { this.sent.push(data); }
    close() { this.readyState = 3; }
    open() { this.readyState = 1; this.onopen?.(); }
    controls() { return this.sent.map((raw) => JSON.parse(raw) as { kind: string; args: Record<string, unknown> }); }
  }

  const liveV2 = { transports: ["openai_webrtc"], providers: ["openai"], canType: false, canSaveSummary: false, workScopes: [], playbackFeedback: false, observations: [] };
  const v2Started = { sessionId: "v2-1", epoch: "e1", scopeRevision: 1, acceptedFeatures: { canType: false, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: ["thread"] }, media: { kind: "openai_webrtc", answer: "v=0\r\na=answer\r\n" }, expiresAt: 4_000_000_000 };
  const typed = "이 말은 호스트를 거쳐야 해";
  let unregister: () => void = () => {};
  const targets: string[] = [];
  const card = (id: string, kind = "user") => ({ id, kind, title: "Thread " + id, status: "idle", lastActivityAt: "2026-12-14T00:00:00Z" });
  const dcOutputs = (callId: string) => sentDc.filter((raw) => raw.includes(callId) && raw.includes("function_call_output"));
  const hasProposal = (socket: HeldSocket) => socket.controls().some((c) => c.kind === "provider_event" && c.args["type"] === "tool_proposal");

  beforeEach(() => {
    localStorage.clear();
    localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "1");
    resetLiveVoiceCapabilitiesForTest();
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
    sentDc = [];
    dcOnMessage = null;
    stubPeerConnection({ onDcSend: (data) => sentDc.push(data), onDcMessage: (fn) => (dcOnMessage = fn) });
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      value: { getUserMedia: vi.fn(async () => { const track = { stop: vi.fn(), enabled: true }; return { getAudioTracks: () => [track], getTracks: () => [track] }; }) },
    });
  });
  afterEach(async () => {
    unregister();
    unregister = () => {};
    await stopLiveVoiceSession();
    vi.unstubAllGlobals();
    delete (window as { goat2Host?: unknown }).goat2Host;
    delete (navigator as { mediaDevices?: unknown }).mediaDevices;
    localStorage.clear();
  });

  async function startUntilSocket(options: { readonly bot?: boolean; readonly workScopes?: readonly string[] } = {}) {
    HeldSocket.instances = [];
    targets.length = 0;
    vi.stubGlobal("WebSocket", HeldSocket);
    const cards = { "thr-1": card("thr-1"), "bot-session": card("bot-session", "bot"), "thr-9": card("thr-9") };
    const bots = { main: { botId: "main", sessionThreadId: "bot-session" } };
    const threads = { "thr-1": { lines: [{ type: "item.completed", item: { type: "user_message", text: "Earlier turn about the release" } }] } };
    unregister = registerLiveVoiceWorkspaceBridge({
      getContextSource: (input) => ({ mode: input.mode, activeThreadId: input.threadId, activeBotId: input.botId, activeBotName: null, client: { getSnapshot: () => ({ state: { cards, threads, bots } }) } as never }),
      dispatchConfirmedMessage: vi.fn(async () => ({ ok: true })),
    });
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "byok_realtime" });
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("byok_realtime"));
      if (url.endsWith("/api/speech/live/v2/sessions")) {
        targets.push((JSON.parse(String(init?.body)) as { targetRef: string }).targetRef);
        return json({ ...v2Started, acceptedFeatures: { ...v2Started.acceptedFeatures, workScopes: options.workScopes ?? [options.bot ? "bot" : "thread"] } }, 201);
      }
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      return json({ ok: true });
    }));
    const starting = options.bot
      ? startLiveVoiceSession({ scopeKey: "bot-session", mode: "bot_live", threadId: "bot-session", botId: "main", botName: "GOAT" })
      : startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    for (let i = 0; i < 4 && HeldSocket.instances.length === 0; i += 1) await flushPromises();
    const socket = HeldSocket.instances.at(-1);
    if (!socket) throw new Error("the v2 event socket was never created");
    return { starting, socket, sentBefore: sentDc.length };
  }
  const propose = (callId: string, text = "Run pnpm test now") => fireDc(toolCall(callId, "steer_current_thread", { text }));

  it("acknowledges no proposal until the socket is open, sends it through the host, and never types into the provider's channel", async () => {
    const { starting, socket, sentBefore } = await startUntilSocket();
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, sessionId: "v2-1", state: "connecting", canType: false });
    expect(sendLiveVoiceTypedInput(typed)).toBe(false);
    propose("call-early");
    expect(sentDc.slice(sentBefore)).toEqual([]);

    socket.open();
    await starting;
    expect(sentDc.filter((raw) => raw.includes('"type":"message"'))).toEqual([]);
    expect(sentDc.some((raw) => raw.includes("Earlier turn about the release"))).toBe(false);
    expect(sentDc.some((raw) => raw.includes('"instructions"'))).toBe(false);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", canType: false });
    expect(socket.controls()).toContainEqual(expect.objectContaining({ kind: "provider_event", args: { type: "tool_proposal", callId: "call-early", targetRef: "thread:thr-1", goal: "Run pnpm test now" } }));
    const outputs = sentDc.slice(sentBefore).filter((raw) => raw.includes("function_call_output"));
    expect(outputs).toHaveLength(1);
    expect(outputs[0]).toContain("call-early");
    expect(outputs[0]).toContain("waiting_for_on_screen_approval");

    expect(sendLiveVoiceTypedInput(typed)).toBe(false);
    expect(socket.controls().some((control) => control.kind === "typed_input")).toBe(false);
    expect(sentDc.some((raw) => raw.includes(typed))).toBe(false);

    fireDc(created("resp-1"));
    const beforeStop = sentDc.length;
    await triggerLiveVoiceBargeIn();
    expect(sentDc.slice(beforeStop).map((raw) => (JSON.parse(raw) as { type: string }).type)).toEqual(["response.cancel", "output_audio_buffer.clear"]);
  });

  it("Bot Live on v2 binds the bot's canonical target and proposes only to the bot's own chat", async () => {
    const { starting, socket } = await startUntilSocket({ bot: true });
    expect(targets).toEqual(["bot:main"]);
    socket.open();
    await starting;
    const session = sentDc.map((raw) => JSON.parse(raw) as { type: string; session?: { instructions?: string; tools?: Array<{ name: string; description: string }> } }).find((event) => event.type === "session.update");
    expect(session?.session?.instructions).toBeUndefined();
    expect(session?.session?.tools?.find((tool) => tool.name === "delegate_to_thread")?.description).toContain("only to this bot's own chat");
    const delegate = (callId: string, threadId: string) => fireDc(toolCall(callId, "delegate_to_thread", { threadId, text: "Check the release notes" }));
    delegate("call-bot", "bot-session");
    expect(socket.controls()).toContainEqual(expect.objectContaining({ kind: "provider_event", args: { type: "tool_proposal", callId: "call-bot", targetRef: "bot:main", goal: "Check the release notes" } }));
    const before = socket.sent.length;
    delegate("call-other", "thr-9");
    expect(socket.sent).toHaveLength(before);
    const refused = dcOutputs("call-other");
    expect(refused).toHaveLength(1);
    expect(refused[0]).toContain("not_available_in_this_call");
    expect(refused[0]).toContain("only to the thread it is bound to");
  });

  it.each([
    ["length", "call-long", "step\\n".repeat(6) + "x".repeat(250)],
    ["hidden characters", "call-hidden", "run \u202egnp.exe"],
  ])("answers a request the host would refuse for %s at once, without sending it", async (_reason, callId, text) => {
    const { starting, socket } = await startUntilSocket();
    socket.open();
    await starting;
    propose(callId, text);
    expect(hasProposal(socket)).toBe(false);
    const outputs = dcOutputs(callId);
    expect(outputs).toHaveLength(1);
    expect(outputs[0]).toContain("request_too_long");
  });

  it("a read-only v2 session proposes no work, and the model is told so instead of waiting for an approval", async () => {
    const { starting, socket } = await startUntilSocket({ workScopes: [] });
    socket.open();
    await starting;
    propose("call-read-only");
    expect(hasProposal(socket)).toBe(false);
    const outputs = dcOutputs("call-read-only");
    expect(outputs).toHaveLength(1);
    expect(outputs[0]).toContain("not_available_in_this_call");
  });

  it("never tells the model a proposal waits for approval when the socket fails to open", async () => {
    const { starting, socket, sentBefore } = await startUntilSocket();
    propose("call-lost");
    socket.onerror?.();
    await starting;
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error" });
    expect(socket.sent).toEqual([]);
    expect(sentDc.slice(sentBefore).filter((raw) => raw.includes("waiting_for_on_screen_approval"))).toEqual([]);
  });
});

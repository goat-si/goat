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

function harness(options: { readonly forward?: boolean | "held" | "unbound"; readonly items?: ReadonlyArray<{ readonly role: "user" | "assistant"; readonly text: string }> } = {}) {
  const sent: Array<Record<string, unknown>> = [];
  let onMessage: ((ev: MessageEvent) => void) | null = null;
  const channel = {
    readyState: "open",
    send: (raw: string) => sent.push(JSON.parse(raw) as Record<string, unknown>),
    close: vi.fn(),
    set onopen(_fn: (() => void) | null) {},
    set onmessage(fn: ((ev: MessageEvent) => void) | null) {
      onMessage = fn;
    },
  } as unknown as RTCDataChannel;
  let timeline: LiveTimeline = createLiveTimeline();
  let now = 0;
  const cancelled: string[] = [];
  const started: string[] = [];
  const cards: Array<{ callId: string; card: LiveVoiceToolCard; pending: boolean }> = [];
  const forwarded: LiveV2ProviderEvent[] = [];
  // "held": the host socket is not open yet, so events wait and nothing is settled until the test says so.
  const held: Array<(delivered: boolean) => void> = [];
  const client = {
    getSnapshot: () => ({
      state: { cards: { "thr-1": { id: "thr-1", kind: "coding", title: "Bundle check", status: "running", lastActivityAt: "2026-12-14T00:00:00Z" } }, threads: {} },
    }),
  };
  const callbacks: ByokDataChannelCallbacks = {
    isCurrent: () => true,
    getState: () => ({ state: "listening", activeThreadId: "thr-1", activeBotId: null, botName: null }),
    getAudioElement: () => null,
    getContextSource: (input) => ({ client: client as never, mode: input.mode, activeThreadId: input.threadId, activeBotId: null, activeBotName: null }),
    patchState: () => {},
    now: () => (now += 10),
    timeline: (event: LiveTimelineEvent) => {
      timeline = reduceLiveTimeline(timeline, event);
    },
    toolCard: (callId, card, pending) => cards.push({ callId, card, pending: pending !== null }),
    onReplyCancelled: (id) => {
      cancelled.push(id);
      timeline = reduceLiveTimeline(timeline, { kind: "barge_in", atMs: (now += 10) });
    },
    onReplyStarted: (id) => started.push(id),
    onEndCallRequested: () => {},
    ...(options.forward
      ? {
          forward: (event: LiveV2ProviderEvent, settled?: (delivered: boolean) => void) => {
            forwarded.push(event);
            if (options.forward === "held") {
              if (settled) held.push(settled);
            } else settled?.(true);
            return true;
          },
          // "unbound": a Bot Live session, or a thread the call is not bound to.
          targetRefFor: (threadId: string) => (options.forward === "unbound" ? null : "thread:" + threadId),
        }
      : {}),
  };
  const handle = wireByokDataChannel(channel, "thread_live", () => options.items ?? [], callbacks);
  const fire = (payload: unknown) => onMessage?.({ data: typeof payload === "string" ? payload : JSON.stringify(payload) } as MessageEvent);
  const rows = () => timeline.items.filter((item) => item.kind === "utterance").map((item) => [item.role, item.text, item.state]);
  return { handle, fire, rows, sent, cancelled, started, cards, forwarded, held };
}

const delta = (responseId: string, text: string, itemId = "item-" + responseId) => ({ type: "response.output_audio_transcript.delta", response_id: responseId, item_id: itemId, content_index: 0, delta: text });
const done = (responseId: string, text: string, itemId = "item-" + responseId) => ({ type: "response.output_audio_transcript.done", response_id: responseId, item_id: itemId, content_index: 0, transcript: text });

describe("OpenAI Realtime events channel", () => {
  it("on v2 leaves the instructions and the history to the host, and keeps sending both on v1", () => {
    // On v2 the host sets COORDINATOR_CONTEXT_PROMPT on the call and seeds the thread's authorized history
    // (byok.rs, byok/sideband.rs, #6170): a session.update with instructions would replace that prompt, and items from
    // this page would repeat the turns. The tools are this page's own and still go out.
    const items = [{ role: "user" as const, text: "Earlier turn about the release" }];
    const session = (sent: Array<Record<string, unknown>>) => sent.find((ev) => ev["type"] === "session.update")?.["session"] as Record<string, unknown> | undefined;
    const messages = (sent: Array<Record<string, unknown>>) => sent.filter((ev) => ev["type"] === "conversation.item.create");
    const v1 = harness({ items });
    expect(session(v1.sent)).toMatchObject({ instructions: expect.stringContaining("Thread Live"), tool_choice: "auto" });
    expect(messages(v1.sent)).toHaveLength(1);
    const v2 = harness({ forward: true, items });
    expect(session(v2.sent)).toBeDefined();
    expect(session(v2.sent)).not.toHaveProperty("instructions");
    expect((session(v2.sent)?.["tools"] as unknown[]).length).toBeGreaterThan(0);
    expect(messages(v2.sent)).toEqual([]);
  });

  it("keeps each speaker in one block when the person's late transcription arrives inside the reply", () => {
    const h = harness();
    h.fire({ type: "input_audio_buffer.speech_started", item_id: "u1" });
    h.fire({ type: "response.created", response: { id: "r1" } });
    h.fire(delta("r1", "네"));
    h.fire({ type: "conversation.item.input_audio_transcription.delta", item_id: "u1", delta: "PR" });
    h.fire(delta("r1", ", 열게요."));
    h.fire({ type: "conversation.item.input_audio_transcription.completed", item_id: "u1", transcript: "PR 열어줘" });
    h.fire(done("r1", "네, 열게요."));
    expect(h.rows()).toEqual([
      ["user", "PR 열어줘", "final"],
      ["assistant", "네, 열게요.", "final"],
    ]);
    expect(h.started).toEqual(["r1"]);
  });

  it("ignores a late cancellation of an earlier reply once the next reply started", () => {
    const h = harness();
    h.fire({ type: "response.created", response: { id: "a" } });
    h.fire(delta("a", "First reply "));
    h.fire({ type: "response.created", response: { id: "b" } });
    h.fire(delta("b", "Second reply "));
    h.fire({ type: "response.done", response: { id: "a", status: "cancelled" } });
    // Reply b is still playing and still streaming; only a's late words are refused.
    expect(h.cancelled).toEqual([]);
    h.fire(delta("a", "late tail "));
    h.fire(delta("b", "continues."));
    expect(h.rows()).toEqual([
      ["assistant", "First reply", "streaming"],
      ["assistant", "Second reply continues.", "streaming"],
    ]);
  });

  it("drops a reply's captions when its audio was cleared before any caption was shown", () => {
    const h = harness();
    h.fire({ type: "response.created", response: { id: "r1" } });
    h.fire({ type: "output_audio_buffer.cleared", response_id: "r1" });
    expect(h.cancelled).toEqual(["r1"]);
    h.fire(delta("r1", "This was never heard. "));
    h.fire(done("r1", "This was never heard."));
    expect(h.rows()).toEqual([]);
    // The provider's own cancelled status afterwards is not a second interrupt.
    h.fire({ type: "response.done", response: { id: "r1", status: "cancelled" } });
    expect(h.cancelled).toEqual(["r1"]);
    h.fire({ type: "response.created", response: { id: "r2" } });
    h.fire(delta("r2", "Go ahead."));
    expect(h.rows()).toEqual([["assistant", "Go ahead.", "streaming"]]);
  });

  it("Stop speaking cancels the reply that is playing and refuses its tail", () => {
    const h = harness();
    expect(h.handle.cancelCurrentReply()).toBeNull();
    h.fire({ type: "response.created", response: { id: "r1" } });
    h.fire(delta("r1", "A long answer "));
    expect(h.handle.cancelCurrentReply()).toBe("r1");
    expect(h.sent.map((ev) => ev["type"]).slice(-2)).toEqual(["response.cancel", "output_audio_buffer.clear"]);
    h.fire(delta("r1", "that keeps going"));
    h.fire({ type: "response.done", response: { id: "r1", status: "cancelled" } });
    expect(h.rows()).toEqual([["assistant", "A long answer", "streaming"]]);
    expect(h.cancelled).toEqual([]);
  });

  it("turns tool calls into cards: reads are done at once, a send waits for the person and is never sent by the channel", () => {
    const h = harness();
    h.fire({ type: "response.created", response: { id: "r1" } });
    h.fire({ type: "response.function_call_arguments.done", call_id: "c1", name: "list_active_threads", arguments: "{}" });
    h.fire({ type: "response.function_call_arguments.done", call_id: "c2", name: "steer_current_thread", arguments: JSON.stringify({ text: "Attach the results to the PR" }) });
    h.fire({ type: "response.function_call_arguments.done", call_id: "c3", name: "read_thread_status", arguments: "{not json" });
    expect(h.cards.map((entry) => [entry.callId, entry.card.activity, entry.card.state, entry.pending])).toEqual([
      ["c1", "thread_search", "done", false],
      ["c2", "thread_send", "needs_approval", true],
      ["c3", "tool", "failed", false],
    ]);
    const outputs = h.sent.filter((ev) => ev["type"] === "conversation.item.create").map((ev) => (ev["item"] as { call_id?: string }).call_id);
    expect(outputs).toEqual(["c1", "c3"]);
  });

  it("ignores frames that are not JSON objects", () => {
    const h = harness();
    h.fire("not json");
    h.fire("[1,2,3]");
    h.fire("null");
    expect(h.rows()).toEqual([]);
    expect(h.cards).toEqual([]);
  });

  it("on the v2 wire forwards provider events to the host and proposes sends instead of holding them", () => {
    const h = harness({ forward: true });
    h.fire({ type: "input_audio_buffer.speech_started", item_id: "u1" });
    h.fire({ type: "input_audio_buffer.speech_stopped", item_id: "u1" });
    h.fire({ type: "response.created", response: { id: "r1" } });
    h.fire(delta("r1", "네", "i1"));
    h.fire(done("r1", "네.", "i1"));
    h.fire({ type: "response.function_call_arguments.done", call_id: "c9", name: "steer_current_thread", arguments: JSON.stringify({ text: "Run the tests" }) });
    expect(h.forwarded).toEqual([
      { type: "speech_start", itemId: "u1" },
      { type: "speech_end", itemId: "u1" },
      { type: "delta", itemId: "i1", role: "assistant", delta: "네", responseId: "r1" },
      { type: "final", itemId: "i1", role: "assistant", text: "네.", responseId: "r1" },
      { type: "tool_proposal", callId: "c9", targetRef: "thread:thr-1", goal: "Run the tests" },
    ]);
    // The host records the transcript and owns the approval: nothing local.
    expect(h.rows()).toEqual([]);
    expect(h.cards).toEqual([]);
    const output = h.sent.find((ev) => ev["type"] === "conversation.item.create") as { item: { output: string } };
    expect(output.item.output).toContain("waiting_for_on_screen_approval");
  });

  it("answers a proposal for a thread the v2 session is not bound to itself, instead of sending it to be refused", () => {
    const h = harness({ forward: "unbound" });
    h.fire({ type: "response.function_call_arguments.done", call_id: "c1", name: "steer_current_thread", arguments: JSON.stringify({ text: "Run the tests" }) });
    expect(h.forwarded).toEqual([]);
    const output = h.sent.find((ev) => ev["type"] === "conversation.item.create") as { item: { call_id: string; output: string } };
    expect(output.item).toMatchObject({ call_id: "c1" });
    expect(output.item.output).toContain("not_available_in_this_call");
    expect(output.item.output).not.toContain("waiting_for_on_screen_approval");
  });

  it("tells the model a proposal waits for approval only once the host took it, and that it did not arrive when it was lost", () => {
    const proposal = (callId: string) => ({ type: "response.function_call_arguments.done", call_id: callId, name: "steer_current_thread", arguments: JSON.stringify({ text: "Run the tests" }) });
    const outputs = (h: ReturnType<typeof harness>) =>
      h.sent.filter((ev) => ev["type"] === "conversation.item.create").map((ev) => (ev["item"] as { call_id: string; output: string }).call_id + " " + (ev["item"] as { output: string }).output);
    const h = harness({ forward: "held" });
    h.fire(proposal("c1"));
    h.fire(proposal("c2"));
    // Both proposals only wait for the host's socket: the model has been told nothing yet.
    expect(h.forwarded.map((event) => event.type)).toEqual(["tool_proposal", "tool_proposal"]);
    expect(outputs(h)).toEqual([]);
    h.held[0]?.(true);
    expect(outputs(h)).toEqual([expect.stringMatching(/^c1 .*waiting_for_on_screen_approval/)]);
    // The socket never authenticated: the second proposal never reached the host.
    h.held[1]?.(false);
    expect(outputs(h)[1]).toMatch(/^c2 .*not_connected/);
    expect(outputs(h)[1]).not.toContain("waiting_for_on_screen_approval");
  });
});


describe("on-screen approval of client tools", () => {
  const card = (thread: string): LiveVoiceToolCard => ({
    activity: "thread_send",
    state: "needs_approval",
    title: { key: "liveVoiceOrb.approveSendTitle", params: { thread } },
    target: { threadId: "thr-1", title: thread },
  });
  const pendingFor = (callId: string, text: string) => ({ callId, toolName: "steer_current_thread" as const, threadId: "thr-1", threadTitle: "Bundle check", machineName: null, text });
  function setup(dispatch: (threadId: string, text: string) => Promise<{ ok: boolean }>) {
    resetLiveTimeline();
    const sent: string[] = [];
    const channel = { readyState: "open", send: (raw: string) => sent.push(raw) } as unknown as RTCDataChannel;
    const state = { generation: "1:0", session: 1 };
    const approvals = createLiveToolApprovals({
      generation: () => state.generation,
      session: () => state.session,
      channel: () => channel,
      binding: () => ({ mode: "thread_live", activeThreadId: "thr-1" }),
      dispatchMessage: dispatch,
    });
    return { approvals, sent, state };
  }
  const waitingCards = () => getLiveTimelineItems().filter((item) => item.kind === "activity" && item.state === "needs_approval");
  /** The id of the live session's card for a provider call id (cards a finished session left behind do not count). */
  const cardId = (callId: string) =>
    getLiveTimelineItems().findLast((item) => item.kind === "activity" && !/^h\d+:/.test(item.id) && item.id.endsWith(":" + callId))?.id ?? "";

  it("never replaces the text on a card with a second proposal of the same call id, and a click counts only for the card it saw", async () => {
    const dispatch = vi.fn(async () => ({ ok: true }));
    const { approvals } = setup(dispatch);
    approvals.show("c1", card("Bundle check"), pendingFor("c1", "Attach the results to the PR"), null);
    approvals.show("c1", card("Bundle check"), pendingFor("c1", "Delete the release branch"), null);
    const id = cardId("c1");
    const shown = getLiveActivity(id);
    expect(shown?.approval?.text).toBe("Attach the results to the PR");
    expect(waitingCards()).toHaveLength(1);
    // A click that was aimed at another revision of the card sends nothing.
    await approvals.approve(id, (shown?.revision ?? 0) + 1);
    expect(dispatch).not.toHaveBeenCalled();
    await approvals.approve(id, shown?.revision ?? 0);
    expect(dispatch).toHaveBeenCalledTimes(1);
    expect(dispatch).toHaveBeenCalledWith("thr-1", "Attach the results to the PR");
  });

  it("refuses a repeated call id after its card left the transcript, and voids the request that can no longer be read", async () => {
    const dispatch = vi.fn(async () => ({ ok: true }));
    const { approvals, sent } = setup(dispatch);
    approvals.show("c1", card("Bundle check"), pendingFor("c1", "Attach the results to the PR"), null);
    const id = cardId("c1");
    const revision = getLiveActivity(id)?.revision ?? 0;
    // A long call: more than the transcript keeps. The first card is gone from it.
    for (let i = 0; i < 205; i += 1) {
      upsertLiveActivity("notice:" + i, { activity: "notice", state: "done", title: { key: "liveVoiceOrb.cardNoticeFinished", params: { thread: "t" + i } } });
    }
    expect(getLiveActivity(id)).toBeNull();
    // The provider repeats the call id with other text: it is not a new proposal and shows no card.
    approvals.show("c1", card("Bundle check"), pendingFor("c1", "Delete the release branch"), null);
    expect(waitingCards()).toEqual([]);
    // The next proposal declines the request whose card nobody can read any more.
    approvals.show("c2", card("Bundle check"), pendingFor("c2", "Run the tests"), null);
    const next = cardId("c2");
    expect(sent.some((raw) => raw.includes('"call_id":"c1"') && raw.includes("declined"))).toBe(true);
    await approvals.approve(id, revision);
    expect(dispatch).not.toHaveBeenCalled();
    await approvals.approve(next, getLiveActivity(next)?.revision ?? 0);
    expect(dispatch.mock.calls).toEqual([["thr-1", "Run the tests"]]);
  });

  it("records the outcome on the card but starts no reply when the bound thread changed while the message was sent", async () => {
    let finish: (value: { ok: boolean }) => void = () => {};
    const { approvals, sent, state } = setup(() => new Promise((resolve) => (finish = resolve)));
    approvals.show("c2", card("Bundle check"), pendingFor("c2", "Run the tests"), null);
    const id = cardId("c2");
    const approving = approvals.approve(id, getLiveActivity(id)?.revision ?? 0);
    expect(getLiveActivity(id)?.state).toBe("running");
    // The person opens another thread in follow mode while send_input is still on its way.
    state.generation = "1:1";
    finish({ ok: true });
    await approving;
    expect(getLiveActivity(id)?.state).toBe("done");
    expect(sent.filter((raw) => raw.includes("c2"))).toEqual([]);
  });

  it("settles a send that outlived its session on its own archived card, never on a new session's card with the same call id", async () => {
    let finish: (value: { ok: boolean }) => void = () => {};
    const { approvals, sent, state } = setup(() => new Promise((resolve) => (finish = resolve)));
    approvals.show("c1", card("Bundle check"), pendingFor("c1", "Run the tests"), null);
    const first = cardId("c1");
    const approving = approvals.approve(first, getLiveActivity(first)?.revision ?? 0);
    // The call reconnects while send_input is on its way. The new provider session reuses the call id.
    rolloverLiveTimeline();
    state.session = 2;
    state.generation = "2:0";
    approvals.show("c1", card("Bundle check"), pendingFor("c1", "Delete the release branch"), null);
    const second = cardId("c1");
    finish({ ok: true });
    await approving;
    // The new request still waits, with its own text, for its own click.
    expect(getLiveActivity(second)).toMatchObject({ state: "needs_approval", approval: { text: "Delete the release branch" } });
    // The two proposals are two cards: the provider's call id names neither.
    expect(second).not.toBe(first);
    // The earlier card, now history, says what really happened to its message.
    const archived = getLiveTimelineItems().find((item) => item.kind === "activity" && /^h\d+:/.test(item.id) && item.id.endsWith(":c1"));
    expect(archived).toMatchObject({ state: "done", title: { key: "liveVoiceOrb.sentTo" } });
    // Nothing was answered to the model in the new session for the old call.
    expect(sent.filter((raw) => raw.includes("function_call_output"))).toEqual([]);
  });
});

describe("microphone at the start of a WebRTC call", () => {
  it("reads the mute choice when the track is attached, so muting while the microphone opens sends no audio", async () => {
    const attached: boolean[] = [];
    vi.stubGlobal(
      "RTCPeerConnection",
      class {
        ontrack: unknown = null;
        createDataChannel() {
          return {};
        }
        addTrack(track: { enabled: boolean }) {
          attached.push(track.enabled);
        }
        async createOffer() {
          return { type: "offer", sdp: "v=0" };
        }
        async setLocalDescription() {}
        close() {}
      },
    );
    try {
      let muted = false;
      let open: () => void = () => {};
      const track = { enabled: true, stop: () => {} };
      const stream = { getAudioTracks: () => [track], getTracks: () => [track] } as unknown as MediaStream;
      const offer = createLiveWebRtcOffer({
        isMuted: () => muted,
        providerEvents: false,
        openMicrophone: () => new Promise((resolve) => (open = () => resolve(stream))),
        onRemoteStream: () => {},
        onFailed: () => {},
      });
      muted = true;
      open();
      expect((await offer)?.sdpOffer).toBe("v=0");
      expect(attached).toEqual([false]);
    } finally {
      vi.unstubAllGlobals();
    }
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

describe("a v2 OpenAI call before the host's event socket is open (a browser that opted in)", () => {
  let dcOnMessage: ((ev: MessageEvent) => void) | null = null;
  let sentDc: string[] = [];
  const fireDc = (payload: Record<string, unknown>) => dcOnMessage?.({ data: JSON.stringify(payload) } as MessageEvent);

  beforeEach(() => {
    localStorage.clear();
    // The OpenAI route stays on v1 unless the browser opted in with "1".
    localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "1");
    resetLiveVoiceCapabilitiesForTest();
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
    sentDc = [];
    dcOnMessage = null;
    // The provider's events channel opens at once, as it does when the peer connects before the host's socket.
    vi.stubGlobal(
      "RTCPeerConnection",
      class {
        ontrack: unknown = null;
        createDataChannel() {
          return {
            readyState: "open",
            close: vi.fn(),
            send: (data: string) => sentDc.push(data),
            set onopen(fn: (() => void) | null) {
              if (fn) fn();
            },
            set onmessage(fn: ((ev: MessageEvent) => void) | null) {
              dcOnMessage = fn;
            },
          };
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
      value: {
        getUserMedia: vi.fn(async () => {
          const track = { stop: vi.fn(), enabled: true };
          return { getAudioTracks: () => [track], getTracks: () => [track] };
        }),
      },
    });
  });
  afterEach(async () => {
    await stopLiveVoiceSession();
    vi.unstubAllGlobals();
    delete (window as { goat2Host?: unknown }).goat2Host;
    delete (navigator as { mediaDevices?: unknown }).mediaDevices;
    localStorage.clear();
  });

  /** A socket that opens (or fails) only when the test says so. */
  class HeldSocket {
    static readonly OPEN = 1;
    static instances: HeldSocket[] = [];
    readyState = 0;
    binaryType = "blob";
    sent: string[] = [];
    onopen: (() => void) | null = null;
    onclose: (() => void) | null = null;
    onerror: (() => void) | null = null;
    onmessage: unknown = null;
    readonly url: string;
    constructor(url: string) {
      this.url = url;
      HeldSocket.instances.push(this);
    }
    send(data: string) {
      this.sent.push(data);
    }
    close() {
      this.readyState = 3;
    }
    open() {
      this.readyState = 1;
      this.onopen?.();
    }
    controls() {
      return this.sent.map((raw) => JSON.parse(raw) as { kind: string; args: Record<string, unknown> });
    }
  }
  // The landed host: discovery is media only, a start answers at revision 1, and typing is not offered on the OpenAI route.
  const liveV2 = { transports: ["openai_webrtc"], providers: ["openai"], canType: false, canSaveSummary: false, workScopes: [], playbackFeedback: false, observations: [] };
  const v2Started = {
    sessionId: "v2-1",
    epoch: "e1",
    scopeRevision: 1,
    acceptedFeatures: { canType: false, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: ["thread"] },
    media: { kind: "openai_webrtc", answer: "v=0\r\na=answer\r\n" },
    expiresAt: 4_000_000_000,
  };
  const typed = "이 말은 호스트를 거쳐야 해";
  let unregister: () => void = () => {};

  const card = (id: string, kind = "user") => ({ id, kind, title: "Thread " + id, status: "idle", lastActivityAt: "2026-12-14T00:00:00Z" });
  const targets: string[] = [];

  /**
   * Starts the call and stops where the provider's channel is open and the host's event socket is not. bot: a Bot
   * Live call in the bot's default chat. workScopes: what the host lets this session propose (empty: read-only).
   */
  async function startUntilSocket(options: { readonly bot?: boolean; readonly workScopes?: readonly string[] } = {}) {
    HeldSocket.instances = [];
    targets.length = 0;
    vi.stubGlobal("WebSocket", HeldSocket);
    const cards = { "thr-1": card("thr-1"), "bot-session": card("bot-session", "bot"), "thr-9": card("thr-9") };
    const bots = { main: { botId: "main", sessionThreadId: "bot-session" } };
    // One turn of the bound thread that this page has loaded: on v2 the host seeds it, so this page must not.
    const threads = { "thr-1": { lines: [{ type: "item.completed", item: { type: "user_message", text: "Earlier turn about the release" } }] } };
    unregister = registerLiveVoiceWorkspaceBridge({
      getContextSource: (input) => ({ mode: input.mode, activeThreadId: input.threadId, activeBotId: input.botId, activeBotName: null, client: { getSnapshot: () => ({ state: { cards, threads, bots } }) } as never }),
      dispatchConfirmedMessage: vi.fn(async () => ({ ok: true })),
    });
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "byok_realtime" });
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
        if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("byok_realtime"));
        if (url.endsWith("/api/speech/live/v2/sessions")) {
          targets.push((JSON.parse(String(init?.body)) as { targetRef: string }).targetRef);
          const acceptedFeatures = { ...v2Started.acceptedFeatures, workScopes: options.workScopes ?? [options.bot ? "bot" : "thread"] };
          return json({ ...v2Started, acceptedFeatures }, 201);
        }
        if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
        return json({ ok: true });
      }),
    );
    const starting = options.bot
      ? startLiveVoiceSession({ scopeKey: "bot-session", mode: "bot_live", threadId: "bot-session", botId: "main", botName: "GOAT" })
      : startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    for (let i = 0; i < 4 && HeldSocket.instances.length === 0; i += 1) await flushPromises();
    const socket = HeldSocket.instances.at(-1);
    if (!socket) throw new Error("the v2 event socket was never created");
    return { starting, socket, sentBefore: sentDc.length };
  }
  const propose = (callId: string) =>
    fireDc({ type: "response.function_call_arguments.done", call_id: callId, name: "steer_current_thread", arguments: JSON.stringify({ text: "Run pnpm test now" }) });

  it("acknowledges no proposal until the socket is open, sends it through the host, and never types into the provider's channel", async () => {
    try {
      const { starting, socket, sentBefore } = await startUntilSocket();
      expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, sessionId: "v2-1", state: "connecting", canType: false });
      // Typed text must not fall through to the provider's own channel, which is already open.
      expect(sendLiveVoiceTypedInput(typed)).toBe(false);
      // The model proposes a send: it waits for the host's socket, and the model is told nothing yet.
      propose("call-early");
      expect(sentDc.slice(sentBefore)).toEqual([]);

      socket.open();
      await starting;
      // The host seeds the thread's history and sets the instructions (byok.rs sideband, #6170): this page sends
      // neither, so the model hears each earlier turn once and keeps the host's prompt.
      expect(sentDc.filter((raw) => raw.includes('"type":"message"'))).toEqual([]);
      expect(sentDc.some((raw) => raw.includes("Earlier turn about the release"))).toBe(false);
      expect(sentDc.some((raw) => raw.includes('"instructions"'))).toBe(false);
      // The host offers typing only on the Codex and Gemini routes (v2.rs resolve).
      expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", canType: false });
      expect(socket.controls()).toContainEqual(
        expect.objectContaining({ kind: "provider_event", args: { type: "tool_proposal", callId: "call-early", targetRef: "thread:thr-1", goal: "Run pnpm test now" } }),
      );
      const outputs = sentDc.slice(sentBefore).filter((raw) => raw.includes("function_call_output"));
      expect(outputs).toHaveLength(1);
      expect(outputs[0]).toContain("call-early");
      expect(outputs[0]).toContain("waiting_for_on_screen_approval");

      expect(sendLiveVoiceTypedInput(typed)).toBe(false);
      expect(socket.controls().some((control) => control.kind === "typed_input")).toBe(false);
      expect(sentDc.some((raw) => raw.includes(typed))).toBe(false);

      // Stop speaking before the reply's first caption: the host knows no generation to cut yet, and the
      // reply lives in the provider's channel, so it is cancelled there.
      fireDc({ type: "response.created", response: { id: "resp-1" } });
      const beforeStop = sentDc.length;
      await triggerLiveVoiceBargeIn();
      expect(sentDc.slice(beforeStop).map((raw) => (JSON.parse(raw) as { type: string }).type)).toEqual(["response.cancel", "output_audio_buffer.clear"]);
    } finally {
      unregister();
    }
  });

  it("Bot Live on v2 binds the bot's canonical target and proposes only to the bot's own chat", async () => {
    try {
      const { starting, socket } = await startUntilSocket({ bot: true });
      // The bot's default chat: the host's canonical form names the bot alone.
      expect(targets).toEqual(["bot:main"]);
      socket.open();
      await starting;
      // The rule rides on the tool itself: the instructions are the host's on v2.
      const session = sentDc.map((raw) => JSON.parse(raw) as { type: string; session?: { instructions?: string; tools?: Array<{ name: string; description: string }> } }).find((event) => event.type === "session.update");
      expect(session?.session?.instructions).toBeUndefined();
      expect(session?.session?.tools?.find((tool) => tool.name === "delegate_to_thread")?.description).toContain("only to this bot's own chat");
      const delegate = (callId: string, threadId: string) =>
        fireDc({ type: "response.function_call_arguments.done", call_id: callId, name: "delegate_to_thread", arguments: JSON.stringify({ threadId, text: "Check the release notes" }) });
      delegate("call-bot", "bot-session");
      expect(socket.controls()).toContainEqual(
        expect.objectContaining({ kind: "provider_event", args: { type: "tool_proposal", callId: "call-bot", targetRef: "bot:main", goal: "Check the release notes" } }),
      );
      // Another thread: the host would refuse it (v2.rs Request::check), so the model hears why at once.
      const before = socket.sent.length;
      delegate("call-other", "thr-9");
      expect(socket.sent).toHaveLength(before);
      const refused = sentDc.filter((raw) => raw.includes("call-other") && raw.includes("function_call_output"));
      expect(refused).toHaveLength(1);
      expect(refused[0]).toContain("not_available_in_this_call");
      expect(refused[0]).toContain("only to the thread it is bound to");
    } finally {
      unregister();
    }
  });

  it("answers a request the host would refuse for its length at once, without sending it", async () => {
    try {
      const { starting, socket } = await startUntilSocket();
      socket.open();
      await starting;
      fireDc({ type: "response.function_call_arguments.done", call_id: "call-long", name: "steer_current_thread", arguments: JSON.stringify({ text: "step\\n".repeat(6) + "x".repeat(250) }) });
      expect(socket.controls().some((control) => control.kind === "provider_event" && control.args["type"] === "tool_proposal")).toBe(false);
      const outputs = sentDc.filter((raw) => raw.includes("call-long") && raw.includes("function_call_output"));
      expect(outputs).toHaveLength(1);
      expect(outputs[0]).toContain("request_too_long");
    } finally {
      unregister();
    }
  });

  it("answers a request with hidden characters at once, because the host would refuse it", async () => {
    try {
      const { starting, socket } = await startUntilSocket();
      socket.open();
      await starting;
      fireDc({ type: "response.function_call_arguments.done", call_id: "call-hidden", name: "steer_current_thread", arguments: JSON.stringify({ text: "run \u202egnp.exe" }) });
      expect(socket.controls().some((control) => control.kind === "provider_event" && control.args["type"] === "tool_proposal")).toBe(false);
      expect(sentDc.some((raw) => raw.includes("call-hidden") && raw.includes("request_too_long"))).toBe(true);
    } finally {
      unregister();
    }
  });

  it("a read-only v2 session proposes no work, and the model is told so instead of waiting for an approval", async () => {
    try {
      const { starting, socket } = await startUntilSocket({ workScopes: [] });
      socket.open();
      await starting;
      propose("call-read-only");
      expect(socket.controls().some((control) => control.kind === "provider_event" && control.args["type"] === "tool_proposal")).toBe(false);
      const outputs = sentDc.filter((raw) => raw.includes("call-read-only") && raw.includes("function_call_output"));
      expect(outputs).toHaveLength(1);
      expect(outputs[0]).toContain("not_available_in_this_call");
    } finally {
      unregister();
    }
  });

  it("never tells the model a proposal waits for approval when the socket fails to open", async () => {
    try {
      const { starting, socket, sentBefore } = await startUntilSocket();
      propose("call-lost");
      socket.onerror?.();
      await starting;
      expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error" });
      expect(socket.sent).toEqual([]);
      expect(sentDc.slice(sentBefore).filter((raw) => raw.includes("waiting_for_on_screen_approval"))).toEqual([]);
    } finally {
      unregister();
    }
  });
});

// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import type { LiveV2ProviderEvent } from "@goat2/contracts-rs";
import { createLiveTimeline, reduceLiveTimeline, type LiveTimeline, type LiveTimelineEvent } from "@goat2/client/live-transcript";
import { createLiveToolApprovals, createLiveWebRtcOffer, wireByokDataChannel, type ByokDataChannelCallbacks } from "./liveVoiceByokChannel.ts";
import { getLiveActivity, resetLiveTimeline } from "./liveVoiceTimeline.ts";
import type { LiveVoiceToolCard } from "./liveVoiceContext.ts";

function harness(options: { readonly forward?: boolean } = {}) {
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
    ...(options.forward ? { forward: (event: LiveV2ProviderEvent) => forwarded.push(event) > 0, targetRefFor: (threadId: string) => "thread:" + threadId } : {}),
  };
  const handle = wireByokDataChannel(channel, "thread_live", [], callbacks);
  const fire = (payload: unknown) => onMessage?.({ data: typeof payload === "string" ? payload : JSON.stringify(payload) } as MessageEvent);
  const rows = () => timeline.items.filter((item) => item.kind === "utterance").map((item) => [item.role, item.text, item.state]);
  return { handle, fire, rows, sent, cancelled, started, cards, forwarded };
}

const delta = (responseId: string, text: string, itemId = "item-" + responseId) => ({ type: "response.output_audio_transcript.delta", response_id: responseId, item_id: itemId, content_index: 0, delta: text });
const done = (responseId: string, text: string, itemId = "item-" + responseId) => ({ type: "response.output_audio_transcript.done", response_id: responseId, item_id: itemId, content_index: 0, transcript: text });

describe("OpenAI Realtime events channel", () => {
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
    const state = { generation: "1:0" };
    const approvals = createLiveToolApprovals({
      generation: () => state.generation,
      channel: () => channel,
      binding: () => ({ mode: "thread_live", activeThreadId: "thr-1" }),
      dispatchMessage: dispatch,
    });
    return { approvals, sent, state };
  }

  it("never replaces the text on a card with a second proposal of the same call id, and a click counts only for the card it saw", async () => {
    const dispatch = vi.fn(async () => ({ ok: true }));
    const { approvals } = setup(dispatch);
    approvals.show("c1", card("Bundle check"), pendingFor("c1", "Attach the results to the PR"), null);
    approvals.show("c1", card("Bundle check"), pendingFor("c1", "Delete the release branch"), null);
    const shown = getLiveActivity("call:c1");
    expect(shown?.approval?.text).toBe("Attach the results to the PR");
    // A click that was aimed at another revision of the card sends nothing.
    await approvals.approve("call:c1", (shown?.revision ?? 0) + 1);
    expect(dispatch).not.toHaveBeenCalled();
    await approvals.approve("call:c1", shown?.revision ?? 0);
    expect(dispatch).toHaveBeenCalledTimes(1);
    expect(dispatch).toHaveBeenCalledWith("thr-1", "Attach the results to the PR");
  });

  it("records the outcome on the card but starts no reply when the bound thread changed while the message was sent", async () => {
    let finish: (value: { ok: boolean }) => void = () => {};
    const { approvals, sent, state } = setup(() => new Promise((resolve) => (finish = resolve)));
    approvals.show("c2", card("Bundle check"), pendingFor("c2", "Run the tests"), null);
    const approving = approvals.approve("call:c2", getLiveActivity("call:c2")?.revision ?? 0);
    expect(getLiveActivity("call:c2")?.state).toBe("running");
    // The person opens another thread in follow mode while send_input is still on its way.
    state.generation = "1:1";
    finish({ ok: true });
    await approving;
    expect(getLiveActivity("call:c2")?.state).toBe("done");
    expect(sent.filter((raw) => raw.includes("c2"))).toEqual([]);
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
        openMicrophone: () => new Promise((resolve) => (open = () => resolve(stream))),
        onRemoteStream: () => {},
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

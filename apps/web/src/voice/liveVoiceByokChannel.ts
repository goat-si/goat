// WebRTC peer offer creation and the OpenAI Realtime "oai-events" DataChannel of a Live call.
// The channel turns provider events into timeline events (through the shared v1 adapter), tool calls into cards,
// and tracks reply generations so a late cancellation or a cancelled reply's tail can never touch the next reply.
import type { LiveV2ProviderEvent, LiveVoiceInitialItem, LiveVoiceMode, LiveVoiceSessionState } from "@goat2/contracts-rs";
import { adaptLegacyLiveEvent, type LegacyLiveEvent, type LiveTimelineEvent } from "@goat2/client/live-transcript";
import { attachLocalStreamMeter, duckAssistantOutput, restoreAssistantOutput } from "./liveVoiceAudioMeter.ts";
import { getLiveActivity, settleLiveActivity, upsertLiveActivity } from "./liveVoiceTimeline.ts";
import {
  buildByokSessionInstructions,
  evaluateLiveVoiceToolCall,
  liveVoiceByokTools,
  wrapUntrustedWorkspaceContext,
  type LiveVoicePendingToolConfirmation,
  type LiveVoiceToolCard,
  type LiveVoiceWorkspaceContextSource,
} from "./liveVoiceContext.ts";

export interface LiveWebRtcOffer {
  readonly peer: RTCPeerConnection;
  readonly dataChannel: RTCDataChannel;
  readonly media: MediaStream | null;
  readonly sdpOffer: string;
}

export function stopMediaStream(stream: MediaStream | null): void {
  for (const track of stream?.getTracks() ?? []) {
    try {
      track.stop();
    } catch {
      // Stopping anyway.
    }
  }
}

/**
 * Opens the peer, the events channel and the microphone. A muted call stays muted: its tracks are disabled
 * before they are attached, so no audio leaves between attach and the first mute check.
 */
export async function createLiveWebRtcOffer(options: {
  /** The person's mute choice at this moment; read when the tracks are attached, not when the call started. */
  readonly isMuted: () => boolean;
  /** Opens the microphone, or null where the browser has none to offer. The session owns that call. */
  readonly openMicrophone: () => Promise<MediaStream | null>;
  readonly onRemoteStream: (stream: MediaStream) => void;
  /** The audio path is gone for good. The browser does not repair it. */
  readonly onFailed: () => void;
}): Promise<LiveWebRtcOffer | null> {
  if (typeof RTCPeerConnection === "undefined") return null;
  const peer = new RTCPeerConnection();
  let media: MediaStream | null = null;
  try {
    const dataChannel = peer.createDataChannel("oai-events");
    peer.ontrack = (event) => {
      const stream = event.streams[0];
      if (stream) options.onRemoteStream(stream);
    };
    peer.onconnectionstatechange = () => {
      if (peer.connectionState === "failed") options.onFailed();
    };
    media = await options.openMicrophone();
    if (media) {
      attachLocalStreamMeter(media);
      for (const track of media.getAudioTracks()) {
        if (options.isMuted()) track.enabled = false;
        peer.addTrack(track, media);
      }
    }
    const offer = await peer.createOffer();
    await peer.setLocalDescription(offer);
    return { peer, dataChannel, media, sdpOffer: offer.sdp ?? "" };
  } catch (err) {
    stopMediaStream(media);
    peer.close();
    throw err;
  }
}

export interface ByokDataChannelCallbacks {
  readonly isCurrent: () => boolean;
  readonly getState: () => {
    readonly state: LiveVoiceSessionState;
    readonly activeThreadId: string | null;
    readonly activeBotId: string | null;
    readonly botName: string | null;
  };
  readonly getAudioElement: () => HTMLAudioElement | null;
  readonly getContextSource: (input: {
    readonly mode: LiveVoiceMode;
    readonly threadId: string | null;
    readonly botId: string | null;
    readonly botName: string | null;
  }) => LiveVoiceWorkspaceContextSource | null;
  readonly patchState: (patch: { readonly state?: LiveVoiceSessionState; readonly vadActive?: boolean }) => void;
  readonly now: () => number;
  /** A transcript or speech event for the timeline. Not called on the v2 wire, where the host records them. */
  readonly timeline: (event: LiveTimelineEvent) => void;
  /** A tool call became a card; pending is set when it waits for the person's on-screen approval. */
  readonly toolCard: (callId: string, card: LiveVoiceToolCard, pending: LiveVoicePendingToolConfirmation | null, replyId: string | null) => void;
  /** The provider cancelled the reply that is playing (the person spoke over it). */
  readonly onReplyCancelled: (responseId: string) => void;
  /** A new reply starts; output that was cut for an earlier reply may play again. */
  readonly onReplyStarted: (responseId: string) => void;
  readonly onEndCallRequested: () => void;
  readonly onResponseDone?: () => void;
  /**
   * v2 wire: provider events go to the host, which is the single recorder of order. False: the event was lost.
   * True may mean "kept until the host's socket opens": settled says, once, whether the host really took it.
   */
  readonly forward?: ((event: LiveV2ProviderEvent, settled?: (delivered: boolean) => void) => boolean) | undefined;
  /** v2 wire: the target a write proposal names, or null when the host would refuse a proposal for that thread. */
  readonly targetRefFor?: ((threadId: string) => string | null) | undefined;
}

export interface ByokChannelHandle {
  /** Cancels the reply that is playing. Returns its id, or null when no reply is open. */
  readonly cancelCurrentReply: () => string | null;
  /** Sends typed text as the person's own message and asks for a reply. */
  readonly sendTypedInput: (text: string) => boolean;
}

export function sendByokDataChannelJson(
  channel: RTCDataChannel | null,
  payload: Record<string, unknown>,
): boolean {
  if (!channel || channel.readyState !== "open") return false;
  try {
    channel.send(JSON.stringify(payload));
    return true;
  } catch {
    return false;
  }
}

export function sendByokToolOutput(
  channel: RTCDataChannel | null,
  callId: string,
  output: string,
  triggerResponse = true,
): void {
  sendByokDataChannelJson(channel, {
    type: "conversation.item.create",
    item: {
      type: "function_call_output",
      call_id: callId,
      output,
    },
  });
  if (triggerResponse) {
    sendByokDataChannelJson(channel, { type: "response.create" });
  }
}

const MAX_CANCELLED_REPLIES = 64;
const TRANSCRIPT_EVENTS = new Set([
  "response.audio_transcript.delta",
  "response.output_audio_transcript.delta",
  "response.audio_transcript.done",
  "response.output_audio_transcript.done",
  "conversation.item.input_audio_transcription.delta",
  "conversation.item.input_audio_transcription.completed",
]);

function str(value: unknown): string {
  return typeof value === "string" ? value : "";
}

/** On the v2 wire the host takes a proposal only for the bound target (v2.rs Request::check); a refusal says why. */
const V2_UNBOUND_DETAIL = "This call can send only to the thread it is bound to, and only when it is allowed to send there.";
const V2_PROPOSAL_DETAIL = "Keep the request to at most 240 plain characters and five lines.";
/** Controls and invisible characters, which would make the shown text differ from the sent one (dispatch.rs deceptive). */
const DECEPTIVE = /(?![\n\t])[\p{Cc}\u00ad\u034f\u061c\u115f\u1160\u180e\u200b\u200e\u200f\u2028-\u202e\u2060-\u206f\u3164\ufeff\uffa0\u{e0000}-\u{e007f}]/u;
/** The host refuses anything else (dispatch.rs prepare: 240 characters, five lines, nothing deceptive). */
const fitsV2Proposal = (text: string) => [...text].length <= 240 && text.split("\n").length <= 5 && !DECEPTIVE.test(text);

export function wireByokDataChannel(
  dataChannel: RTCDataChannel,
  mode: LiveVoiceMode,
  initialItems: readonly LiveVoiceInitialItem[],
  callbacks: ByokDataChannelCallbacks,
): ByokChannelHandle {
  let currentReplyId: string | null = null;
  const cancelledReplies = new Set<string>();
  const markCancelled = (id: string) => {
    cancelledReplies.add(id);
    if (cancelledReplies.size > MAX_CANCELLED_REPLIES) {
      const oldest = cancelledReplies.values().next().value;
      if (oldest !== undefined) cancelledReplies.delete(oldest);
    }
  };

  const initializeSession = () => {
    if (!callbacks.isCurrent()) return;
    const snap = callbacks.getState();
    const source = callbacks.getContextSource({
      mode,
      threadId: snap.activeThreadId,
      botId: snap.activeBotId,
      botName: snap.botName,
    });
    if (source) {
      // v2: the host set the instructions on the call (COORDINATOR_CONTEXT_PROMPT) and seeded the thread's authorized
      // history (byok.rs, sideband.rs). Instructions sent here would replace that prompt; only the tools are this page's.
      const v2 = callbacks.forward !== undefined;
      sendByokDataChannelJson(dataChannel, {
        type: "session.update",
        session: {
          type: "realtime",
          ...(v2 ? {} : { instructions: buildByokSessionInstructions(source) }),
          tools: liveVoiceByokTools(mode, v2),
          tool_choice: "auto",
        },
      });
    }
    // v2: the history is the host's; the page's own items would repeat it.
    for (const item of callbacks.forward ? [] : initialItems) {
      sendByokDataChannelJson(dataChannel, {
        type: "conversation.item.create",
        item: {
          type: "message",
          role: item.role === "assistant" ? "assistant" : "user",
          content: [
            {
              type: item.role === "assistant" ? "output_text" : "input_text",
              text: wrapUntrustedWorkspaceContext(item.text, 4_096),
            },
          ],
        },
      });
    }
  };

  dataChannel.onopen = initializeSession;
  if (dataChannel.readyState === "open") {
    initializeSession();
  }

  const handleTranscript = (type: string, ev: Record<string, unknown>) => {
    const responseId = str(ev["response_id"]);
    // A cancelled reply's late words never reach the screen, even when no caption of it was shown yet.
    if (responseId && cancelledReplies.has(responseId)) return;
    const assistant = type.startsWith("response.");
    const final = !type.endsWith(".delta");
    const text = str(final ? ev["transcript"] : ev["delta"]);
    if (assistant && !final && text) callbacks.patchState({ state: "speaking" });
    if (callbacks.forward) {
      const itemId = str(ev["item_id"]) || responseId;
      if (!itemId) return;
      const role = assistant ? "assistant" : "user";
      callbacks.forward(
        final
          ? { type: "final", itemId, role, text, ...(responseId ? { responseId } : {}) }
          : { type: "delta", itemId, role, delta: text, ...(responseId ? { responseId } : {}) },
      );
      return;
    }
    const adapted = adaptLegacyLiveEvent("byok_realtime", ev as unknown as LegacyLiveEvent, callbacks.now());
    if (adapted) callbacks.timeline(adapted);
  };

  const handleToolCall = (ev: Record<string, unknown>) => {
    const callId = str(ev["call_id"]);
    const name = str(ev["name"]);
    const rawArgs = str(ev["arguments"]) || "{}";
    if (!callId || !name) return;
    const snap = callbacks.getState();
    const source = callbacks.getContextSource({
      mode,
      threadId: snap.activeThreadId,
      botId: snap.activeBotId,
      botName: snap.botName,
    });
    if (!source) {
      sendByokToolOutput(dataChannel, callId, JSON.stringify({ error: "Workspace context unavailable." }));
      return;
    }
    const outcome = evaluateLiveVoiceToolCall(callId, name, rawArgs, source);
    if (outcome.kind === "confirm") {
      if (callbacks.forward && callbacks.targetRefFor) {
        // The host takes a proposal only for the target the session is bound to (v2.rs Request::check). Any
        // other one is answered here instead of being sent to be refused.
        const targetRef = callbacks.targetRefFor(outcome.pending.threadId);
        if (targetRef === null) {
          sendByokToolOutput(dataChannel, callId, JSON.stringify({ ok: false, error: "not_available_in_this_call", detail: V2_UNBOUND_DETAIL }));
          return;
        }
        if (!fitsV2Proposal(outcome.pending.text)) {
          sendByokToolOutput(dataChannel, callId, JSON.stringify({ ok: false, error: "request_too_long", detail: V2_PROPOSAL_DETAIL }));
          return;
        }
        // v2: the host owns approval; nothing is sent here. The model hears "waiting for approval" only once the
        // host's socket took the proposal. A proposal that merely waits for that socket is not acknowledged: if
        // the socket never opens, the model is told the request did not arrive (or nothing, when the call is over).
        callbacks.forward(
          { type: "tool_proposal", callId, targetRef, goal: outcome.pending.text },
          (delivered) => {
            if (!callbacks.isCurrent()) return;
            sendByokToolOutput(dataChannel, callId, JSON.stringify(delivered ? { ok: true, status: "waiting_for_on_screen_approval" } : { ok: false, error: "not_connected" }));
          },
        );
        return;
      }
      callbacks.toolCard(callId, outcome.card, outcome.pending, currentReplyId);
      return;
    }
    if (outcome.card) callbacks.toolCard(callId, outcome.card, null, currentReplyId);
    const shouldReply = name !== "stay_silent" && !outcome.endCall;
    sendByokToolOutput(dataChannel, callId, outcome.output, shouldReply);
    if (outcome.endCall) callbacks.onEndCallRequested();
  };

  dataChannel.onmessage = (msg: MessageEvent) => {
    if (!callbacks.isCurrent() || typeof msg.data !== "string") return;
    let ev: Record<string, unknown>;
    try {
      const parsed: unknown = JSON.parse(msg.data);
      if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return;
      ev = parsed as Record<string, unknown>;
    } catch {
      return;
    }
    const type = str(ev["type"]);
    if (TRANSCRIPT_EVENTS.has(type)) {
      handleTranscript(type, ev);
      return;
    }
    const snap = callbacks.getState();
    switch (type) {
      case "input_audio_buffer.speech_started": {
        if (snap.state === "speaking") {
          duckAssistantOutput(callbacks.getAudioElement());
        }
        callbacks.patchState({ vadActive: true });
        const itemId = str(ev["item_id"]);
        if (callbacks.forward) {
          if (itemId) callbacks.forward({ type: "speech_start", itemId });
        } else {
          const adapted = adaptLegacyLiveEvent("byok_realtime", ev as unknown as LegacyLiveEvent, callbacks.now());
          if (adapted) callbacks.timeline(adapted);
        }
        break;
      }
      case "input_audio_buffer.speech_stopped": {
        restoreAssistantOutput(callbacks.getAudioElement());
        callbacks.patchState({ vadActive: false, state: "thinking" });
        const itemId = str(ev["item_id"]);
        if (callbacks.forward && itemId) callbacks.forward({ type: "speech_end", itemId });
        break;
      }
      case "response.created": {
        const response = ev["response"];
        const id = typeof response === "object" && response !== null ? str((response as Record<string, unknown>)["id"]) : "";
        if (id) {
          currentReplyId = id;
          callbacks.onReplyStarted(id);
        }
        callbacks.patchState({ state: "thinking" });
        break;
      }
      case "output_audio_buffer.cleared": {
        // The provider dropped the queued audio of a reply. Record the reply before anything else, so its late
        // captions are refused even when none was shown yet; cut only when it is the reply that is playing.
        const id = str(ev["response_id"]) || currentReplyId;
        if (!id) break;
        const wasCurrent = id === currentReplyId;
        markCancelled(id);
        if (wasCurrent) callbacks.onReplyCancelled(id);
        break;
      }
      case "response.done": {
        const response = ev["response"];
        const record = typeof response === "object" && response !== null ? (response as Record<string, unknown>) : {};
        const id = str(record["id"]);
        const status = str(record["status"]);
        if (id && (status === "cancelled" || status === "failed")) {
          const first = !cancelledReplies.has(id);
          markCancelled(id);
          // A stale cancellation (another reply already started) must not cut the reply that is playing.
          if (first && status === "cancelled" && id === currentReplyId) callbacks.onReplyCancelled(id);
        }
        if (!id || id === currentReplyId) {
          currentReplyId = null;
          callbacks.patchState({ state: "listening" });
          callbacks.onResponseDone?.();
        }
        break;
      }
      case "response.function_call_arguments.done": {
        handleToolCall(ev);
        break;
      }
      default:
        break;
    }
  };

  return {
    cancelCurrentReply() {
      const id = currentReplyId;
      if (id) markCancelled(id);
      sendByokDataChannelJson(dataChannel, { type: "response.cancel" });
      sendByokDataChannelJson(dataChannel, { type: "output_audio_buffer.clear" });
      return id;
    },
    sendTypedInput(text) {
      const sent = sendByokDataChannelJson(dataChannel, {
        type: "conversation.item.create",
        item: { type: "message", role: "user", content: [{ type: "input_text", text }] },
      });
      return sent && sendByokDataChannelJson(dataChannel, { type: "response.create" });
    },
  };
}

// ---------------------------------------------------------------------------
// Tool cards and on-screen approval of client tools. Nothing is ever approved by voice.
// ---------------------------------------------------------------------------

export interface LiveToolApprovalDeps {
  /** Changes whenever the session behind the call or the thread it is bound to changes. */
  readonly generation: () => string;
  /** Changes with every session of the call. A provider's call ids are unique within one session only. */
  readonly session: () => number;
  readonly channel: () => RTCDataChannel | null;
  /** The call's current binding, or null when no call is running. */
  readonly binding: () => { readonly mode: LiveVoiceMode | null; readonly activeThreadId: string | null } | null;
  readonly dispatchMessage: (
    threadId: string,
    text: string,
  ) => Promise<{ readonly ok: boolean; readonly code?: "thread_not_found" | "send_failed" }>;
}

export interface LiveToolApprovals {
  /**
   * Shows a tool call as a card; pending is set when it waits for the person. Several can wait at once.
   * Returns the card's id, or null when the provider repeated a call id of this session (the first card stands).
   */
  readonly show: (callId: string, card: LiveVoiceToolCard, pending: LiveVoicePendingToolConfirmation | null, replyId: string | null) => string | null;
  /**
   * The person pressed the card's primary button. revision is the card revision that was on screen: the click
   * counts only for exactly that card, and the text sent is exactly the text it showed.
   */
  readonly approve: (id: string, revision: number) => Promise<void>;
  /** Returns false when the id is not a waiting client approval. */
  readonly decline: (id: string) => boolean;
  /** The call ended, reconnected or moved to another target: every waiting approval is declined. */
  readonly declineAll: () => void;
}

export function createLiveToolApprovals(deps: LiveToolApprovalDeps): LiveToolApprovals {
  const pending = new Map<string, LiveVoicePendingToolConfirmation>();
  // Every proposal gets an id of its own. The provider's call id is reusable (after a reconnect, or by a
  // provider that repeats itself), so it never names a card: a later call can then neither replace what an
  // earlier card shows nor be mistaken for it when an earlier send finishes.
  let proposalSerial = 0;
  // Every call id this session showed, kept for the whole session and independent of what the transcript
  // still holds: a repeat is never a new proposal, however long ago the first one was.
  const seenCalls = new Set<string>();
  let seenSession = deps.session();
  const settle = (id: string, entry: LiveVoicePendingToolConfirmation, state: "running" | "done" | "failed" | "declined", key: string) =>
    settleLiveActivity(id, { activity: "thread_send", state, title: { key, params: { thread: entry.threadTitle } } });
  const decline = (id: string, reason: string, reply: boolean): boolean => {
    const entry = pending.get(id);
    if (!entry) return false;
    pending.delete(id);
    settle(id, entry, "declined", "liveVoiceOrb.notSent");
    sendByokToolOutput(deps.channel(), entry.callId, JSON.stringify({ ok: false, declined: true, reason }), reply);
    return true;
  };
  return {
    show(callId, card, entry, replyId) {
      const session = deps.session();
      if (session !== seenSession) {
        seenSession = session;
        seenCalls.clear();
      }
      // A proposal is immutable: a second call with the same id is not a new proposal and changes no card.
      if (seenCalls.has(callId)) return null;
      seenCalls.add(callId);
      // A request whose card left the transcript can no longer be read, so it can no longer be approved.
      for (const waiting of [...pending.keys()]) {
        if (!getLiveActivity(waiting)) decline(waiting, "The request left the screen before the user confirmed.", false);
      }
      proposalSerial += 1;
      const id = "call:" + proposalSerial + ":" + callId;
      upsertLiveActivity(id, {
        activity: card.activity,
        state: card.state,
        title: card.title,
        ...(card.target ? { target: card.target } : {}),
        ...(card.rows ? { rows: card.rows } : {}),
        ...(card.machineName ? { meta: { machineName: card.machineName } } : {}),
        ...(entry ? { approval: { text: entry.text, risk: "external" as const } } : {}),
        ...(replyId && !entry ? { groupId: replyId } : {}),
      });
      if (entry) pending.set(id, entry);
      return id;
    },
    async approve(id, revision) {
      const entry = pending.get(id);
      const binding = deps.binding();
      const shown = getLiveActivity(id);
      if (!entry || !binding || shown?.state !== "needs_approval" || shown.revision !== revision || shown.approval?.text !== entry.text) return;
      // Thread Live proposes only for the thread it is bound to; a proposal for a thread it left is void.
      if (binding.mode === "thread_live" && binding.activeThreadId !== entry.threadId) {
        decline(id, "The call moved to another thread before the user confirmed.", true);
        return;
      }
      pending.delete(id);
      const generation = deps.generation();
      const channel = deps.channel();
      settle(id, entry, "running", "liveVoiceOrb.sendingTo");
      const result = await deps.dispatchMessage(entry.threadId, entry.text);
      // The card records what happened to the message wherever it is now: still live, or archived by a new
      // session. Its id belongs to this proposal alone, so a later card can never be settled in its place.
      if (result.ok) settle(id, entry, "done", "liveVoiceOrb.sentTo");
      else settle(id, entry, "failed", result.code === "thread_not_found" ? "liveVoiceOrb.cardThreadNotFound" : "liveVoiceOrb.sendFailed");
      // The session or the bound thread may have changed while the message was sent: the tool result must not
      // start a reply in another context.
      if (generation !== deps.generation()) return;
      sendByokToolOutput(
        channel,
        entry.callId,
        JSON.stringify(result.ok ? { ok: true, sent: true, threadId: entry.threadId } : { ok: false, error: result.code ?? "send_failed" }),
      );
    },
    decline: (id) => decline(id, "User declined confirmation.", true),
    declineAll() {
      for (const id of [...pending.keys()]) decline(id, "The call moved on before the user confirmed.", false);
    },
  };
}

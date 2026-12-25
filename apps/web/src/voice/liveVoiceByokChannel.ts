// WebRTC peer offer creation and the OpenAI Realtime "oai-events" DataChannel of a Live call.
// liveVoiceByokEvents.ts turns the channel's events into timeline events and tool cards.
import type { LiveV2ProviderEvent, LiveVoiceMode, LiveVoiceSessionState } from "@goat2/contracts-rs";
import type { LiveTimelineEvent } from "@goat2/client/live-transcript";
import { attachLocalStreamMeter } from "./liveVoiceAudioMeter.ts";
import { getLiveActivity, settleLiveActivity, upsertLiveActivity } from "./liveVoiceTimeline.ts";
import type { LiveVoicePendingToolConfirmation, LiveVoiceToolCard, LiveVoiceWorkspaceContextSource } from "./liveVoiceContext.ts";

export interface LiveWebRtcOffer {
  readonly peer: RTCPeerConnection;
  readonly dataChannel: RTCDataChannel;
  readonly media: MediaStream | null;
  readonly sdpOffer: string;
  /** Wires the events channel (liveVoiceByokEvents.ts) once its code is there; null on a route whose events the host
   * reads. Await it only after the session holds the peer and the microphone, so that hanging up releases them. */
  readonly wireEvents: Promise<WireEvents> | null;
}

export type WireEvents = typeof import("./liveVoiceByokEvents.ts").wireByokDataChannel;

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
  /** The page reads the provider's events: their code loads while the microphone opens. */
  readonly providerEvents: boolean;
  /** Opens the microphone, or null where the browser has none to offer. The session owns that call. */
  readonly openMicrophone: () => Promise<MediaStream | null>;
  readonly onRemoteStream: (stream: MediaStream) => void;
  /** The audio path is gone for good. The browser does not repair it. */
  readonly onFailed: () => void;
}): Promise<LiveWebRtcOffer | null> {
  if (typeof RTCPeerConnection === "undefined") return null;
  const peer = new RTCPeerConnection();
  let media: MediaStream | null = null;
  const wireEvents = options.providerEvents ? import("./liveVoiceByokEvents.ts").then((m) => m.wireByokDataChannel) : null;
  wireEvents?.catch(() => undefined); // reported where it is awaited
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
    return { peer, dataChannel, media, sdpOffer: offer.sdp ?? "", wireEvents };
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

// What a Live call does with the events of its OpenAI Realtime channel. Only a call on that channel needs it, so
// liveVoiceSession.ts loads it while the microphone opens, and wires the channel before the answer is applied (#7115).
import type { LiveVoiceInitialItem, LiveVoiceMode } from "@goat2/contracts-rs";
import { adaptLegacyLiveEvent, type LegacyLiveEvent } from "@goat2/client/live-transcript";
import { duckAssistantOutput, restoreAssistantOutput } from "./liveVoiceAudioMeter.ts";
import { wrapUntrustedWorkspaceContext } from "./liveVoiceContext.ts";
import { buildByokSessionInstructions, evaluateLiveVoiceToolCall, liveVoiceByokTools } from "./liveVoiceTools.ts";
import { sendByokDataChannelJson, sendByokToolOutput, type ByokChannelHandle, type ByokDataChannelCallbacks } from "./liveVoiceByokChannel.ts";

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

/**
 * Turns provider events into timeline events (through the shared v1 adapter) and tool calls into cards, and tracks
 * reply generations so a late cancellation or a cancelled reply's tail can never touch the next reply.
 */
export function wireByokDataChannel(
  dataChannel: RTCDataChannel,
  mode: LiveVoiceMode,
  initialItems: () => readonly LiveVoiceInitialItem[],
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
    for (const item of callbacks.forward ? [] : initialItems()) {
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

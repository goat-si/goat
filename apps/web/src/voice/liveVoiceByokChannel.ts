// WebRTC peer offer creation and BYOK OpenAI Realtime `oai-events` DataChannel wiring
// extracted from `liveVoiceSession.ts` to keep session lifecycle and transport wiring modular.
import type { LiveVoiceInitialItem, LiveVoiceMode, LiveVoiceSessionState } from "@goat2/contracts-rs";
import {
  duckAssistantOutput,
  restoreAssistantOutput,
} from "./liveVoiceAudioMeter.ts";
import {
  buildByokSessionInstructions,
  evaluateLiveVoiceToolCall,
  liveVoiceByokTools,
  wrapUntrustedWorkspaceContext,
  type LiveVoicePendingToolConfirmation,
  type LiveVoiceWorkspaceContextSource,
} from "./liveVoiceContext.ts";

export interface ByokDataChannelCallbacks {
  readonly isCurrent: () => boolean;
  readonly getState: () => {
    readonly state: LiveVoiceSessionState;
    readonly turnId: number;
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
  readonly patchState: (patch: {
    readonly state?: LiveVoiceSessionState;
    readonly vadActive?: boolean;
    readonly pendingToolConfirmation?: LiveVoicePendingToolConfirmation | null;
  }) => void;
  readonly appendCaption: (
    role: "user" | "assistant" | "system",
    text: string,
    turnId: number,
    done: boolean,
    appendDelta?: boolean,
  ) => void;
  readonly onEndCallRequested: () => void;
  readonly onResponseDone?: () => void;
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

export function wireByokDataChannel(
  dataChannel: RTCDataChannel,
  mode: LiveVoiceMode,
  initialItems: readonly LiveVoiceInitialItem[],
  callbacks: ByokDataChannelCallbacks,
): void {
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
      sendByokDataChannelJson(dataChannel, {
        type: "session.update",
        session: {
          type: "realtime",
          instructions: buildByokSessionInstructions(source),
          tools: liveVoiceByokTools(mode),
          tool_choice: "auto",
        },
      });
    }
    for (const item of initialItems) {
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

  dataChannel.onmessage = (msg: MessageEvent) => {
    if (!callbacks.isCurrent() || typeof msg.data !== "string") return;
    let ev: Record<string, unknown>;
    try {
      ev = JSON.parse(msg.data) as Record<string, unknown>;
    } catch {
      return;
    }
    const type = typeof ev["type"] === "string" ? ev["type"] : "";
    const snap = callbacks.getState();
    switch (type) {
      case "input_audio_buffer.speech_started": {
        if (snap.state === "speaking") {
          duckAssistantOutput(callbacks.getAudioElement());
        }
        callbacks.patchState({ vadActive: true });
        break;
      }
      case "input_audio_buffer.speech_stopped": {
        restoreAssistantOutput(callbacks.getAudioElement());
        callbacks.patchState({ vadActive: false, state: "thinking" });
        break;
      }
      case "response.created": {
        restoreAssistantOutput(callbacks.getAudioElement());
        callbacks.patchState({ state: "thinking" });
        break;
      }
      case "response.audio_transcript.delta":
      case "response.output_audio_transcript.delta": {
        const delta = typeof ev["delta"] === "string" ? ev["delta"] : "";
        if (delta) {
          callbacks.patchState({ state: "speaking" });
          callbacks.appendCaption("assistant", delta, snap.turnId, false, true);
        }
        break;
      }
      case "response.audio_transcript.done":
      case "response.output_audio_transcript.done": {
        const transcript = typeof ev["transcript"] === "string" ? ev["transcript"] : "";
        if (transcript.trim()) {
          callbacks.appendCaption("assistant", transcript, snap.turnId, true);
        }
        break;
      }
      case "conversation.item.input_audio_transcription.completed": {
        const transcript = typeof ev["transcript"] === "string" ? ev["transcript"] : "";
        if (transcript.trim()) {
          callbacks.appendCaption("user", transcript, snap.turnId, true);
        }
        break;
      }
      case "response.done": {
        callbacks.patchState({ state: "listening" });
        callbacks.onResponseDone?.();
        break;
      }
      case "response.function_call_arguments.done": {
        const callId = typeof ev["call_id"] === "string" ? ev["call_id"] : "";
        const name = typeof ev["name"] === "string" ? ev["name"] : "";
        const rawArgs = typeof ev["arguments"] === "string" ? ev["arguments"] : "{}";
        if (!callId || !name) break;
        const source = callbacks.getContextSource({
          mode,
          threadId: snap.activeThreadId,
          botId: snap.activeBotId,
          botName: snap.botName,
        });
        if (!source) {
          sendByokToolOutput(dataChannel, callId, JSON.stringify({ error: "Workspace context unavailable." }));
          break;
        }
        const outcome = evaluateLiveVoiceToolCall(callId, name, rawArgs, source);
        if (outcome.kind === "confirm") {
          callbacks.patchState({ pendingToolConfirmation: outcome.pending });
        } else {
          const shouldReply = name !== "stay_silent" && !outcome.endCall;
          sendByokToolOutput(dataChannel, callId, outcome.output, shouldReply);
          if (outcome.endCall) {
            callbacks.onEndCallRequested();
          }
        }
        break;
      }
      default:
        break;
    }
  };
}

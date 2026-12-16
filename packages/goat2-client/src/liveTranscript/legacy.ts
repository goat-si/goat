import type { LiveVoiceServerEvent, LiveVoiceTransportKind } from "@goat2/contracts-rs";
import type { LiveTimelineEvent } from "./types.ts";

type Byok = {
  type:
    | "response.audio_transcript.delta"
    | "response.output_audio_transcript.delta"
    | "conversation.item.input_audio_transcription.delta"
    | "response.audio_transcript.done"
    | "response.output_audio_transcript.done"
    | "conversation.item.input_audio_transcription.completed"
    | "input_audio_buffer.speech_started";
  item_id?: string;
  response_id?: string;
  content_index?: number;
  delta?: string;
  transcript?: string;
};
export type LegacyLiveEvent =
  | LiveVoiceServerEvent
  | { type: "partial"; committed: string; tentative: string; revision: number }
  | Byok
  | { type: "partial" | "final"; text: string };
export function adaptLegacyLiveEvent(
  transport: LiveVoiceTransportKind | "unknown",
  event: LegacyLiveEvent,
  atMs: number,
): LiveTimelineEvent | null {
  switch (event.type) {
    case "partial":
    case "final":
      return {
        kind: "transcript",
        role: "user",
        mode: event.type === "partial" ? "replace" : "final",
        ...("revision" in event
          ? { text: event.committed + event.tentative, previewRevision: event.revision }
          : { text: event.text }),
        atMs,
      };
    case "transcript_delta":
    case "transcript_done":
    case "assistant_text_delta": {
      const role = event.type === "assistant_text_delta" ? "assistant" : event.role;
      if (role !== "assistant" && role !== "user") return null;
      const mode =
        event.type === "transcript_done"
          ? "final"
          : transport === "composable_pipeline" && event.type === "transcript_delta"
            ? "replace"
            : "append";
      return {
        kind: "transcript",
        role,
        turnId: String(event.turnId),
        mode: transport === "unknown" && mode === "append" ? "legacy_unknown" : mode,
        text: event.type === "transcript_done" ? event.text : event.delta,
        sourceKind: event.type === "assistant_text_delta" ? "text" : "audio",
        flatCodex: transport === "codex_webrtc_v3_byos",
        atMs,
      };
    }
    case "vad":
      return event.event === "speech_start"
        ? { kind: "speech_start", role: "user", turnId: String(event.turnId), atMs }
        : null;
    case "barge_in_ack":
      return { kind: "barge_in", atMs, cancelledTurn: String(event.cancelledTurnId) };
    case "turn_started":
      return { kind: "turn_started", turnId: String(event.turnId), atMs };
    case "closed":
      return { kind: "call_end", atMs };
    case "input_audio_buffer.speech_started":
      return { kind: "speech_start", role: "user", itemId: event.item_id, atMs };
    case "conversation.item.input_audio_transcription.delta":
    case "conversation.item.input_audio_transcription.completed":
    case "response.audio_transcript.delta":
    case "response.audio_transcript.done":
    case "response.output_audio_transcript.delta":
    case "response.output_audio_transcript.done": {
      const role = event.type.startsWith("conversation.") ? "user" : "assistant";
      const final = !event.type.endsWith(".delta");
      const key = event.item_id ?? event.response_id;
      const itemId =
        role === "assistant" && key ? JSON.stringify([key, event.content_index ?? 0]) : key;
      return {
        kind: "transcript",
        role,
        itemId,
        utteranceId: event.response_id ?? event.item_id,
        outputGeneration: event.response_id,
        mode: final ? "final" : "append",
        sourceKind: "audio",
        text: (final ? event.transcript : event.delta) ?? "",
        atMs,
      };
    }
    default:
      return null;
  }
}

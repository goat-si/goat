import { it, expect } from "vitest";
import type { LiveVoiceTransportKind } from "@goat2/contracts-rs";
import {
  adaptLegacyLiveEvent,
  createLiveTimeline,
  reduceLiveTimeline,
  type LegacyLiveEvent,
} from "./index.ts";

const flat = { sessionId: "s", turnId: 1 };
const delta = (delta: string, role = "assistant"): LegacyLiveEvent => ({
  ...flat,
  type: "transcript_delta",
  delta,
  role,
});
const done = (text: string): LegacyLiveEvent => ({
  ...flat,
  type: "transcript_done",
  text,
  role: "assistant",
});
function play(
  events: LegacyLiveEvent[],
  transport: LiveVoiceTransportKind | "unknown" = "codex_webrtc_v3_byos",
) {
  let state = createLiveTimeline();
  for (const [at, event] of events.entries()) {
    const input = adaptLegacyLiveEvent(transport, event, at);
    if (input) state = reduceLiveTimeline(state, input);
  }
  state = reduceLiveTimeline(state, { kind: "tick", nowMs: 500 });
  return state.items.flatMap((i) => (i.kind === "utterance" ? [i.text] : []));
}
it("uses OpenAI item + content identities and response grouping, preserves repeated words", () => {
  const part = {
    type: "response.output_audio_transcript.delta",
    item_id: "i",
    response_id: "r",
    delta: "very ",
  } as const;
  const end = {
    type: "response.output_audio_transcript.done",
    item_id: "i",
    response_id: "r",
    transcript: "very very good",
  } as const;
  expect(
    play(
      [
        { type: "input_audio_buffer.speech_started", item_id: "u" },
        part,
        { type: "conversation.item.input_audio_transcription.delta", item_id: "u", delta: "hi" },
        { ...part, delta: "very good" },
        end,
        end,
        { ...part, content_index: 1, delta: "!" },
        {
          type: "conversation.item.input_audio_transcription.completed",
          item_id: "u",
          transcript: "hello",
        },
      ],
      "byok_realtime",
    ),
  ).toEqual(["hello", "very very good!"]);
});

it("quarantines ambiguous flat output after cancellation while accepting the preceding user final", () => {
  const ack = {
    type: "barge_in_ack",
    sessionId: "s",
    cancelledTurnId: 1,
    activeTurnId: 2,
    reason: "vad",
  } as const;
  expect(
    play([
      delta("old "),
      ack,
      { ...flat, type: "transcript_done", role: "user", text: "U" },
      { type: "transcript_delta", sessionId: "s", turnId: 2, role: "assistant", delta: "stale" },
      { type: "turn_started", sessionId: "s", turnId: 2 },
      done("old stale"),
      { type: "transcript_done", sessionId: "s", turnId: 2, role: "assistant", text: "new" },
    ]),
  ).toEqual(["old", "U", "new"]);
});
it("restores an expired user reservation ahead of the reply", () => {
  const start = adaptLegacyLiveEvent(
    "byok_realtime",
    { type: "input_audio_buffer.speech_started", item_id: "u" },
    0,
  )!;
  const end = adaptLegacyLiveEvent(
    "byok_realtime",
    {
      type: "conversation.item.input_audio_transcription.completed",
      item_id: "u",
      transcript: "long speech",
    },
    9200,
  )!;
  const reply = adaptLegacyLiveEvent(
    "byok_realtime",
    {
      type: "response.output_audio_transcript.done",
      item_id: "i",
      response_id: "r",
      transcript: "reply",
    },
    9000,
  )!;
  const state = [start, { kind: "tick", nowMs: 8000 } as const, reply, end].reduce(
    reduceLiveTimeline,
    createLiveTimeline(),
  );
  expect(state.items.map((i) => i.kind === "utterance" && i.role)).toEqual(["user", "assistant"]);
});

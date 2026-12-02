import type { Goat2PenConnectionTarget } from "@goat/client-runtime/connection";
import { EnvironmentId, VOICE_TRANSCRIPTION_SAMPLE_RATE_HZ } from "@goat/contracts";
import {
  encodeMonoPcm16Wav,
  type EnvironmentVoiceRequestContext,
} from "@goat/client-runtime/voice-input";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  expoFetch: vi.fn(),
  uploadPenBody: vi.fn(),
  penAwareFetch: vi.fn(),
}));

vi.mock("expo/fetch", () => ({
  fetch: mocks.expoFetch,
}));

vi.mock("../../connection/penHttpTunnel", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../connection/penHttpTunnel")>();
  return {
    ...actual,
    uploadPenBody: mocks.uploadPenBody,
    penAwareFetch: mocks.penAwareFetch,
  };
});

import {
  createMobileRemoteVoiceTranscriber,
  transcribeMobileLocalModel,
} from "./mobileSpeechRequest";

const environmentId = EnvironmentId.make("pen-voice-env");
const penTarget = {
  _tag: "Goat2PenConnectionTarget",
  environmentId,
  label: "Mac Studio",
  connectionId: "pen:aaaaaaaaaaaaaaaaaaaaaaaaaa",
  nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
  noisePub: "B".repeat(43),
  relays: ["wss://relay.example"],
  phoneKeyRef: "goat.pen.key.aaaaaaaaaaaaaaaaaaaaaaaaaa",
} as unknown as Goat2PenConnectionTarget;

const penVoiceContext: EnvironmentVoiceRequestContext = {
  prepared: {
    environmentId,
    label: "Mac Studio",
    target: penTarget,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
  },
};

function makeValidWav(): Uint8Array {
  const wav = encodeMonoPcm16Wav(
    [new Float32Array(VOICE_TRANSCRIPTION_SAMPLE_RATE_HZ)],
    VOICE_TRANSCRIPTION_SAMPLE_RATE_HZ,
  );
  if (!wav) throw new Error("Invalid WAV fixture");
  return wav.bytes;
}

beforeEach(() => {
  mocks.expoFetch.mockReset();
  mocks.uploadPenBody.mockReset();
  mocks.penAwareFetch.mockReset();
});

describe("mobileSpeechRequest over Pen", () => {
  it("routes createMobileRemoteVoiceTranscriber through Pen.upload and never hits global fetch", async () => {
    const fetchSpy = vi.spyOn(globalThis, "fetch");
    try {
      mocks.uploadPenBody
        .mockResolvedValueOnce({ status: 200, headers: {}, contentType: "application/json", body: "{}" })
        .mockResolvedValueOnce({
          status: 200,
          headers: { "content-type": "application/json" },
          contentType: "application/json",
          body: JSON.stringify({ text: "  hello over pen  " }),
        });

      const transcriber = createMobileRemoteVoiceTranscriber({
        locale: "en-US",
        resolveContext: () => penVoiceContext,
        readAudioBytes: async () => makeValidWav(),
      });
      const signal = new AbortController().signal;
      const prepared = await transcriber.prepare({ signal });
      const transcript = await prepared.transcribe("file:///voice.wav", { signal });

      expect(transcript).toBe("hello over pen");
      expect(fetchSpy).not.toHaveBeenCalled();
      expect(mocks.expoFetch).not.toHaveBeenCalled();
      expect(mocks.uploadPenBody).toHaveBeenNthCalledWith(
        1,
        expect.objectContaining({
          target: penTarget,
          path: "/api/voice/prewarm",
          method: "POST",
        }),
      );
      expect(mocks.uploadPenBody).toHaveBeenNthCalledWith(
        2,
        expect.objectContaining({
          target: penTarget,
          path: "/api/voice/transcribe",
          method: "POST",
          headers: { "Content-Type": "application/json" },
        }),
      );
    } finally {
      fetchSpy.mockRestore();
    }
  });

  it("routes transcribeMobileLocalModel through Pen.upload without calling expoFetch on pen.invalid", async () => {
    mocks.uploadPenBody.mockResolvedValueOnce({
      status: 200,
      headers: { "content-type": "application/json" },
      contentType: "application/json",
      body: JSON.stringify({ text: "local model transcript" }),
    });

    const result = await transcribeMobileLocalModel(
      penVoiceContext,
      {
        audioBase64: "AAAA",
        mimeType: "audio/wav",
        sampleRateHz: VOICE_TRANSCRIPTION_SAMPLE_RATE_HZ,
        durationMs: 100,
        locale: "en-US",
      },
      new AbortController().signal,
      () => true,
    );

    expect(result.text).toBe("local model transcript");
    expect(mocks.expoFetch).not.toHaveBeenCalled();
    expect(mocks.uploadPenBody).toHaveBeenCalledWith(
      expect.objectContaining({
        target: penTarget,
        path: "/api/voice/environment/transcribe",
        method: "POST",
        headers: { "Content-Type": "application/json" },
      }),
    );
  });
});

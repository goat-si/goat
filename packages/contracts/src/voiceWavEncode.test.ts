import { describe, expect, it } from "vite-plus/test";
import { VOICE_TRANSCRIPTION_SAMPLE_RATE_HZ } from "./voice.ts";
import { encodeMonoPcm16Wav } from "./voiceWav.ts";

function ascii(bytes: Uint8Array, offset: number, length: number): string {
  return String.fromCharCode(...bytes.subarray(offset, offset + length));
}

function pcmSamples(wav: ReturnType<typeof encodeMonoPcm16Wav>): number[] {
  if (!wav) return [];
  const view = new DataView(wav.bytes.buffer, wav.bytes.byteOffset);
  return Array.from({ length: wav.sampleCount }, (_, index) => view.getInt16(44 + index * 2, true));
}

describe("encodeMonoPcm16Wav", () => {
  it("writes a 44-byte mono PCM16 header at the transcription rate by default", () => {
    const wav = encodeMonoPcm16Wav([new Float32Array([0, 0.5, -0.5, 1])], 24_000);
    expect(wav).not.toBeNull();
    if (!wav) return;
    const view = new DataView(wav.bytes.buffer);
    expect(ascii(wav.bytes, 0, 4)).toBe("RIFF");
    expect(view.getUint32(4, true)).toBe(36 + 4 * 2);
    expect(ascii(wav.bytes, 8, 8)).toBe("WAVEfmt ");
    expect([view.getUint32(16, true), view.getUint16(20, true), view.getUint16(22, true)]).toEqual([16, 1, 1]);
    expect([view.getUint32(24, true), view.getUint32(28, true)]).toEqual([24_000, 48_000]);
    expect([view.getUint16(32, true), view.getUint16(34, true)]).toEqual([2, 16]);
    expect(ascii(wav.bytes, 36, 4)).toBe("data");
    expect(view.getUint32(40, true)).toBe(8);
    expect([0, 1, 2, 3].map((index) => view.getInt16(44 + index * 2, true))).toEqual([0, 16_384, -16_384, 32_767]);
    expect(wav).toMatchObject({ sampleCount: 4, sampleRateHz: VOICE_TRANSCRIPTION_SAMPLE_RATE_HZ, durationMs: 1 });
  });

  it("clamps out-of-range samples to the PCM16 limits", () => {
    const wav = encodeMonoPcm16Wav([new Float32Array([2, -2, 1, -1])], 24_000);
    const view = new DataView(wav!.bytes.buffer);
    expect([0, 1, 2, 3].map((index) => view.getInt16(44 + index * 2, true))).toEqual([32_767, -32_768, 32_767, -32_768]);
  });

  it.each([
    ["no chunks", [], 24_000, undefined],
    ["only empty chunks", [new Float32Array(0), new Float32Array(0)], 24_000, undefined],
    ["a zero input rate", [new Float32Array(4)], 0, undefined],
    ["a negative input rate", [new Float32Array(4)], -48_000, undefined],
    ["a NaN input rate", [new Float32Array(4)], Number.NaN, undefined],
    ["an infinite input rate", [new Float32Array(4)], Number.POSITIVE_INFINITY, undefined],
    ["a zero output rate", [new Float32Array(4)], 24_000, 0],
    ["a NaN output rate", [new Float32Array(4)], 24_000, Number.NaN],
  ] as const)("returns null for %s", (_name, chunks, inputRate, outputRate) => {
    expect(encodeMonoPcm16Wav(chunks, inputRate, outputRate)).toBeNull();
  });

  it("turns NaN and infinite samples into silence and the limits", () => {
    const samples = new Float32Array([Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, -0, 1e-9, 0.99999, -0.99999]);
    expect(pcmSamples(encodeMonoPcm16Wav([samples], 24_000))).toEqual([0, 32_767, -32_768, 0, 0, 32_767, -32_768]);
  });

  it.each([
    [48_000, undefined, [0, 29_061, 9_879, -25_704, -18_617, 19_375]],
    [44_100, undefined, [0, 27_426, 14_942, -18_216, -25_349, 4_036, 29_141]],
    [16_000, undefined, [0, 12_665, 22_353, 29_061, 26_658, 20_264, 9_879, -3_604, -15_465, -25_704, -27_884, -25_521, -18_617, -5_875, 6_789, 19_375, 25_886, 29_141]],
    [24_000, 16_000, [0, 24_030, 25_456, -233, -25_704, -23_795, 496, 24_258]],
  ])("resamples %i Hz to %s Hz the same however the input is split", (inputRate, outputRate, expected) => {
    const samples = Float32Array.from({ length: 12 }, (_, index) => Math.sin(index * 0.7) * 0.9);
    for (const chunks of [[samples], [samples.subarray(0, 5), samples.subarray(5, 6), samples.subarray(6)]]) {
      expect(pcmSamples(encodeMonoPcm16Wav(chunks, inputRate, outputRate))).toEqual(expected);
    }
  });
});

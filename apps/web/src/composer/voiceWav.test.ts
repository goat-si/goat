// voiceWav.ts: header and sample cases, and a parity sweep comparing the local encoder and base64 helper byte for
// byte with GOAT 1's packages/contracts/src/voiceWav.ts over same-rate, integer-stride, fractional and upsampled
// input split across chunk boundaries.
import { describe, expect, it } from "vitest";
import { VOICE_TRANSCRIPTION_SAMPLE_RATE_HZ } from "../../../../packages/contracts/src/voice.ts";
import * as v1 from "../../../../packages/contracts/src/voiceWav.ts";
import { encodeMonoPcm16Wav, uint8ArrayToBase64 } from "./voiceWav.ts";

function seededSamples(count: number, seed: number, amplitude = 1.25): Float32Array {
  const samples = new Float32Array(count);
  let state = seed >>> 0;
  for (let index = 0; index < count; index += 1) {
    state = (Math.imul(state, 1_664_525) + 1_013_904_223) >>> 0;
    samples[index] = (state / 0xffff_ffff) * 2 * amplitude - amplitude;
  }
  return samples;
}

function splitInto(samples: Float32Array, sizes: readonly number[]): Float32Array[] {
  const chunks: Float32Array[] = [];
  let offset = 0;
  for (const size of sizes) {
    chunks.push(samples.subarray(offset, Math.min(samples.length, offset + size)));
    offset += size;
  }
  if (offset < samples.length) chunks.push(samples.subarray(offset));
  return chunks;
}

function ascii(bytes: Uint8Array, offset: number, length: number): string {
  return String.fromCharCode(...bytes.subarray(offset, offset + length));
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
  ] as const)("returns null for %s, as GOAT 1 does", (_name, chunks, inputRate, outputRate) => {
    expect(encodeMonoPcm16Wav(chunks, inputRate, outputRate)).toBeNull();
    expect(v1.encodeMonoPcm16Wav(chunks, inputRate, outputRate)).toBeNull();
  });

  it("matches GOAT 1 byte for byte across rates and chunk splits", () => {
    const inputRates = [24_000, 48_000, 96_000, 44_100, 22_050, 16_000, 8_000, 11_025, 32_000];
    const outputRates: Array<number | undefined> = [undefined, 24_000, 16_000, 44_100, 7];
    const lengths = [1, 2, 3, 127, 480, 4_097];
    const splits = [[], [1], [0, 5, 0, 17], [64, 64, 64], [4_096, 1]];
    let seed = 1;
    for (const length of lengths) {
      const samples = seededSamples(length, seed++);
      for (const sizes of splits) {
        const chunks = splitInto(samples, sizes);
        for (const inputRate of inputRates) {
          for (const outputRate of outputRates) {
            const label = `length=${length} split=${sizes.join("/")} in=${inputRate} out=${outputRate}`;
            const local = encodeMonoPcm16Wav(chunks, inputRate, outputRate);
            const original = v1.encodeMonoPcm16Wav(chunks, inputRate, outputRate);
            expect(local === null, label).toBe(original === null);
            if (!local || !original) continue;
            expect([local.sampleCount, local.sampleRateHz, local.durationMs], label).toEqual([
              original.sampleCount,
              original.sampleRateHz,
              original.durationMs,
            ]);
            expect(Buffer.from(local.bytes).equals(Buffer.from(original.bytes)), label).toBe(true);
          }
        }
      }
    }
  });

  it("matches GOAT 1 for tiny rates and special sample values", () => {
    const tiny = [seededSamples(3, 7)];
    for (const [inputRate, outputRate] of [[1, 7], [0.5, 3], [7, 1], [3, 0.5], [2.5, 4]] as const) {
      const local = encodeMonoPcm16Wav(tiny, inputRate, outputRate);
      const original = v1.encodeMonoPcm16Wav(tiny, inputRate, outputRate);
      expect(local?.durationMs, `${inputRate}->${outputRate}`).toBe(original?.durationMs);
      expect(Buffer.from(local!.bytes).equals(Buffer.from(original!.bytes)), `${inputRate}->${outputRate}`).toBe(true);
    }
    const special = new Float32Array([Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, -0, 1e-9, -1e-9, 0.99999, -0.99999]);
    for (const inputRate of [24_000, 48_000, 44_100, 16_000]) {
      const local = encodeMonoPcm16Wav([special, special.subarray(3)], inputRate);
      const original = v1.encodeMonoPcm16Wav([special, special.subarray(3)], inputRate);
      expect(Buffer.from(local!.bytes).equals(Buffer.from(original!.bytes)), String(inputRate)).toBe(true);
    }
  });
});

describe("uint8ArrayToBase64", () => {
  it("encodes 200000 bytes across chunk boundaries", () => {
    const bytes = Uint8Array.from({ length: 200_000 }, (_, index) => index & 255);
    expect(uint8ArrayToBase64(bytes)).toBe(Buffer.from(bytes).toString("base64"));
  });
  it.each([0, 1, 2, 3, 4, 0x7fff, 0x8000, 0x8001, 70_001])("matches GOAT 1 and Buffer for %i bytes", (length) => {
    const bytes = new Uint8Array(length);
    for (let index = 0; index < length; index += 1) bytes[index] = (index * 131 + 7) & 0xff;
    const encoded = uint8ArrayToBase64(bytes);
    expect(encoded).toBe(v1.uint8ArrayToBase64(bytes));
    expect(encoded).toBe(Buffer.from(bytes).toString("base64"));
  });

  it("encodes a subarray view, as the composer sends the PCM after the header", () => {
    const wav = encodeMonoPcm16Wav([seededSamples(9_000, 42)], 48_000)!;
    const pcm = wav.bytes.subarray(44);
    expect(uint8ArrayToBase64(pcm)).toBe(v1.uint8ArrayToBase64(pcm));
    expect(uint8ArrayToBase64(pcm)).toBe(Buffer.from(pcm).toString("base64"));
  });
});

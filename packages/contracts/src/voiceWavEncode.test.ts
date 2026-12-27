import { describe, expect, it } from "vite-plus/test";
import { VOICE_TRANSCRIPTION_SAMPLE_RATE_HZ } from "./voice.ts";
import { encodeMonoPcm16Wav } from "./voiceWav.ts";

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
});

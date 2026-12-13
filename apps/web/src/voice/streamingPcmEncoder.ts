// Lifted from GOAT 1 apps/web/src/speech/streamingPcmEncoder.ts @ 916b5ccc1b2 (verbatim logic; constants from the
// lifted v1 contracts): resamples microphone Float32 audio to 16 kHz little-endian PCM16 in one-second frames.
import { VOICE_STREAM_MAX_AUDIO_BYTES, VOICE_STREAM_SAMPLE_RATE_HZ } from "../../../../packages/contracts/src/voice.ts";

const DEFAULT_FRAME_MS = 1_000;
const MIN_INPUT_SAMPLE_RATE_HZ = 8_000;
const MAX_INPUT_SAMPLE_RATE_HZ = 384_000;

export class StreamingPcmEncoder {
  private readonly window: Float32Array;
  private readonly ratio: number;
  private readonly frameBytes: number;
  // Returning false from onFrame stops consuming input after the current complete frame.
  private readonly onFrame: (frame: Uint8Array) => unknown;
  private frame: Uint8Array;
  private view: DataView;
  private frameOffset = 0;
  private inputCount = 0;
  private outputCount = 0;
  private ended = false;
  private paused = false;

  constructor(
    inputRate: number,
    onFrame: (frame: Uint8Array) => unknown,
    frameMs = DEFAULT_FRAME_MS,
  ) {
    this.onFrame = onFrame;
    if (
      !Number.isFinite(inputRate) ||
      inputRate < MIN_INPUT_SAMPLE_RATE_HZ ||
      inputRate > MAX_INPUT_SAMPLE_RATE_HZ
    )
      throw new Error("Unsupported microphone sample rate.");
    const clampedMs = Math.max(20, Math.min(1_000, Math.round(frameMs)));
    this.frameBytes = Math.max(640, Math.round((VOICE_STREAM_SAMPLE_RATE_HZ * clampedMs) / 1_000) * 2);
    this.frame = new Uint8Array(this.frameBytes);
    this.view = new DataView(this.frame.buffer);
    this.ratio = inputRate / VOICE_STREAM_SAMPLE_RATE_HZ;
    this.window = new Float32Array(Math.ceil(inputRate / VOICE_STREAM_SAMPLE_RATE_HZ) + 4);
  }

  push(samples: Float32Array) {
    if (this.ended) throw new Error("Audio encoder is closed.");
    this.paused = false;
    let consumed = 0;
    for (const sample of samples) {
      this.window[this.inputCount % this.window.length] = sample;
      this.inputCount++;
      consumed++;
      this.drain(false);
      if (this.paused) break;
    }
    return consumed;
  }

  finish() {
    if (this.ended) return;
    this.ended = true;
    if (this.inputCount === 0) return;
    this.drain(true);
    if (this.frameOffset > 0) this.onFrame(this.frame.slice(0, this.frameOffset));
    this.frameOffset = 0;
  }

  private drain(final: boolean) {
    const target = Math.min(
      VOICE_STREAM_MAX_AUDIO_BYTES / 2,
      Math.max(1, Math.round(this.inputCount / this.ratio)),
    );
    while (this.outputCount < target) {
      const source = this.outputCount * this.ratio;
      const leftIndex = Math.floor(source);
      if (leftIndex >= this.inputCount) break;
      const fraction = source - leftIndex;
      if (!final && fraction !== 0 && leftIndex + 1 >= this.inputCount) break;
      const left = this.window[leftIndex % this.window.length] ?? 0;
      const right =
        leftIndex + 1 < this.inputCount
          ? (this.window[(leftIndex + 1) % this.window.length] ?? left)
          : left;
      const sample = fraction === 0 ? left : Math.fround(left + (right - left) * fraction);
      const clamped = Math.max(-1, Math.min(1, sample));
      const pcm = Math.round(clamped < 0 ? clamped * 0x8000 : clamped * 0x7fff);
      this.view.setInt16(this.frameOffset, pcm, true);
      this.frameOffset += 2;
      this.outputCount++;
      if (this.frameOffset === this.frame.byteLength) {
        const keepGoing = this.onFrame(this.frame);
        this.frame = new Uint8Array(this.frameBytes);
        this.view = new DataView(this.frame.buffer);
        this.frameOffset = 0;
        if (keepGoing === false) {
          this.paused = true;
          break;
        }
      }
    }
  }
}

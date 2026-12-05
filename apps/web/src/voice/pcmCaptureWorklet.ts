// AudioWorklet that hands the microphone to the page as mono Float32 slices. It replaces GOAT 1's deprecated
// ScriptProcessorNode (v1 apps/web/src/lib/voiceRecorder.ts:246 @ 916b5ccc1b2): same 2048-sample slices, same mono mix
// (voiceRecorder.ts:280-286). "flush" posts the partial slice and answers "flushed" so a stop loses no audio.
declare abstract class AudioWorkletProcessor {
  readonly port: MessagePort;
  constructor();
}
declare function registerProcessor(name: string, processor: new () => AudioWorkletProcessor): void;

const SLICE_SAMPLES = 2048;

class GoatPcmCapture extends AudioWorkletProcessor {
  private slice = new Float32Array(SLICE_SAMPLES);
  private filled = 0;

  constructor() {
    super();
    this.port.onmessage = (event: MessageEvent) => {
      if (event.data !== "flush") return;
      this.flush();
      this.port.postMessage({ type: "flushed" });
    };
  }

  process(inputs: Float32Array[][]): boolean {
    const channels = inputs[0];
    const first = channels?.[0];
    if (!channels || !first) return true;
    for (let i = 0; i < first.length; i++) {
      let sum = 0;
      for (const channel of channels) sum += channel[i] ?? 0;
      this.slice[this.filled++] = sum / channels.length;
      if (this.filled === SLICE_SAMPLES) this.flush();
    }
    return true;
  }

  private flush() {
    if (this.filled === 0) return;
    const samples = this.slice.slice(0, this.filled);
    this.filled = 0;
    this.port.postMessage({ type: "samples", samples }, [samples.buffer]);
  }
}

registerProcessor("goat-pcm-capture", GoatPcmCapture);
export {};

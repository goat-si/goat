// Test fakes for the AudioWorklet microphone capture and the host speech relay socket (jsdom has neither).
import { vi } from "vitest";

export interface FakePort { onmessage: ((event: { data: unknown }) => void) | null; postMessage: (message: unknown) => void }

export class FakeSocket {
  static readonly OPEN = 1;
  static instances: FakeSocket[] = [];
  readyState = 0;
  binaryType = "blob";
  sent: Array<string | ArrayBufferLike | ArrayBufferView> = [];
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  readonly url: string;
  constructor(url: string) { this.url = url; FakeSocket.instances.push(this); queueMicrotask(() => { this.readyState = 1; this.onopen?.(); }); }
  send(data: string | ArrayBufferLike | ArrayBufferView) { this.sent.push(data); }
  close() { this.readyState = 3; }
  emit(event: object) { this.onmessage?.({ data: JSON.stringify(event) }); }
  controls() { return this.sent.filter((item): item is string => typeof item === "string").map((item) => JSON.parse(item) as { type: string }); }
  binaryBytes() { return this.sent.filter((item) => typeof item !== "string").reduce((sum, item) => sum + (item as ArrayBufferView).byteLength, 0); }
}

export interface FakeMicrophone {
  readonly stopped: ReturnType<typeof vi.fn>;
  /** The capture worklet of the current recording. */
  worklet: { port: FakePort } | null;
  /** Delivers seconds of a quiet tone at 48 kHz in 2048-sample slices, as the worklet does. */
  speak: (seconds: number) => void;
}

/** Installs a 48 kHz AudioContext with a working audioWorklet, AudioWorkletNode and getUserMedia. */
export function installFakeMicrophone(): FakeMicrophone {
  const mic: FakeMicrophone = {
    stopped: vi.fn(),
    worklet: null,
    speak: (seconds) => {
      const worklet = mic.worklet;
      if (worklet === null) throw new Error("speak() needs a recording: no capture worklet is running.");
      const total = Math.round(48_000 * seconds);
      for (let offset = 0; offset < total; offset += 2048) {
        const samples = new Float32Array(Math.min(2048, total - offset)).fill(0.1);
        worklet.port.onmessage?.({ data: { type: "samples", samples } });
      }
    },
  };
  vi.stubGlobal("AudioContext", class {
    sampleRate = 48_000;
    destination = {};
    audioWorklet = { addModule: vi.fn(async () => {}) };
    resume = vi.fn(async () => {});
    close = vi.fn(async () => {});
    createMediaStreamSource() { return { connect: vi.fn(), disconnect: vi.fn() }; }
    createGain() { return { gain: { value: 1 }, connect: vi.fn(), disconnect: vi.fn() }; }
  });
  vi.stubGlobal("AudioWorkletNode", class {
    port: FakePort = { onmessage: null, postMessage: (message: unknown) => { if (message === "flush") queueMicrotask(() => this.port.onmessage?.({ data: { type: "flushed" } })); } };
    constructor() { mic.worklet = this; }
    connect = vi.fn(); disconnect = vi.fn();
  });
  Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: { getUserMedia: vi.fn(async () => ({ getTracks: () => [{ stop: mic.stopped }] })) } });
  return mic;
}

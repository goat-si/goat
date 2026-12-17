// Microphone capture through an AudioWorklet. Constraints, the cold-microphone zero skip and the recording cap follow
// GOAT 1 apps/web/src/lib/voiceRecorder.ts:231-233,289-290,331-338 @ 916b5ccc1b2.
import workletUrl from "./pcmCaptureWorkletUrl.ts";

export interface VoiceCaptureOptions {
  /** Each mono slice as it arrives, after leading digital silence. */
  readonly onSamples: (samples: Float32Array, sampleRate: number) => void;
  /** The recording reached maxSeconds; the caller stops it. */
  readonly onLimit: () => void;
  /** No sound arrived within the first seconds; the microphone is already released. */
  readonly onNoInput: () => void;
  readonly maxSeconds: number;
  /** False once the caller gave up on this start (cancel, unmount, scope change). */
  readonly isCurrent: () => boolean;
}

export interface VoiceCapture {
  readonly sampleRate: number;
  /** Flushes the worklet, releases the microphone and returns every captured slice. */
  readonly stop: () => Promise<Float32Array[]>;
  /** Releases the microphone at once. */
  readonly cancel: () => void;
}

export class VoiceCaptureCancelled extends Error {
  override readonly name = "VoiceCaptureCancelled";
}

const FLUSH_WAIT_MS = 250;
/** GOAT 1 voiceRecorder.ts:9-10: a working microphone delivers its first non-zero sample well within this. */
const FIRST_AUDIO_SIGNAL_TIMEOUT_MS = 4_000;

let activeVoiceCaptures = 0;
const voiceActivityListeners = new Set<() => void>();

export function isVoiceActive(): boolean {
  return activeVoiceCaptures > 0;
}

export function subscribeVoiceActivity(listener: () => void): () => void {
  voiceActivityListeners.add(listener);
  return () => {
    voiceActivityListeners.delete(listener);
  };
}

function noteVoiceCaptureDelta(delta: 1 | -1): void {
  const prev = activeVoiceCaptures > 0;
  activeVoiceCaptures = Math.max(0, activeVoiceCaptures + delta);
  if ((activeVoiceCaptures > 0) !== prev) {
    for (const listener of voiceActivityListeners) listener();
  }
}

export function voiceCaptureSupported(): boolean {
  return typeof navigator !== "undefined" && typeof navigator.mediaDevices?.getUserMedia === "function" &&
    typeof AudioContext !== "undefined" && typeof AudioWorkletNode !== "undefined";
}

/** The microphone every Live call and dictation asks for: one channel with the browser's echo, noise and level processing. */
export const LIVE_MIC_CONSTRAINTS: MediaTrackConstraints = { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true };

/** Opens the microphone with LIVE_MIC_CONSTRAINTS. A device that cannot meet them (OverconstrainedError) opens plain. */
export async function openLiveMicrophone(devices: MediaDevices): Promise<MediaStream> {
  let audio: MediaTrackConstraints | true = LIVE_MIC_CONSTRAINTS;
  for (;;) {
    try {
      return await devices.getUserMedia({ audio });
    } catch (error) {
      if (audio === true || !(error instanceof Error) || error.name !== "OverconstrainedError") throw error;
      audio = true;
    }
  }
}

export async function startVoiceCapture(options: VoiceCaptureOptions): Promise<VoiceCapture> {
  const stream = await openLiveMicrophone(navigator.mediaDevices);
  noteVoiceCaptureDelta(1);
  let context: AudioContext | null = null;
  let released = false;
  let firstSignalDeadline: ReturnType<typeof setTimeout> | null = null;
  const release = () => {
    if (released) return;
    released = true;
    noteVoiceCaptureDelta(-1);
    if (firstSignalDeadline !== null) clearTimeout(firstSignalDeadline);
    firstSignalDeadline = null;
    stream.getTracks().forEach((track) => track.stop());
    source?.disconnect();
    node?.disconnect();
    gain?.disconnect();
    if (node) node.port.onmessage = null;
    if (context) void context.close().catch(() => undefined);
  };
  let source: MediaStreamAudioSourceNode | null = null;
  let node: AudioWorkletNode | null = null;
  let gain: GainNode | null = null;
  const assertCurrent = () => {
    if (!options.isCurrent()) {
      release();
      throw new VoiceCaptureCancelled();
    }
  };
  try {
    assertCurrent();
    context = new AudioContext({ latencyHint: "interactive" });
    await context.resume();
    assertCurrent();
    await context.audioWorklet.addModule(workletUrl);
    assertCurrent();
    const sampleRate = context.sampleRate;
    const limit = Math.round(sampleRate * options.maxSeconds);
    const chunks: Float32Array[] = [];
    let sampleCount = 0;
    let hasSignal = false;
    let limitReached = false;
    let flushed: (() => void) | null = null;
    source = context.createMediaStreamSource(stream);
    node = new AudioWorkletNode(context, "goat-pcm-capture", { numberOfInputs: 1, numberOfOutputs: 1, outputChannelCount: [1] });
    gain = context.createGain();
    gain.gain.value = 0;
    node.port.onmessage = (event: MessageEvent) => {
      const data = event.data as { readonly type?: string; readonly samples?: Float32Array };
      if (data.type === "flushed") {
        flushed?.();
        return;
      }
      if (data.type !== "samples" || !(data.samples instanceof Float32Array) || limitReached || released) return;
      // Cold microphones produce exact zeroes; keep quiet real input and all later silence.
      if (!hasSignal && data.samples.every((sample) => sample === 0)) return;
      hasSignal = true;
      if (firstSignalDeadline !== null) clearTimeout(firstSignalDeadline);
      firstSignalDeadline = null;
      const samples = data.samples.length > limit - sampleCount ? data.samples.slice(0, limit - sampleCount) : data.samples;
      chunks.push(samples);
      sampleCount += samples.length;
      options.onSamples(samples, sampleRate);
      if (sampleCount >= limit) {
        limitReached = true;
        queueMicrotask(options.onLimit);
      }
    };
    // The worklet runs only while its output is pulled; a muted gain keeps it in the graph without playback.
    source.connect(node);
    node.connect(gain);
    gain.connect(context.destination);
    firstSignalDeadline = setTimeout(() => {
      firstSignalDeadline = null;
      if (hasSignal || released) return;
      release();
      options.onNoInput();
    }, FIRST_AUDIO_SIGNAL_TIMEOUT_MS);
    const activeNode = node;
    return {
      sampleRate,
      stop: async () => {
        if (!released) {
          await new Promise<void>((resolve) => {
            const timer = setTimeout(resolve, FLUSH_WAIT_MS);
            flushed = () => {
              clearTimeout(timer);
              resolve();
            };
            activeNode.port.postMessage("flush");
          });
        }
        release();
        return chunks;
      },
      cancel: release,
    };
  } catch (error) {
    release();
    throw error;
  }
}

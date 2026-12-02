export const PCM16_SAMPLE_RATE_HZ = 16_000;
export const PCM16_CHANNELS = 1;
export const PCM16_BYTES_PER_SAMPLE = 2;
export const SPEECH_BACKPRESSURE_LIMIT_BYTES = 128 * 1024;

export type SpeechBackendMode = "gpu" | "cpu";

export type SpeechFallbackReason =
  | "gpu_init_failed"
  | "device_lost"
  | "out_of_memory"
  | "worker_crash";

export interface SpeechSessionOptions {
  readonly sessionId: string;
  readonly sampleRateHz?: number;
  readonly locale?: string;
}

export interface SpeechFeedResult {
  readonly accepted: boolean;
  readonly bufferedBytes: number;
  readonly limitBytes: number;
  readonly droppedBytes: number;
}

export type SpeechBridgeEvent =
  | {
      readonly type: "ready";
      readonly sessionId: string;
      readonly sampleRateHz: number;
      readonly locale: string | null;
      readonly mode: SpeechBackendMode;
      readonly limitBytes: number;
    }
  | {
      readonly type: "partial";
      readonly sessionId: string;
      readonly text: string;
      readonly mode: SpeechBackendMode;
    }
  | {
      readonly type: "final";
      readonly sessionId: string;
      readonly text: string;
      readonly totalBytes: number;
      readonly mode: SpeechBackendMode;
    }
  | {
      readonly type: "backpressure";
      readonly sessionId: string;
      readonly bufferedBytes: number;
      readonly limitBytes: number;
      readonly droppedBytes: number;
    }
  | {
      readonly type: "fallback";
      readonly sessionId: string;
      readonly fromMode: SpeechBackendMode;
      readonly toMode: SpeechBackendMode;
      readonly reason: SpeechFallbackReason;
      readonly detail: string;
    }
  | {
      readonly type: "error";
      readonly sessionId: string;
      readonly code: string;
      readonly message: string;
    }
  | {
      readonly type: "closed";
      readonly sessionId: string;
      readonly reason: "finished" | "cancelled" | "disposed" | "error";
    };

export class SpeechBackendCrashError extends Error {
  readonly kind: SpeechFallbackReason;
  readonly recoverableOnCpu: boolean;

  constructor(
    kind: SpeechFallbackReason,
    message: string,
    recoverableOnCpu = true,
  ) {
    super(message);
    this.name = "SpeechBackendCrashError";
    this.kind = kind;
    this.recoverableOnCpu = recoverableOnCpu;
  }
}

export interface SpeechTranscriptionBackend {
  readonly mode: SpeechBackendMode;
  transcribeChunk(
    sessionId: string,
    pcm16: Uint8Array,
    sampleRateHz: number,
    signal: AbortSignal,
  ): Promise<string | null>;
  finish(
    sessionId: string,
    totalBytes: number,
    signal: AbortSignal,
  ): Promise<string>;
  cancel?(sessionId: string): Promise<void> | void;
  dispose?(): Promise<void> | void;
}

export interface SpeechWorkerBridgeOptions {
  readonly gpuBackend?: SpeechTranscriptionBackend;
  readonly cpuBackend: SpeechTranscriptionBackend;
  readonly maxBufferedBytes?: number;
  readonly onEvent?: (event: SpeechBridgeEvent) => void;
}

export interface SpeechBridgeStatus {
  readonly available: true;
  readonly state: "ready";
  readonly activeMode: SpeechBackendMode;
  readonly fallbackActive: boolean;
  readonly activeSessions: number;
  readonly maxBufferedBytes: number;
}

export type SpeechBridgeEventListener = (event: SpeechBridgeEvent) => void;

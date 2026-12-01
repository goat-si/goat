import {
  PCM16_BYTES_PER_SAMPLE,
  PCM16_SAMPLE_RATE_HZ,
  SPEECH_BACKPRESSURE_LIMIT_BYTES,
  SpeechBackendCrashError,
  type SpeechBackendMode,
  type SpeechBridgeEvent,
  type SpeechFeedResult,
  type SpeechSessionOptions,
  type SpeechTranscriptionBackend,
  type SpeechWorkerBridgeOptions,
} from "./types.ts";

const MIN_SAMPLE_RATE_HZ = 8_000;
const MAX_SAMPLE_RATE_HZ = 48_000;

interface Deferred<T> {
  readonly promise: Promise<T>;
  readonly resolve: (value: T) => void;
  readonly reject: (reason: unknown) => void;
}

function createDeferred<T>(): Deferred<T> {
  let resolveFn: ((value: T) => void) | undefined;
  let rejectFn: ((reason: unknown) => void) | undefined;
  const promise = new Promise<T>((resolve, reject) => {
    resolveFn = resolve;
    rejectFn = reject;
  });
  return {
    promise,
    resolve: (value: T) => {
      resolveFn?.(value);
    },
    reject: (reason: unknown) => {
      rejectFn?.(reason);
    },
  };
}

interface SessionState {
  readonly sessionId: string;
  readonly sampleRateHz: number;
  readonly locale: string | null;
  readonly abortController: AbortController;
  readonly queue: Uint8Array[];
  bufferedBytes: number;
  highWaterBytes: number;
  totalProcessedBytes: number;
  finishing: boolean;
  cancelled: boolean;
  closed: boolean;
  pumping: boolean;
  finishDeferred: Deferred<string> | null;
  pumpIdleDeferred: Deferred<void> | null;
}

/**
 * Coordinates PCM16 speech transcription sessions with strict per-session 128 KiB backpressure
 * accounting and automatic GPU-to-CPU crash fallback.
 */
export class SpeechWorkerBridge {
  readonly #gpuBackend: SpeechTranscriptionBackend | undefined;
  readonly #cpuBackend: SpeechTranscriptionBackend;
  readonly #maxBufferedBytes: number;
  readonly #onEvent: ((event: SpeechBridgeEvent) => void) | undefined;
  readonly #sessions = new Map<string, SessionState>();
  #activeMode: SpeechBackendMode;
  #fallbackActive = false;
  #disposed = false;

  constructor(options: SpeechWorkerBridgeOptions) {
    this.#gpuBackend = options.gpuBackend;
    this.#cpuBackend = options.cpuBackend;
    const configuredLimit = options.maxBufferedBytes ?? SPEECH_BACKPRESSURE_LIMIT_BYTES;
    if (!Number.isInteger(configuredLimit) || configuredLimit <= 0) {
      throw new RangeError("maxBufferedBytes must be a positive integer");
    }
    this.#maxBufferedBytes = Math.min(configuredLimit, SPEECH_BACKPRESSURE_LIMIT_BYTES);
    this.#onEvent = options.onEvent;
    this.#activeMode = options.gpuBackend !== undefined ? "gpu" : "cpu";
  }

  activeMode(): SpeechBackendMode {
    return this.#activeMode;
  }

  isFallbackActive(): boolean {
    return this.#fallbackActive;
  }

  activeSessionCount(): number {
    return this.#sessions.size;
  }

  maxBufferedBytes(): number {
    return this.#maxBufferedBytes;
  }

  sessionHighWaterBytes(sessionId: string): number {
    return this.#sessions.get(sessionId)?.highWaterBytes ?? 0;
  }

  startSession(options: SpeechSessionOptions): void {
    if (this.#disposed) {
      throw new Error("speech worker bridge has been disposed");
    }
    const sessionId = options.sessionId.trim();
    if (sessionId.length === 0 || sessionId.length > 128) {
      throw new RangeError("sessionId must be between 1 and 128 characters");
    }
    if (this.#sessions.has(sessionId)) {
      throw new Error(`speech session already active: ${sessionId}`);
    }
    const sampleRateHz = options.sampleRateHz ?? PCM16_SAMPLE_RATE_HZ;
    if (
      !Number.isInteger(sampleRateHz) ||
      sampleRateHz < MIN_SAMPLE_RATE_HZ ||
      sampleRateHz > MAX_SAMPLE_RATE_HZ
    ) {
      throw new RangeError(
        `sampleRateHz must be an integer between ${MIN_SAMPLE_RATE_HZ} and ${MAX_SAMPLE_RATE_HZ}`,
      );
    }

    const state: SessionState = {
      sessionId,
      sampleRateHz,
      locale: options.locale ?? null,
      abortController: new AbortController(),
      queue: [],
      bufferedBytes: 0,
      highWaterBytes: 0,
      totalProcessedBytes: 0,
      finishing: false,
      cancelled: false,
      closed: false,
      pumping: false,
      finishDeferred: null,
      pumpIdleDeferred: null,
    };
    this.#sessions.set(sessionId, state);

    this.#emit({
      type: "ready",
      sessionId,
      sampleRateHz,
      locale: state.locale,
      mode: this.#activeMode,
      limitBytes: this.#maxBufferedBytes,
    });
  }

  feedPcm16(sessionId: string, chunk: Uint8Array): SpeechFeedResult {
    const state = this.#requireActiveSession(sessionId);
    if (state.finishing || state.cancelled || state.closed) {
      this.#emit({
        type: "error",
        sessionId,
        code: "session_ending",
        message: "cannot feed PCM16 audio into an ending speech session",
      });
      return {
        accepted: false,
        bufferedBytes: state.bufferedBytes,
        limitBytes: this.#maxBufferedBytes,
        droppedBytes: chunk.byteLength,
      };
    }

    if (chunk.byteLength === 0 || chunk.byteLength % PCM16_BYTES_PER_SAMPLE !== 0) {
      this.#emit({
        type: "error",
        sessionId,
        code: "invalid_pcm16",
        message: "PCM16 audio chunk must be non-empty with an even byte length",
      });
      return {
        accepted: false,
        bufferedBytes: state.bufferedBytes,
        limitBytes: this.#maxBufferedBytes,
        droppedBytes: chunk.byteLength,
      };
    }

    if (state.bufferedBytes + chunk.byteLength > this.#maxBufferedBytes) {
      this.#emit({
        type: "backpressure",
        sessionId,
        bufferedBytes: state.bufferedBytes,
        limitBytes: this.#maxBufferedBytes,
        droppedBytes: chunk.byteLength,
      });
      return {
        accepted: false,
        bufferedBytes: state.bufferedBytes,
        limitBytes: this.#maxBufferedBytes,
        droppedBytes: chunk.byteLength,
      };
    }

    state.queue.push(chunk.slice());
    state.bufferedBytes += chunk.byteLength;
    if (state.bufferedBytes > state.highWaterBytes) {
      state.highWaterBytes = state.bufferedBytes;
    }
    this.#ensurePump(state);

    return {
      accepted: true,
      bufferedBytes: state.bufferedBytes,
      limitBytes: this.#maxBufferedBytes,
      droppedBytes: 0,
    };
  }

  async finishSession(sessionId: string): Promise<string> {
    const state = this.#requireActiveSession(sessionId);
    if (state.cancelled || state.closed) {
      throw new Error(`speech session already closed: ${sessionId}`);
    }
    if (state.finishDeferred !== null) {
      return state.finishDeferred.promise;
    }
    state.finishing = true;
    state.finishDeferred = createDeferred<string>();
    this.#ensurePump(state);
    return state.finishDeferred.promise;
  }

  async cancelSession(
    sessionId: string,
    closeReason: "cancelled" | "disposed" = "cancelled",
  ): Promise<void> {
    const state = this.#sessions.get(sessionId);
    if (state === undefined || state.closed) {
      return;
    }

    state.cancelled = true;
    state.abortController.abort(new Error(`speech session ${closeReason}`));

    // Drop queued (not yet in-flight) PCM16 chunks immediately.
    let droppedQueued = 0;
    for (const chunk of state.queue) {
      droppedQueued += chunk.byteLength;
    }
    state.queue.length = 0;
    state.bufferedBytes = Math.max(0, state.bufferedBytes - droppedQueued);

    if (state.pumping) {
      if (state.pumpIdleDeferred === null) {
        state.pumpIdleDeferred = createDeferred<void>();
      }
      await state.pumpIdleDeferred.promise;
    }

    if (state.finishDeferred !== null) {
      state.finishDeferred.reject(new Error(`speech session ${closeReason}: ${sessionId}`));
      state.finishDeferred = null;
    }

    const activeBackend = this.#currentBackend();
    if (activeBackend.cancel !== undefined) {
      await activeBackend.cancel(sessionId);
    }

    if (!state.closed) {
      state.closed = true;
      this.#sessions.delete(sessionId);
      this.#emit({
        type: "closed",
        sessionId,
        reason: closeReason,
      });
    }
  }

  async dispose(): Promise<void> {
    if (this.#disposed) {
      return;
    }
    this.#disposed = true;
    const sessionIds = Array.from(this.#sessions.keys());
    for (const sessionId of sessionIds) {
      await this.cancelSession(sessionId, "disposed");
    }
    if (this.#gpuBackend?.dispose !== undefined) {
      await this.#gpuBackend.dispose();
    }
    if (this.#cpuBackend.dispose !== undefined) {
      await this.#cpuBackend.dispose();
    }
  }

  #requireActiveSession(sessionId: string): SessionState {
    const state = this.#sessions.get(sessionId);
    if (state === undefined) {
      throw new Error(`unknown speech session: ${sessionId}`);
    }
    return state;
  }

  #currentBackend(): SpeechTranscriptionBackend {
    if (this.#activeMode === "gpu" && this.#gpuBackend !== undefined) {
      return this.#gpuBackend;
    }
    return this.#cpuBackend;
  }

  #emit(event: SpeechBridgeEvent): void {
    this.#onEvent?.(event);
  }

  #ensurePump(state: SessionState): void {
    if (state.pumping || state.closed) {
      return;
    }
    state.pumping = true;
    void this.#runPump(state);
  }

  async #runPump(state: SessionState): Promise<void> {
    try {
      while (!state.cancelled && !state.closed) {
        const nextChunk = state.queue.shift();
        if (nextChunk !== undefined) {
          try {
            const partial = await this.#runWithGpuFallback(state.sessionId, (backend) =>
              backend.transcribeChunk(
                state.sessionId,
                nextChunk,
                state.sampleRateHz,
                state.abortController.signal,
              ),
            );
            state.totalProcessedBytes += nextChunk.byteLength;
            if (!state.cancelled && partial !== null && partial.length > 0) {
              this.#emit({
                type: "partial",
                sessionId: state.sessionId,
                text: partial,
                mode: this.#activeMode,
              });
            }
          } catch (err: unknown) {
            if (!state.cancelled) {
              const message = err instanceof Error ? err.message : String(err);
              this.#emit({
                type: "error",
                sessionId: state.sessionId,
                code: "transcription_failed",
                message,
              });
            }
          } finally {
            state.bufferedBytes = Math.max(0, state.bufferedBytes - nextChunk.byteLength);
          }
          continue;
        }

        if (state.finishing) {
          const finishDeferred = state.finishDeferred;
          state.finishDeferred = null;
          try {
            const text = await this.#runWithGpuFallback(state.sessionId, (backend) =>
              backend.finish(
                state.sessionId,
                state.totalProcessedBytes,
                state.abortController.signal,
              ),
            );
            if (!state.cancelled) {
              state.closed = true;
              this.#sessions.delete(state.sessionId);
              this.#emit({
                type: "final",
                sessionId: state.sessionId,
                text,
                totalBytes: state.totalProcessedBytes,
                mode: this.#activeMode,
              });
              this.#emit({
                type: "closed",
                sessionId: state.sessionId,
                reason: "finished",
              });
              finishDeferred?.resolve(text);
            }
          } catch (err: unknown) {
            state.closed = true;
            this.#sessions.delete(state.sessionId);
            const message = err instanceof Error ? err.message : String(err);
            this.#emit({
              type: "error",
              sessionId: state.sessionId,
              code: "transcription_failed",
              message,
            });
            this.#emit({
              type: "closed",
              sessionId: state.sessionId,
              reason: "finished",
            });
            finishDeferred?.reject(err);
          }
          break;
        }

        // Queue is empty and session is still open; pause pumping until more audio or finish arrives.
        break;
      }
    } finally {
      state.pumping = false;
      const idleDeferred = state.pumpIdleDeferred;
      state.pumpIdleDeferred = null;
      idleDeferred?.resolve();
    }
  }

  async #runWithGpuFallback<T>(
    sessionId: string,
    operation: (backend: SpeechTranscriptionBackend) => Promise<T>,
  ): Promise<T> {
    const backend = this.#currentBackend();
    try {
      return await operation(backend);
    } catch (err: unknown) {
      if (
        this.#activeMode === "gpu" &&
        err instanceof SpeechBackendCrashError &&
        err.recoverableOnCpu
      ) {
        this.#activeMode = "cpu";
        this.#fallbackActive = true;
        this.#emit({
          type: "fallback",
          sessionId,
          fromMode: "gpu",
          toMode: "cpu",
          reason: err.kind,
          detail: err.message,
        });
        return await operation(this.#cpuBackend);
      }
      throw err;
    }
  }
}

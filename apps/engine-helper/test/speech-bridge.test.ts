import assert from "node:assert/strict";
import { test } from "node:test";

import {
  SPEECH_BACKPRESSURE_LIMIT_BYTES,
  SpeechBackendCrashError,
  SpeechWorkerBridge,
  type SpeechBridgeEvent,
  type SpeechTranscriptionBackend,
} from "../src/speech/index.ts";

function createMockBackend(
  mode: "gpu" | "cpu",
  options?: {
    readonly failOnChunk?: SpeechBackendCrashError;
    readonly gate?: Promise<void>;
    readonly onChunkStart?: () => void;
    readonly onCancel?: (sessionId: string) => void;
    readonly onDispose?: () => void;
  },
): SpeechTranscriptionBackend {
  let chunkCount = 0;
  return {
    mode,
    async transcribeChunk(_sessionId, pcm16, _sampleRateHz, signal) {
      options?.onChunkStart?.();
      if (options?.gate !== undefined) {
        await Promise.race([
          options.gate,
          new Promise<void>((_, reject) => {
            if (signal.aborted) {
              reject(new Error("aborted"));
              return;
            }
            signal.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
          }),
        ]);
      }
      if (options?.failOnChunk !== undefined) {
        throw options.failOnChunk;
      }
      chunkCount += 1;
      return `${mode}-chunk-${chunkCount}:${pcm16.byteLength}b`;
    },
    async finish(_sessionId, totalBytes) {
      return `${mode}-final:${totalBytes}b`;
    },
    cancel(sessionId) {
      options?.onCancel?.(sessionId);
    },
    dispose() {
      options?.onDispose?.();
    },
  };
}

test("normal PCM16 stream emits ready, partial, final, and closed", async () => {
  const events: SpeechBridgeEvent[] = [];
  const bridge = new SpeechWorkerBridge({
    gpuBackend: createMockBackend("gpu"),
    cpuBackend: createMockBackend("cpu"),
    onEvent: (event) => events.push(event),
  });

  bridge.startSession({ sessionId: "sess-1", sampleRateHz: 16_000, locale: "en" });
  const r1 = bridge.feedPcm16("sess-1", new Uint8Array(3200));
  assert.equal(r1.accepted, true);

  const finalText = await bridge.finishSession("sess-1");
  assert.equal(finalText, "gpu-final:3200b");
  assert.equal(bridge.activeSessionCount(), 0);

  assert.deepEqual(
    events.map((e) => e.type),
    ["ready", "partial", "final", "closed"],
  );
  assert.deepEqual(events[0], {
    type: "ready",
    sessionId: "sess-1",
    sampleRateHz: 16_000,
    locale: "en",
    mode: "gpu",
    limitBytes: SPEECH_BACKPRESSURE_LIMIT_BYTES,
  });
  assert.deepEqual(events[2], {
    type: "final",
    sessionId: "sess-1",
    text: "gpu-final:3200b",
    totalBytes: 3200,
    mode: "gpu",
  });

  await bridge.dispose();
});

test("rejects odd-byte and empty non-PCM16 chunks without crashing session", async () => {
  const events: SpeechBridgeEvent[] = [];
  const bridge = new SpeechWorkerBridge({
    cpuBackend: createMockBackend("cpu"),
    onEvent: (event) => events.push(event),
  });

  bridge.startSession({ sessionId: "sess-odd" });
  const oddResult = bridge.feedPcm16("sess-odd", new Uint8Array(3));
  assert.equal(oddResult.accepted, false);
  assert.equal(oddResult.droppedBytes, 3);

  const emptyResult = bridge.feedPcm16("sess-odd", new Uint8Array(0));
  assert.equal(emptyResult.accepted, false);

  const validResult = bridge.feedPcm16("sess-odd", new Uint8Array(640));
  assert.equal(validResult.accepted, true);

  const finalText = await bridge.finishSession("sess-odd");
  assert.equal(finalText, "cpu-final:640b");
  const invalidErrors = events.filter((e) => e.type === "error" && e.code === "invalid_pcm16");
  assert.equal(invalidErrors.length, 2);

  await bridge.dispose();
});

test("enforces strict 128 KiB backpressure bound and recovers once consumer drains", async () => {
  let releaseGate: (() => void) | undefined;
  const gate = new Promise<void>((resolve) => {
    releaseGate = resolve;
  });
  let startedResolve: (() => void) | undefined;
  const chunkStarted = new Promise<void>((resolve) => {
    startedResolve = resolve;
  });

  const events: SpeechBridgeEvent[] = [];
  const bridge = new SpeechWorkerBridge({
    cpuBackend: createMockBackend("cpu", {
      gate,
      onChunkStart: () => startedResolve?.(),
    }),
    onEvent: (event) => events.push(event),
  });

  bridge.startSession({ sessionId: "sess-bp" });

  // Fill exactly 128 KiB (64 KiB in-flight + 64 KiB queued).
  const first = bridge.feedPcm16("sess-bp", new Uint8Array(64 * 1024));
  assert.equal(first.accepted, true);
  await chunkStarted;

  const second = bridge.feedPcm16("sess-bp", new Uint8Array(64 * 1024));
  assert.equal(second.accepted, true);
  assert.equal(second.bufferedBytes, SPEECH_BACKPRESSURE_LIMIT_BYTES);

  // Pushing even 4 KiB more MUST be rejected with backpressure.
  const overflow = bridge.feedPcm16("sess-bp", new Uint8Array(4096));
  assert.equal(overflow.accepted, false);
  assert.equal(overflow.bufferedBytes, SPEECH_BACKPRESSURE_LIMIT_BYTES);
  assert.equal(overflow.limitBytes, 131_072);
  assert.equal(overflow.droppedBytes, 4096);
  assert.ok(bridge.sessionHighWaterBytes("sess-bp") <= SPEECH_BACKPRESSURE_LIMIT_BYTES);

  const bpEvents = events.filter((e) => e.type === "backpressure");
  assert.equal(bpEvents.length, 1);
  assert.deepEqual(bpEvents[0], {
    type: "backpressure",
    sessionId: "sess-bp",
    bufferedBytes: 131_072,
    limitBytes: 131_072,
    droppedBytes: 4096,
  });

  // Release consumer gate, wait for drain, then feed another chunk and finish.
  releaseGate?.();
  await new Promise((resolve) => setTimeout(resolve, 10));

  const afterDrain = bridge.feedPcm16("sess-bp", new Uint8Array(1024));
  assert.equal(afterDrain.accepted, true);

  const finalText = await bridge.finishSession("sess-bp");
  assert.equal(finalText, `cpu-final:${128 * 1024 + 1024}b`);

  await bridge.dispose();
});

test("GPU crash triggers automatic CPU fallback and retries chunk cleanly", async () => {
  const events: SpeechBridgeEvent[] = [];
  const bridge = new SpeechWorkerBridge({
    gpuBackend: createMockBackend("gpu", {
      failOnChunk: new SpeechBackendCrashError("device_lost", "simulated gpu device lost"),
    }),
    cpuBackend: createMockBackend("cpu"),
    onEvent: (event) => events.push(event),
  });

  assert.equal(bridge.activeMode(), "gpu");
  assert.equal(bridge.isFallbackActive(), false);

  bridge.startSession({ sessionId: "sess-fb" });
  bridge.feedPcm16("sess-fb", new Uint8Array(1600));
  const finalText = await bridge.finishSession("sess-fb");

  assert.equal(finalText, "cpu-final:1600b");
  assert.equal(bridge.activeMode(), "cpu");
  assert.equal(bridge.isFallbackActive(), true);

  const fallbackEvent = events.find((e) => e.type === "fallback");
  assert.deepEqual(fallbackEvent, {
    type: "fallback",
    sessionId: "sess-fb",
    fromMode: "gpu",
    toMode: "cpu",
    reason: "device_lost",
    detail: "simulated gpu device lost",
  });

  const partialEvent = events.find((e) => e.type === "partial");
  assert.deepEqual(partialEvent, {
    type: "partial",
    sessionId: "sess-fb",
    text: "cpu-chunk-1:1600b",
    mode: "cpu",
  });

  await bridge.dispose();
});

test("cancelSession and dispose cleanly abort active work and invoke backend cleanup", async () => {
  const gate = new Promise<void>(() => {
    // Intentionally unresolved to verify abort interrupts blocked transcription.
  });
  let startedResolve: (() => void) | undefined;
  const started = new Promise<void>((resolve) => {
    startedResolve = resolve;
  });

  const cancelledIds: string[] = [];
  let cpuDisposed = false;
  let gpuDisposed = false;
  const events: SpeechBridgeEvent[] = [];

  const bridge = new SpeechWorkerBridge({
    gpuBackend: createMockBackend("gpu", {
      gate,
      onChunkStart: () => startedResolve?.(),
      onCancel: (id) => cancelledIds.push(id),
      onDispose: () => {
        gpuDisposed = true;
      },
    }),
    cpuBackend: createMockBackend("cpu", {
      onDispose: () => {
        cpuDisposed = true;
      },
    }),
    onEvent: (event) => events.push(event),
  });

  bridge.startSession({ sessionId: "sess-cancel" });
  bridge.feedPcm16("sess-cancel", new Uint8Array(2048));
  await started;

  await bridge.cancelSession("sess-cancel");
  assert.equal(bridge.activeSessionCount(), 0);
  assert.deepEqual(cancelledIds, ["sess-cancel"]);
  assert.ok(events.some((e) => e.type === "closed" && e.reason === "cancelled"));

  // Start another session and dispose bridge while active.
  bridge.startSession({ sessionId: "sess-dispose" });
  assert.equal(bridge.activeSessionCount(), 1);

  await bridge.dispose();
  assert.equal(bridge.activeSessionCount(), 0);
  assert.equal(gpuDisposed, true);
  assert.equal(cpuDisposed, true);
  assert.ok(
    events.some(
      (e) => e.type === "closed" && e.sessionId === "sess-dispose" && e.reason === "disposed",
    ),
  );
  assert.throws(() => bridge.startSession({ sessionId: "after-dispose" }));
});

test("finishSession succeeds without TypeError when pump is already idle", async () => {
  const events: SpeechBridgeEvent[] = [];
  let partialSeenResolve: (() => void) | undefined;
  const partialSeen = new Promise<void>((resolve) => {
    partialSeenResolve = resolve;
  });

  const bridge = new SpeechWorkerBridge({
    gpuBackend: createMockBackend("gpu"),
    cpuBackend: createMockBackend("cpu"),
    onEvent: (event) => {
      events.push(event);
      if (event.type === "partial") {
        partialSeenResolve?.();
      }
    },
  });

  bridge.startSession({ sessionId: "sess-idle-finish" });
  const feed = bridge.feedPcm16("sess-idle-finish", new Uint8Array(1600));
  assert.equal(feed.accepted, true);

  // Wait until the chunk is processed and the pump transitions back to idle.
  await partialSeen;
  await new Promise((resolve) => setTimeout(resolve, 10));

  const transcript = await bridge.finishSession("sess-idle-finish");
  assert.equal(transcript, "gpu-final:1600b");
  assert.equal(bridge.activeSessionCount(), 0);
  assert.deepEqual(
    events.map((e) => e.type),
    ["ready", "partial", "final", "closed"],
  );

  await bridge.dispose();
});

test("concurrent two-session GPU crash retries both sessions cleanly on CPU", async () => {
  let bothEnteredResolve: (() => void) | undefined;
  const bothEntered = new Promise<void>((resolve) => {
    bothEnteredResolve = resolve;
  });
  let releaseCrash: (() => void) | undefined;
  const crashGate = new Promise<void>((resolve) => {
    releaseCrash = resolve;
  });
  let inFlightCount = 0;

  const gpuBackend: SpeechTranscriptionBackend = {
    mode: "gpu",
    async transcribeChunk() {
      inFlightCount += 1;
      if (inFlightCount === 2) {
        bothEnteredResolve?.();
      }
      await crashGate;
      throw new SpeechBackendCrashError("device_lost", "concurrent gpu device lost");
    },
    async finish() {
      throw new SpeechBackendCrashError("device_lost", "concurrent gpu finish lost");
    },
  };

  const events: SpeechBridgeEvent[] = [];
  const bridge = new SpeechWorkerBridge({
    gpuBackend,
    cpuBackend: createMockBackend("cpu"),
    onEvent: (event) => events.push(event),
  });

  bridge.startSession({ sessionId: "sess-a" });
  bridge.startSession({ sessionId: "sess-b" });
  bridge.feedPcm16("sess-a", new Uint8Array(1024));
  bridge.feedPcm16("sess-b", new Uint8Array(2048));

  await bothEntered;
  releaseCrash?.();

  const [textA, textB] = await Promise.all([
    bridge.finishSession("sess-a"),
    bridge.finishSession("sess-b"),
  ]);

  assert.equal(textA, "cpu-final:1024b");
  assert.equal(textB, "cpu-final:2048b");
  assert.equal(bridge.activeMode(), "cpu");
  assert.equal(bridge.isFallbackActive(), true);
  assert.equal(
    events.filter((e) => e.type === "error" && e.code === "transcription_failed").length,
    0,
  );
  assert.equal(
    events.filter((e) => e.type === "fallback" && e.sessionId === "sess-a").length,
    1,
  );
  assert.equal(
    events.filter((e) => e.type === "fallback" && e.sessionId === "sess-b").length,
    1,
  );

  await bridge.dispose();
});

test("cancelSession during in-flight finishSession settles with cancellation for both resolve and reject", async () => {
  // Case 1: Backend finish resolves AFTER cancelSession is invoked.
  let finishEnteredResolve1: (() => void) | undefined;
  const finishEntered1 = new Promise<void>((resolve) => {
    finishEnteredResolve1 = resolve;
  });
  let releaseFinish1: (() => void) | undefined;
  const finishGate1 = new Promise<void>((resolve) => {
    releaseFinish1 = resolve;
  });

  const events1: SpeechBridgeEvent[] = [];
  const bridge1 = new SpeechWorkerBridge({
    cpuBackend: {
      mode: "cpu",
      async transcribeChunk() {
        return null;
      },
      async finish() {
        finishEnteredResolve1?.();
        await finishGate1;
        return "late-resolved-text";
      },
    },
    onEvent: (event) => events1.push(event),
  });

  bridge1.startSession({ sessionId: "sess-cancel-resolve" });
  const finishPromise1 = bridge1.finishSession("sess-cancel-resolve");
  // Attach rejection handler immediately to avoid unhandledRejection before assert.
  const finishAssertion1 = assert.rejects(() => finishPromise1, /cancelled/);
  await finishEntered1;

  const cancelPromise1 = bridge1.cancelSession("sess-cancel-resolve");
  releaseFinish1?.();
  await cancelPromise1;
  await finishAssertion1;

  assert.equal(events1.filter((e) => e.type === "error").length, 0);
  assert.equal(events1.filter((e) => e.type === "final").length, 0);
  assert.deepEqual(
    events1.filter((e) => e.type === "closed"),
    [{ type: "closed", sessionId: "sess-cancel-resolve", reason: "cancelled" }],
  );
  await bridge1.dispose();

  // Case 2: Backend finish rejects AFTER cancelSession is invoked.
  let finishEnteredResolve2: (() => void) | undefined;
  const finishEntered2 = new Promise<void>((resolve) => {
    finishEnteredResolve2 = resolve;
  });
  let releaseFinish2: (() => void) | undefined;
  const finishGate2 = new Promise<void>((resolve) => {
    releaseFinish2 = resolve;
  });

  const events2: SpeechBridgeEvent[] = [];
  const bridge2 = new SpeechWorkerBridge({
    cpuBackend: {
      mode: "cpu",
      async transcribeChunk() {
        return null;
      },
      async finish() {
        finishEnteredResolve2?.();
        await finishGate2;
        throw new Error("aborted in backend finish");
      },
    },
    onEvent: (event) => events2.push(event),
  });

  bridge2.startSession({ sessionId: "sess-cancel-reject" });
  const finishPromise2 = bridge2.finishSession("sess-cancel-reject");
  const finishAssertion2 = assert.rejects(() => finishPromise2, /cancelled/);
  await finishEntered2;

  const cancelPromise2 = bridge2.cancelSession("sess-cancel-reject");
  releaseFinish2?.();
  await cancelPromise2;
  await finishAssertion2;

  assert.equal(events2.filter((e) => e.type === "error").length, 0);
  assert.equal(events2.filter((e) => e.type === "final").length, 0);
  assert.deepEqual(
    events2.filter((e) => e.type === "closed"),
    [{ type: "closed", sessionId: "sess-cancel-reject", reason: "cancelled" }],
  );
  await bridge2.dispose();
});

test("cancelSession notifies every backend used across mid-session fallback and finish errors close with error", async () => {
  const gpuCancelled: string[] = [];
  const cpuCancelled: string[] = [];
  let gpuCallCount = 0;

  const gpuBackend: SpeechTranscriptionBackend = {
    mode: "gpu",
    async transcribeChunk() {
      gpuCallCount += 1;
      if (gpuCallCount === 1) {
        return "gpu-partial-1";
      }
      throw new SpeechBackendCrashError("out_of_memory", "gpu oom on chunk 2");
    },
    async finish() {
      return "gpu-final";
    },
    cancel(sessionId) {
      gpuCancelled.push(sessionId);
    },
  };

  let cpuChunkSeenResolve: (() => void) | undefined;
  const cpuChunkSeen = new Promise<void>((resolve) => {
    cpuChunkSeenResolve = resolve;
  });

  const cpuBackend: SpeechTranscriptionBackend = {
    mode: "cpu",
    async transcribeChunk() {
      cpuChunkSeenResolve?.();
      return "cpu-partial-2";
    },
    async finish() {
      throw new Error("unrecoverable cpu finish failure");
    },
    cancel(sessionId) {
      cpuCancelled.push(sessionId);
    },
  };

  const events: SpeechBridgeEvent[] = [];
  const bridge = new SpeechWorkerBridge({
    gpuBackend,
    cpuBackend,
    onEvent: (event) => events.push(event),
  });

  bridge.startSession({ sessionId: "sess-both-modes" });
  bridge.feedPcm16("sess-both-modes", new Uint8Array(640));
  bridge.feedPcm16("sess-both-modes", new Uint8Array(640));
  await cpuChunkSeen;
  await new Promise((resolve) => setTimeout(resolve, 10));

  await bridge.cancelSession("sess-both-modes");
  assert.deepEqual(gpuCancelled, ["sess-both-modes"]);
  assert.deepEqual(cpuCancelled, ["sess-both-modes"]);

  // Unrecoverable finish failure emits closed: "error" (not "finished").
  bridge.startSession({ sessionId: "sess-err-close" });
  await assert.rejects(() => bridge.finishSession("sess-err-close"), /unrecoverable cpu finish/);
  assert.deepEqual(
    events.filter((e) => e.type === "closed" && e.sessionId === "sess-err-close"),
    [{ type: "closed", sessionId: "sess-err-close", reason: "error" }],
  );

  await bridge.dispose();
});

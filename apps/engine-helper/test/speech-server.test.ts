import assert from "node:assert/strict";
import { test } from "node:test";

import { engineLoaders } from "../src/engines.ts";
import { createServer, type ServerOptions } from "../src/server.ts";
import {
  SPEECH_BACKPRESSURE_LIMIT_BYTES,
  SpeechBackendCrashError,
  SpeechWorkerBridge,
  type SpeechBridgeEvent,
  type SpeechTranscriptionBackend,
} from "../src/speech/index.ts";

function createHarness(speech?: ServerOptions["speech"]) {
  const lines: Array<Record<string, unknown>> = [];
  const exits: number[] = [];
  const server = createServer({
    engines: engineLoaders,
    ...(speech !== undefined ? { speech } : {}),
    write: (line, done) => {
      lines.push(JSON.parse(line));
      done?.();
    },
    exit: (code) => exits.push(code),
    now: () => "2026-12-02T00:00:00.000Z",
  });

  const waitFor = async (predicate: (line: Record<string, unknown>) => boolean) => {
    for (let i = 0; i < 200; i += 1) {
      const found = lines.find(predicate);
      if (found !== undefined) return found;
      await new Promise((resolve) => setTimeout(resolve, 5));
    }
    throw new Error(`timed out waiting for frame; saw ${JSON.stringify(lines)}`);
  };

  const speechEvents = (): SpeechBridgeEvent[] =>
    lines
      .filter((line) => (line.event as { type?: string } | undefined)?.type === "speech_event")
      .map((line) => (line.event as { event: SpeechBridgeEvent }).event);

  return { server, lines, exits, waitFor, speechEvents };
}

test("unconfigured speech bridge reports honest unavailable status and fails closed", async () => {
  const h = createHarness();

  h.server.handleLine(JSON.stringify({ id: 1, method: "speech/status" }));
  const statusFrame = await h.waitFor((l) => l.id === 1);
  assert.deepEqual(statusFrame.result, {
    available: false,
    state: "unavailable",
    reason: "No local speech engine configured",
    activeSessions: 0,
  });

  for (const [id, method, params] of [
    [2, "speech/start", { sessionId: "s1" }],
    [3, "speech/feed", { sessionId: "s1", audioBase64: Buffer.from([1, 2, 3, 4]).toString("base64") }],
    [4, "speech/finish", { sessionId: "s1" }],
    [5, "speech/cancel", { sessionId: "s1" }],
  ] as const) {
    h.server.handleLine(JSON.stringify({ id, method, params }));
    const errFrame = await h.waitFor((l) => l.id === id);
    assert.deepEqual(errFrame.error, {
      code: "unavailable",
      message: "No local speech engine configured",
    });
  }
});

test("wired SpeechWorkerBridge dispatches start, feed, GPU->CPU fallback, finish, cancel, and close disposal", async () => {
  let gpuDisposed = 0;
  let cpuDisposed = 0;
  const cancelledSessions: string[] = [];

  const gpuBackend: SpeechTranscriptionBackend = {
    mode: "gpu",
    async transcribeChunk() {
      throw new SpeechBackendCrashError("gpu_init_failed", "simulated gpu init crash", true);
    },
    async finish() {
      return "gpu-final";
    },
    async cancel(sessionId) {
      cancelledSessions.push(`gpu:${sessionId}`);
    },
    async dispose() {
      gpuDisposed += 1;
    },
  };

  const cpuBackend: SpeechTranscriptionBackend = {
    mode: "cpu",
    async transcribeChunk(_sessionId, pcm16) {
      return `cpu-partial-${pcm16.byteLength}`;
    },
    async finish(sessionId, totalBytes) {
      return `cpu-final:${sessionId}:${totalBytes}`;
    },
    async cancel(sessionId) {
      cancelledSessions.push(`cpu:${sessionId}`);
    },
    async dispose() {
      cpuDisposed += 1;
    },
  };

  const bridge = new SpeechWorkerBridge({ gpuBackend, cpuBackend });
  const h = createHarness(bridge);

  // Initial ready status on GPU
  h.server.handleLine(JSON.stringify({ id: 1, method: "speech/status" }));
  assert.deepEqual((await h.waitFor((l) => l.id === 1)).result, {
    available: true,
    state: "ready",
    activeMode: "gpu",
    fallbackActive: false,
    activeSessions: 0,
    maxBufferedBytes: SPEECH_BACKPRESSURE_LIMIT_BYTES,
  });

  // Start session
  h.server.handleLine(
    JSON.stringify({
      id: 2,
      method: "speech/start",
      params: { sessionId: "sess-1", sampleRateHz: 16_000, locale: "ko" },
    }),
  );
  assert.deepEqual((await h.waitFor((l) => l.id === 2)).result, {
    sessionId: "sess-1",
    activeMode: "gpu",
    maxBufferedBytes: SPEECH_BACKPRESSURE_LIMIT_BYTES,
  });

  // Invalid base64 rejected cleanly with bad_request
  h.server.handleLine(
    JSON.stringify({
      id: 3,
      method: "speech/feed",
      params: { sessionId: "sess-1", audioBase64: "%%%invalid%%%" },
    }),
  );
  assert.equal(((await h.waitFor((l) => l.id === 3)).error as { code: string }).code, "bad_request");

  // Feed valid PCM16 -> triggers GPU crash -> automatic CPU fallback -> partial event
  const pcm = new Uint8Array(640);
  h.server.handleLine(
    JSON.stringify({
      id: 4,
      method: "speech/feed",
      params: { sessionId: "sess-1", audioBase64: Buffer.from(pcm).toString("base64") },
    }),
  );
  const feedRes = (await h.waitFor((l) => l.id === 4)).result as { accepted: boolean };
  assert.equal(feedRes.accepted, true);

  // Finish session -> returns CPU transcript & fallbackActive=true
  h.server.handleLine(
    JSON.stringify({
      id: 5,
      method: "speech/finish",
      params: { sessionId: "sess-1" },
    }),
  );
  assert.deepEqual((await h.waitFor((l) => l.id === 5)).result, {
    sessionId: "sess-1",
    text: "cpu-final:sess-1:640",
    activeMode: "cpu",
    fallbackActive: true,
  });

  const events = h.speechEvents();
  assert.ok(events.some((e) => e.type === "ready" && e.sessionId === "sess-1"));
  assert.ok(events.some((e) => e.type === "fallback" && e.fromMode === "gpu" && e.toMode === "cpu"));
  assert.ok(events.some((e) => e.type === "partial" && e.text === "cpu-partial-640" && e.mode === "cpu"));
  assert.ok(events.some((e) => e.type === "final" && e.text === "cpu-final:sess-1:640"));
  assert.ok(events.some((e) => e.type === "closed" && e.sessionId === "sess-1" && e.reason === "finished"));

  // Start second session and cancel explicitly
  h.server.handleLine(
    JSON.stringify({ id: 6, method: "speech/start", params: { sessionId: "sess-cancel" } }),
  );
  await h.waitFor((l) => l.id === 6);

  h.server.handleLine(
    JSON.stringify({ id: 7, method: "speech/cancel", params: { sessionId: "sess-cancel" } }),
  );
  assert.deepEqual((await h.waitFor((l) => l.id === 7)).result, {
    sessionId: "sess-cancel",
    cancelled: true,
  });
  assert.ok(
    h.speechEvents().some((e) => e.type === "closed" && e.sessionId === "sess-cancel" && e.reason === "cancelled"),
  );

  // Start third session and close server -> bridge disposes and cancels active session
  h.server.handleLine(
    JSON.stringify({ id: 8, method: "speech/start", params: { sessionId: "sess-dispose" } }),
  );
  await h.waitFor((l) => l.id === 8);
  await h.server.close();

  assert.equal(gpuDisposed, 1);
  assert.equal(cpuDisposed, 1);
  assert.equal(bridge.activeSessionCount(), 0);
  assert.deepEqual(h.exits, [0]);
  assert.ok(
    h.speechEvents().some((e) => e.type === "closed" && e.sessionId === "sess-dispose" && e.reason === "disposed"),
  );
  assert.deepEqual(cancelledSessions, []);
});

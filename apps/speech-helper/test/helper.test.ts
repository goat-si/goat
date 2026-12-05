import assert from "node:assert/strict";
import { test } from "node:test";
import { decodePcm16, parseRequest, serializeReply, SpeechHelper, type ModelLike, type SpeechModule } from "../src/helper.ts";

const pcm16 = (samples: readonly number[]) => {
  const bytes = Buffer.alloc(samples.length * 2);
  samples.forEach((sample, index) => bytes.writeInt16LE(sample, index * 2));
  return bytes.toString("base64");
};

function fakeModule(model: Partial<ModelLike> & { fed?: Float32Array[] }, loads: Array<{ path: string; backend: string }> = []): SpeechModule {
  return {
    version: () => ({ version: "0.4.1" }),
    TranscribeModel: {
      load: async (path, options) => {
        loads.push({ path, backend: options.backend });
        return {
          backend: "cpu",
          capabilities: { supportsStreaming: true, maxAudioMs: 0 },
          createSession: () => { throw new Error("no session"); },
          transcribe: async () => ({ text: "" }),
          ...model,
        } as ModelLike;
      },
    },
  };
}

test("decodes 16 kHz PCM16 as is and resamples 24 kHz to 16 kHz", () => {
  assert.deepEqual(Array.from(decodePcm16(pcm16([16384, -32768]), 16_000)), [0.5, -1]);
  const resampled = decodePcm16(pcm16([0, 16384, 32767, 16384, 0, -16384]), 24_000);
  assert.equal(resampled.length, 4);
  assert.throws(() => decodePcm16("AA==", 16_000), /Invalid speech audio length/);
  assert.throws(() => decodePcm16(pcm16([1]), 96_000), /Unsupported sample rate/);
});

test("streams: load, begin, feed with a preview only when the text changed, finish", async () => {
  const fed: Float32Array[] = [];
  let changed = false;
  const text = { full: "hello world", committed: "hello", tentative: " wor" };
  const loads: Array<{ path: string; backend: string }> = [];
  const helper = new SpeechHelper(async () => fakeModule({
    createSession: () => ({
      stream: async (options) => {
        assert.deepEqual(options, { timestamps: "none", language: "en" });
        return {
          feed: async (pcm) => { fed.push(pcm); changed = !changed; return { committedChanged: changed, tentativeChanged: false, revision: fed.length }; },
          finalize: async () => {},
          get text() { return text; },
          reset: () => {},
        };
      },
      dispose: () => {},
    }),
  }, loads));
  assert.deepEqual(await helper.handle({ id: 1, kind: "load", path: "/m.gguf", acceleration: "auto" }), { id: 1, ok: true, backend: "cpu", supportsStreaming: true });
  assert.deepEqual(loads, [{ path: "/m.gguf", backend: "auto" }]);
  assert.deepEqual(await helper.handle({ id: 2, kind: "begin", language: "en" }), { id: 2, ok: true });
  assert.deepEqual(await helper.handle({ id: 3, kind: "feed", sampleRateHz: 16_000, pcm16: pcm16([1, 2]) }), { id: 3, ok: true, revision: 1, preview: { committed: "hello", tentative: " wor" } });
  assert.deepEqual(await helper.handle({ id: 4, kind: "feed", sampleRateHz: 16_000, pcm16: pcm16([1, 2]) }), { id: 4, ok: true, revision: 2, preview: null });
  assert.deepEqual(await helper.handle({ id: 5, kind: "finish" }), { id: 5, ok: true, text: "hello world" });
  assert.deepEqual(await helper.handle({ id: 6, kind: "feed", sampleRateHz: 16_000, pcm16: pcm16([1]) }), { id: 6, ok: false, error: "No speech stream is running." });
});

test("one-shot transcription halves a window the model refuses as too long", async () => {
  class OutputTruncated extends Error {}
  const lengths: number[] = [];
  const helper = new SpeechHelper(async () => fakeModule({
    transcribe: async (pcm) => {
      if (pcm.length > 8000) throw new OutputTruncated("too long");
      lengths.push(pcm.length);
      return { text: "part" + lengths.length };
    },
  }));
  await helper.handle({ id: 1, kind: "load", path: "/m.gguf", acceleration: "cpu" });
  const reply = await helper.handle({ id: 2, kind: "transcribe", sampleRateHz: 16_000, pcm16: pcm16(new Array(16_000).fill(100)), language: "en" });
  assert.deepEqual(reply, { id: 2, ok: true, text: "part1 part2" });
  assert.deepEqual(lengths, [8000, 8000]);
});

test("a load failure is a reply, never a crash, and requests need a loaded model", async () => {
  const helper = new SpeechHelper(async () => ({ version: () => ({ version: "0.4.1" }), TranscribeModel: { load: async () => { throw new Error("GPU init failed"); } } }));
  assert.deepEqual(await helper.handle({ id: 0, kind: "probe" }), { id: 0, ok: true, engine: "transcribe-cpp", version: "0.4.1" });
  assert.deepEqual(await helper.handle({ id: 1, kind: "load", path: "/m.gguf", acceleration: "auto" }), { id: 1, ok: false, error: "GPU init failed" });
  assert.deepEqual(await helper.handle({ id: 2, kind: "begin" }), { id: 2, ok: false, error: "No speech model is loaded." });
});

test("rejects malformed request lines with the id when it has one", () => {
  assert.deepEqual(parseRequest("not json"), { id: null, invalid: true });
  assert.deepEqual(parseRequest(JSON.stringify({ id: 7, kind: "explode" })), { id: 7, invalid: true });
  assert.deepEqual(parseRequest(JSON.stringify({ id: 8, kind: "finish" })), { id: 8, kind: "finish" });
});

test("refuses oversized audio before decoding it (GOAT 1 native.ts:280-283,323-325)", async () => {
  let decoded = false;
  const helper = new SpeechHelper(async () => fakeModule({
    createSession: () => ({ stream: async () => ({ feed: async () => { decoded = true; return { committedChanged: false, tentativeChanged: false, revision: 1 }; }, finalize: async () => {}, text: { full: "", committed: "", tentative: "" }, reset: () => {} }), dispose: () => {} }),
    transcribe: async () => { decoded = true; return { text: "" }; },
  }));
  await helper.handle({ id: 1, kind: "load", path: "/m.gguf", acceleration: "auto" });
  await helper.handle({ id: 2, kind: "begin" });
  // 11 s of 24 kHz audio in one live chunk, 301 s in one transcription.
  const feed = await helper.handle({ id: 3, kind: "feed", sampleRateHz: 24_000, pcm16: "A".repeat(Math.ceil((24_000 * 2 * 11) / 3) * 4) });
  assert.deepEqual(feed, { id: 3, ok: false, error: "Invalid speech chunk length." });
  const oneShot = await helper.handle({ id: 4, kind: "transcribe", sampleRateHz: 8_000, pcm16: "A".repeat(Math.ceil((8_000 * 2 * 301) / 3) * 4) });
  assert.deepEqual(oneShot, { id: 4, ok: false, error: "Invalid speech audio length." });
  assert.equal(decoded, false);
});

test("a reply over 1,000,000 serialized characters becomes an error reply (GOAT 1 native.ts:10-12)", () => {
  assert.equal(serializeReply({ id: 1, ok: true, text: "short" }), '{"id":1,"ok":true,"text":"short"}');
  const quoted = '"'.repeat(600_000);
  assert.equal(serializeReply({ id: 2, ok: true, preview: { committed: quoted, tentative: "" } }), '{"id":2,"ok":false,"error":"Speech response is too large."}');
});

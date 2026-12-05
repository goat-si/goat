// The request handler of the speech helper, lifted from GOAT 1's inline speech worker
// (apps/server/src/speech/native.ts:9-122 @ 916b5ccc1b2): load, begin, feed, finish and one-shot transcribe over
// transcribe-cpp. The native module is injected so tests run without a model.

export interface StreamTextLike {
  readonly full: string;
  readonly committed: string;
  readonly tentative: string;
}
export interface StreamLike {
  feed(pcm: Float32Array): Promise<{ readonly committedChanged: boolean; readonly tentativeChanged: boolean; readonly revision: number }>;
  finalize(): Promise<unknown>;
  readonly text: StreamTextLike;
  reset(): void;
}
export interface SessionLike {
  stream(options: { readonly timestamps: "none"; readonly language?: string }): Promise<StreamLike>;
  dispose(): void;
}
export interface ModelLike {
  readonly backend: string;
  readonly capabilities: { readonly supportsStreaming: boolean; readonly maxAudioMs: number };
  createSession(): SessionLike;
  transcribe(pcm: Float32Array, options: { readonly timestamps: "none"; readonly language?: string }): Promise<{ readonly text: unknown }>;
}
export interface SpeechModule {
  readonly TranscribeModel: { load(path: string, options: { readonly backend: "auto" | "cpu" }): Promise<ModelLike> };
  version(): { readonly version: string };
}

export type SpeechRequest =
  | { readonly id: number; readonly kind: "probe" }
  | { readonly id: number; readonly kind: "load"; readonly path: string; readonly acceleration: "auto" | "cpu" }
  | { readonly id: number; readonly kind: "begin"; readonly language?: string }
  | { readonly id: number; readonly kind: "feed"; readonly sampleRateHz: number; readonly pcm16: string }
  | { readonly id: number; readonly kind: "finish" }
  | { readonly id: number; readonly kind: "transcribe"; readonly sampleRateHz: number; readonly pcm16: string; readonly language?: string };

export type SpeechReply = { readonly id: number | null; readonly ok: boolean } & Record<string, unknown>;

const MODEL_SAMPLE_RATE_HZ = 16_000;
const MIN_SAMPLE_RATE_HZ = 8_000;
const MAX_SAMPLE_RATE_HZ = 48_000;
/** GOAT 1 native.ts:281: a live chunk is at most 10 s of 16 kHz audio. */
const MAX_FEED_SAMPLES = MODEL_SAMPLE_RATE_HZ * 10;
/** GOAT 1 native.ts:323: a one-shot recording is at most 300 s. */
const MAX_TRANSCRIBE_SAMPLES = MODEL_SAMPLE_RATE_HZ * 300;
/** GOAT 1 native.ts:11,80: replies stay under 1 MB. */
const MAX_TEXT_CHARS = 900_000;
/** GOAT 1 native.ts:10-12: no serialized reply is longer than this. */
const MAX_REPLY_CHARS = 1_000_000;
const FEED_SECONDS = 10;
const TRANSCRIBE_SECONDS = 300;

function fail(message: string): never {
  throw new Error(message);
}

/** Refuses audio longer than maxSeconds at its own rate before allocating anything for it. */
function boundedPcm(base64: unknown, sampleRateHz: number, maxSeconds: number, message: string): Float32Array {
  if (typeof base64 !== "string") fail("Invalid speech audio length.");
  if (!Number.isInteger(sampleRateHz) || sampleRateHz < MIN_SAMPLE_RATE_HZ || sampleRateHz > MAX_SAMPLE_RATE_HZ)
    fail("Unsupported sample rate.");
  if (base64.length > Math.ceil((sampleRateHz * 2 * maxSeconds) / 3) * 4) fail(message);
  return decodePcm16(base64, sampleRateHz);
}

/** One stdout line; an oversized reply becomes an error reply. */
export function serializeReply(reply: SpeechReply): string {
  const line = JSON.stringify(reply);
  return line.length > MAX_REPLY_CHARS ? JSON.stringify({ id: reply.id, ok: false, error: "Speech response is too large." }) : line;
}

/** Little-endian mono PCM16 (base64) to Float32 at 16 kHz, resampled linearly (GOAT 1 native.ts:59-69). */
export function decodePcm16(base64: string, sampleRateHz: number): Float32Array {
  if (!Number.isInteger(sampleRateHz) || sampleRateHz < MIN_SAMPLE_RATE_HZ || sampleRateHz > MAX_SAMPLE_RATE_HZ)
    fail("Unsupported sample rate.");
  const bytes = Buffer.from(base64, "base64");
  if (bytes.byteLength === 0 || bytes.byteLength % 2 !== 0) fail("Invalid speech audio length.");
  const count = bytes.byteLength / 2;
  const at = (index: number) => bytes.readInt16LE(Math.min(index, count - 1) * 2) / 32768;
  if (sampleRateHz === MODEL_SAMPLE_RATE_HZ) {
    const out = new Float32Array(count);
    for (let i = 0; i < count; i++) out[i] = at(i);
    return out;
  }
  const ratio = sampleRateHz / MODEL_SAMPLE_RATE_HZ;
  const out = new Float32Array(Math.max(1, Math.floor(count / ratio)));
  for (let i = 0; i < out.length; i++) {
    const index = i * ratio;
    const left = Math.floor(index);
    const a = at(left);
    const b = at(left + 1);
    out[i] = a + (b - a) * (index - left);
  }
  return out;
}

const errorName = (error: unknown) => (error as { constructor?: { name?: string } } | null)?.constructor?.name;

export class SpeechHelper {
  private model: ModelLike | null = null;
  private session: SessionLike | null = null;
  private stream: StreamLike | null = null;
  private readonly loadModule: (acceleration: "auto" | "cpu") => Promise<SpeechModule>;

  constructor(loadModule: (acceleration: "auto" | "cpu") => Promise<SpeechModule>) {
    this.loadModule = loadModule;
  }

  /** A model is loaded, so native code may still own threads and memory. */
  get holdsModel(): boolean {
    return this.model !== null;
  }

  async handle(request: SpeechRequest): Promise<SpeechReply> {
    try {
      return { id: request.id, ok: true, ...(await this.run(request)) };
    } catch (error) {
      return { id: request.id, ok: false, error: error instanceof Error ? error.message : String(error) };
    }
  }

  private loaded(): ModelLike {
    return this.model ?? fail("No speech model is loaded.");
  }

  private async run(request: SpeechRequest): Promise<Record<string, unknown>> {
    switch (request.kind) {
      case "probe": {
        // Loads the native library without a model, so a build or the host can prove the engine is present.
        const speech = await this.loadModule("auto");
        return { engine: "transcribe-cpp", version: speech.version().version };
      }
      case "load": {
        if (this.model) fail("A speech model is already loaded.");
        if (typeof request.path !== "string" || !request.path) fail("A model path is required.");
        if (request.acceleration !== "auto" && request.acceleration !== "cpu") fail("Unknown acceleration.");
        const speech = await this.loadModule(request.acceleration);
        this.model = await speech.TranscribeModel.load(request.path, { backend: request.acceleration });
        return { backend: this.model.backend, supportsStreaming: this.model.capabilities.supportsStreaming };
      }
      case "begin": {
        const model = this.loaded();
        if (this.stream) fail("A speech stream is already running.");
        this.session = model.createSession();
        this.stream = await this.session.stream({ timestamps: "none", ...(request.language ? { language: request.language } : {}) });
        return {};
      }
      case "feed": {
        const stream = this.stream ?? fail("No speech stream is running.");
        const pcm = boundedPcm(request.pcm16, request.sampleRateHz, FEED_SECONDS, "Invalid speech chunk length.");
        if (pcm.length > MAX_FEED_SAMPLES) fail("Invalid speech chunk length.");
        const update = await stream.feed(pcm);
        const text = update.committedChanged || update.tentativeChanged ? stream.text : null;
        return { revision: update.revision, preview: text ? { committed: text.committed, tentative: text.tentative } : null };
      }
      case "finish": {
        const stream = this.stream ?? fail("No speech stream is running.");
        await stream.finalize();
        const text = stream.text.full;
        stream.reset();
        this.session?.dispose();
        this.stream = null;
        this.session = null;
        if (text.length > MAX_TEXT_CHARS) fail("Speech response is too large.");
        return { text };
      }
      case "transcribe": {
        const model = this.loaded();
        const pcm = boundedPcm(request.pcm16, request.sampleRateHz, TRANSCRIBE_SECONDS, "Invalid speech audio length.");
        if (pcm.length > MAX_TRANSCRIBE_SAMPLES) fail("Invalid speech audio length.");
        return { text: await this.transcribe(model, pcm, request.language) };
      }
      default:
        return fail("Unknown speech request.");
    }
  }

  /** GOAT 1 native.ts:71-110: split output-bound models at the quietest 20 ms in the last quarter of each window. */
  private async transcribe(model: ModelLike, pcm: Float32Array, language: string | undefined): Promise<string> {
    const options = { timestamps: "none" as const, ...(language ? { language } : {}) };
    const limit = model.capabilities.maxAudioMs;
    const chunkSamples = limit > 0 ? Math.max(4000, Math.floor((limit * 16) / 2)) : pcm.length;
    const texts: string[] = [];
    let textLength = 0;
    const run = async (part: Float32Array): Promise<void> => {
      try {
        const result = await model.transcribe(part, options);
        if (typeof result.text !== "string" || (textLength += result.text.length + 1) > MAX_TEXT_CHARS)
          fail("Speech response is too large.");
        texts.push(result.text);
      } catch (error) {
        if ((errorName(error) !== "OutputTruncated" && errorName(error) !== "InputTooLong") || part.length <= 4000) throw error;
        const middle = Math.floor(part.length / 2);
        await run(part.subarray(0, middle));
        await run(part.subarray(middle));
      }
    };
    let offset = 0;
    while (offset < pcm.length) {
      let end = Math.min(offset + chunkSamples, pcm.length);
      if (end < pcm.length) {
        let quietest = Infinity;
        const windowEnd = end;
        for (let start = offset + Math.floor(chunkSamples * 0.75); start + 320 <= windowEnd; start += 320) {
          let energy = 0;
          for (let i = start; i < start + 320; i++) energy += (pcm[i] ?? 0) ** 2;
          if (energy < quietest) {
            quietest = energy;
            end = start + 160;
          }
        }
      }
      await run(pcm.subarray(offset, end));
      offset = end;
    }
    return texts.join(" ").trim();
  }
}

/** Parses one request line; null when it is not a request object. */
export function parseRequest(line: string): SpeechRequest | { readonly id: number | null; readonly invalid: true } {
  let value: unknown;
  try {
    value = JSON.parse(line);
  } catch {
    return { id: null, invalid: true };
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return { id: null, invalid: true };
  const record = value as Record<string, unknown>;
  const id = typeof record["id"] === "number" && Number.isSafeInteger(record["id"]) ? record["id"] : null;
  const kind = record["kind"];
  if (id === null || (kind !== "probe" && kind !== "load" && kind !== "begin" && kind !== "feed" && kind !== "finish" && kind !== "transcribe"))
    return { id, invalid: true };
  return record as unknown as SpeechRequest;
}

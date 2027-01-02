# Speech worker stdio protocol

goat2-host-speech starts `goat2-host --speech-worker <engine dir>` and may keep a worker with its model loaded for the
next turn (`src/speech/warm_pool.rs`; GOAT 1 started one per use, `apps/server/src/speech/native.ts:177-342` @ 916b5ccc1b2).
Requests arrive on stdin, replies leave on stdout, one JSON object per line, one request at a time. stderr is a log only.

| request | reply |
|---|---|
| `{"id":0,"kind":"probe"}` | `{"id":0,"ok":true,"engine":"transcribe-cpp","version":"0.4.1"}` (loads the native library, no model) |
| `{"id":1,"kind":"load","path":"<abs .gguf>","acceleration":"auto"\|"cpu"}` | `{"id":1,"ok":true,"backend":"metal","supportsStreaming":true}` |
| `{"id":2,"kind":"begin","language":"en"}` | `{"id":2,"ok":true}` |
| `{"id":3,"kind":"feed","sampleRateHz":16000,"pcm16":"<base64 LE mono>"}` | `{"id":3,"ok":true,"revision":1,"preview":{"committed":"..","tentative":".."}\|null}` (a preview only when the text changed) |
| `{"id":4,"kind":"finish"}` | `{"id":4,"ok":true,"text":"..."}` |
| `{"id":5,"kind":"transcribe","sampleRateHz":16000,"pcm16":"..","language":"en"}` | `{"id":5,"ok":true,"text":"..."}` |
| any failure | `{"id":n,"ok":false,"error":"message"}` |
| not JSON, not an object, no safe-integer `id`, or an unknown `kind` | `{"id":<id or null>,"ok":false,"error":"Invalid speech request."}` |

`language` is optional. Audio other than 16 kHz is resampled linearly to the model's 16 kHz, as GOAT 1's
`transcribeWav` does (`native.ts:57-70`). `acceleration: "cpu"` sets `TRANSCRIBE_BACKENDS=cpu` before the native
library loads (`native.ts:214`); the host retries a failed `auto` load once with `cpu` in a new process
(`native.ts:177-190`). When stdin closes, a worker that loaded a model frees it and exits with `_exit(0)`, skipping
the library's static teardown (GOAT 1's worker SIGKILLed itself for the same reason, `native.ts:120-121`); one that
loaded no model exits 0 normally. Live chunks are at most 10 s and one-shot audio at most 300 s at their own rate, refused
before decoding; replies are capped at 1,000,000 bytes and transcripts at 900,000 UTF-16 units; a request line over about
38.5 MB is refused and skipped. Before any engine call the worker checks the engine folder's `contract.json` (header hash
`f99ad4169374b8f3`, version 0.4.1), the library version and the size and alignment of every struct it passes
(`src/speech/worker/native.rs`).

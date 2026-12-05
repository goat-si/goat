# speech-helper stdio protocol

goat2-host-speech starts one helper process per live session or one-shot transcription and kills it afterwards, as GOAT 1
does (`apps/server/src/speech/native.ts:177-342` @ 916b5ccc1b2). Requests arrive on stdin, replies leave on stdout, one
JSON object per line, one request at a time. stderr is a log only.

| request | reply |
|---|---|
| `{"id":0,"kind":"probe"}` | `{"id":0,"ok":true,"engine":"transcribe-cpp","version":"0.4.1"}` (loads the native library, no model) |
| `{"id":1,"kind":"load","path":"<abs .gguf>","acceleration":"auto"\|"cpu"}` | `{"id":1,"ok":true,"backend":"metal","supportsStreaming":true}` |
| `{"id":2,"kind":"begin","language":"en"}` | `{"id":2,"ok":true}` |
| `{"id":3,"kind":"feed","sampleRateHz":16000,"pcm16":"<base64 LE mono>"}` | `{"id":3,"ok":true,"preview":{"committed":"..","tentative":".."}\|null}` |
| `{"id":4,"kind":"finish"}` | `{"id":4,"ok":true,"text":"..."}` |
| `{"id":5,"kind":"transcribe","sampleRateHz":16000,"pcm16":"..","language":"en"}` | `{"id":5,"ok":true,"text":"..."}` |
| any failure | `{"id":n,"ok":false,"error":"message"}` |

`language` is optional. Audio other than 16 kHz is resampled linearly to the model's 16 kHz, as GOAT 1's
`transcribeWav` does (`native.ts:57-70`). `acceleration: "cpu"` sets `TRANSCRIBE_BACKENDS=cpu` before the native
library loads (`native.ts:214`); the host retries a failed `auto` load once with `cpu` in a new process
(`native.ts:177-190`). When stdin closes a helper that loaded a model kills itself with SIGKILL: exit teardown under
in-flight native inference crashes (`native.ts:120-121`); one that only answered a probe exits 0.

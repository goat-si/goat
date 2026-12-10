# goat2_ts_p6_voice_offline: offline voice input (Part 6 #5)

Lane brief (coordinator, 2026-12-05): voice input works offline like GOAT 1: streaming capture (AudioWorklet), a consent +
download flow for the local speech model with progress and size, the model survives restart, and screenshot attachment
in the composer works. TS first; host pieces go to Desk A as READY.

GOAT 1 reference: `~/Developer/goat` at `916b5ccc1b2` (cited as v1 `path:line`).

## Audit: what GOAT 1 does, what GOAT 2 had

| Piece | GOAT 1 @ 916b5ccc1b2 | GOAT 2 before this lane |
|---|---|---|
| Capture | `ScriptProcessorNode` 2048 frames, mono mix, `echoCancellation/noiseSuppression` (`apps/web/src/lib/voiceRecorder.ts:231-246`), 5 min cap (`packages/client-runtime/src/voice-input/controller.ts:6`) | `MediaRecorder`, decode after stop, 5 min cap (`ComposerVoiceControl.tsx`) |
| Live streaming | PCM16 16 kHz 1 s frames (`apps/web/src/speech/streamingPcmEncoder.ts`), Effect RPC over WS, live preview text in the recorder bar (`ComposerVoiceRecorderBar.tsx:137-145`); on stream failure the full recording is transcribed after stop (`useComposerVoiceController.ts:362-376`) | none in the web; host has the `/ws/speech/{session}` PCM16 relay with no engine attached |
| Engine | `transcribe-cpp` 0.4.1 in a child process per session/transcription, `auto` retries on CPU (`apps/server/src/speech/native.ts:9-122,177-190`), stream load timeout 15 s (`SpeechInference.ts:15`) | none (`SpeechService::new` attaches no backend) |
| Models | pinned catalog (`apps/server/src/speech/catalog.json`), resumable SHA-256-verified download from Hugging Face (`SpeechModelStore.ts`), default `parakeet-unified-en-0.6b` (`packages/contracts/src/speech.ts:13-16`), selection in server settings (survives restart) | resumable verified `ModelDownloadManager` in `goat2-host-speech` with no endpoint and no catalog |
| Consent | right-click mic: "Transcribe on <machine> (sends audio)" grant (`ComposerVoiceButton.tsx:99-118`, `speech/voiceConsent.ts`) | none |
| Model UI | "Voice models on <machine>" dialog: name, description, size `(size/1e9).toFixed(1) GB`, Download / Select / Remove, "Updating voice model…" while busy (`speech/VoiceModelDialog.tsx:146-313`) | none |
| Screenshot attach | paste/attach and SnapShot into the composer | SnapShot button + delivery into uploads (`ComposerSnapShotAction.tsx`, `useComposerAttachmentUploads.ts`) |

## Choices (no owner decision needed; GOAT 1 where it has an answer)

1. **AudioWorklet capture.** The brief names AudioWorklet; GOAT 1 still uses the deprecated `ScriptProcessorNode`
   (`voiceRecorder.ts:246`). Everything else is GOAT 1's: mono mix, the same getUserMedia constraints, 5 min cap,
   16 kHz PCM16 1 s frames for streaming (`streamingPcmEncoder.ts`, lifted), the full recording kept for the
   after-stop fallback. The worklet module is a same-origin build asset (the desktop CSP has no `blob:` in
   `script-src`).
2. **Transport** is the existing host relay `/ws/speech/{session}` (ticket from `/auth/ws-ticket`), PCM16 binary
   frames; `partial.text` is the whole preview so far (committed + tentative, v1 `native.ts:42-44`).
3. **Fallback** as GOAT 1: a failed live stream transcribes the whole recording through `POST /api/speech/transcribe`.
4. **Consent.** In GOAT 2 the engine is the machine's own host, so the consent is the model download itself: the
   dialog names the model, its size, that it downloads once from Hugging Face and that audio stays on this computer;
   nothing downloads without the person's click (GOAT 1 also downloads only on the Download click,
   `VoiceModelDialog.tsx:261-273`).
5. **Progress.** GOAT 1 shows only "Updating voice model…" (`VoiceModelDialog.tsx:157`); the brief asks for progress,
   so the dialog shows percent and bytes from the host's download snapshot.
6. **Survives restart.** The model file and the selection live in the host data dir (`<data>/speech/models`,
   `<data>/speech/settings.json`), as GOAT 1 keeps them in the server state dir and settings.

## Host contract (READY to Desk A)

HTTP (bearer, same guard as `/api/speech/*`):

- `GET /api/speech/status` adds `catalog: true`, `selectedModelId`, `download` (below), `helperAvailable`.
- `GET /api/speech/catalog` -> `{ models: [{ id, name, description, size, languages, recommended, supportsStreaming,
  installed, selected }], selectedModelId, download: null | { modelId, state: "downloading" | "verifying" | "failed",
  downloadedBytes, totalBytes, error? } }`
- `POST /api/speech/models/download {modelId}` -> 202 `{ok:true}` (409 `speech_busy` while another runs, 404
  `unknown_model`); on success the model is selected when the selected one is not installed.
- `POST /api/speech/models/cancel {modelId}`, `POST /api/speech/models/remove {modelId}`,
  `POST /api/speech/models/select {modelId}` (installed only) -> `{ok:true}`.

Speech worker (transcribe.cpp 0.4.1 as GOAT 1; since 2026-12-10 `goat2-host --speech-worker <engine dir>` loading the C
library directly, which replaced the Node `apps/speech-helper`, see
[devlog](../design/devlog/2026-12-10-overnight-node-helpers-runasnode.md)): the host starts one worker process per session
or one-shot transcription (GOAT 1 `native.ts:177-190`) with the bundled `speech-engine/` folder beside goat2-host
(`GOAT2_SPEECH_ENGINE_DIR` overrides), and kills it after.
stdin/stdout JSON lines, one request at a time:

| request | reply |
|---|---|
| `{"id":1,"kind":"load","path":"<abs .gguf>","acceleration":"auto"\|"cpu"}` | `{"id":1,"ok":true,"backend":"metal","supportsStreaming":true}` |
| `{"id":2,"kind":"begin","language":"en"}` | `{"id":2,"ok":true}` |
| `{"id":3,"kind":"feed","sampleRateHz":16000,"pcm16":"<base64 LE mono>"}` | `{"id":3,"ok":true,"preview":{"committed":"..","tentative":".."}\|null}` |
| `{"id":4,"kind":"finish"}` | `{"id":4,"ok":true,"text":"..."}` |
| `{"id":5,"kind":"transcribe","sampleRateHz":16000,"pcm16":"..","language":"en"}` | `{"id":5,"ok":true,"text":"..."}` |
| any failure | `{"id":n,"ok":false,"error":"message"}` |

## Slices

| Slice | What | Lands |
|---|---|---|
| S1 | web: AudioWorklet capture + live streaming over the relay + recorder bar (duration, live preview, "Transcribes on this computer"), after-stop fallback | self (TS) |
| S2 | `apps/speech-helper` + desktop env + Dev app / server staging | self (TS) |
| S3 | host: catalog, download/progress/select/remove, settings file, helper backend | READY to Desk A |
| S4 | web: voice model dialog (consent, size, progress), opened from the mic when no model is installed; hidden until the host reports `catalog` | self (TS) |
| S5 | screenshot attachment in the composer | self (TS) |

S5 audit: SnapShot capture already delivers into the composer's uploads (`ComposerSnapShotAction.tsx`,
`useComposerAttachmentUploads.ts` `addSnapShot`), and pasted/dropped images upload. The gap against GOAT 1 is image
preparation: GOAT 2 refused any image over 10 MB ("too large to attach, even after compression" without compressing)
and sent full-resolution screenshots, while GOAT 1 fits every image to 2000 px and re-encodes it under the limit
(`useComposerAttachmentIntake.ts:262-285`, `imageAttachmentSize.ts`: Anthropic refuses larger images once a request
holds more than 20). A full-screen Retina screenshot (3024 x 1964) is over 10 MB as PNG.

- S5 LANDED `c2ce096224f` (light check APPROVE @ `394b2eda2`). S5b fixes its P2s forward: a dropped image with no file
  type gets its extension's type before compression (it was uploaded at full size), a tile removed while another image
  compresses is never decoded, and the 80 MB image total counts a preparing image at most at the 10 MB limit.

## Status

- S1 LANDED `a04941caa3d` (light check APPROVE @ `fe21db9eb` after one P1 round).
- S2 LANDED `f52bc73a30d` (light check APPROVE @ `047ef488b`); its two P2s (audio bounded before decoding, serialized
  replies capped at 1,000,000 characters as GOAT 1 `native.ts:10-12`) are fixed in S4.
- S4: the microphone opens the model dialog when the host reports `catalog` and `helperAvailable` but no model;
  right-click opens it any time (GOAT 1 has a right-click menu whose other items, the per-environment routing, do not
  apply to GOAT 2's one local host).
- S4 LANDED `f2ff0d0e894`. Its fix-forward (S4b): the status probe re-reads every 2 s while the host reports a download,
  and on dialog close, so a download that finishes with the dialog closed still turns the microphone ready; catalog
  answers apply in request order and a running mutation always clears its busy state. Open P2 (not fixed): with a model
  installed, managing models needs a right-click (a long press on Android); GOAT 1 has the same context-menu entry only.
- S2: the helper was run end to end on Linux with `moonshine-streaming-tiny` (50 MB, SHA-256 checked) and whisper.cpp's
  public `samples/jfk.wav`: live previews every second, final "And so, my fellow Americans, ask not what your country
  can do for you, ask what you can do for your country." in about 1.2 s on CPU, from the staged 68 MB tree alone.
  `committed + tentative` join with no separator (the tentative part carries its own space).
- The release packaging (`.github/workflows/goat2-release.yml` staging, `scripts/release/release-types.ts`
  `GOAT2_SERVER_HELPERS`, install scripts) is a CI change and goes to Desk A as its own READY once the host READY lands;
  the Dev app (`scripts/build-dev-app.sh`) ships the helper from S2 on.

## Verdict (lane end, 2026-12-05)

| Item | Verdict | Where |
|---|---|---|
| Streaming capture (AudioWorklet) with live preview | LANDED `a04941caa3d` | web S1: worklet capture, 16 kHz PCM16 frames to `/ws/speech`, "Listening live · m:ss", words so far, after-stop fallback, 4 s no-sound stop |
| Local speech engine | LANDED `f52bc73a30d` (+ P2s in `f2ff0d0e894`); Node helper replaced by `goat2-host --speech-worker` (2026-12-10) | transcribe.cpp 0.4.1 as GOAT 1, shipped in the Dev app, probed in the signed app |
| Consent + download flow with progress and size | LANDED `f2ff0d0e894`, `ad6614cb9cd` | Voice models dialog from the mic; hidden until the host reports `catalog` |
| Host: catalog, download/progress, selection, helper backend | READY at Desk A: `goat2_p6_voice_host` @ `306701dcc` | real-host e2e passed (download, live partials, WS + HTTP 16/24 kHz, restart) |
| Model survives restart | in the host READY (`<data>/speech/settings.json` + model files in the data dir; e2e restart kept ready + selection) | |
| Release builds carry the engine | READY at Desk A: `goat2_p6_voice_release` @ `6317715c9` | omitted on windows arm64 (no prebuild) |
| Screenshot attachment in the composer | LANDED `c2ce096224f`, `436392592b1` | images fitted to 2000 px and compressed under 10 MB before upload, as GOAT 1 |

Open (P2/P3, not blocking): managing models once one is installed needs a right-click (GOAT 1 is the same); the host's
`accelerator` field reflects its fallback state rather than the helper's reported backend; no macOS or Windows run of the
host branch or release packaging yet (Linux only).

# Live Voice v2 default on web, exact approvals, compressed dictation and sleep grace (W1-L4)

## Goal

- Codex and OpenAI calls run on the Live v2 wire by default. `localStorage["goat2:live-v2"] = "0"` still turns v2 off at once.
- A host job that needs consent shows the exact text on the call's card, and the approval names exactly that text.
- Ending or abandoning a v2 session is one HTTP request. No socket is opened only to be closed.
- `POST /api/speech/transcribe` takes M4A (AAC) and Ogg Opus, five minutes at most.
- Modular speech is synthesized sentence by sentence, and a barge-in cancels the rest at once.
- A WebRTC call survives a lost event socket for two minutes. SDP without a SHA-256 DTLS fingerprint is refused.

## Baseline & Audit Evidence

Baseline `e7168acd8a8a2929fe41827ebed43528faf96bf0` (`origin/goat2`, 2026-12-24). Read in code at that commit:

- `crates/goat2-host-mcp-dispatch/src/live_actions/dispatch.rs` `prepare` keeps the exact pending text and mode, but the
  `work` frame carries only a summary, so `LiveActivityCard.tsx` can decline a host job and never approve it.
- `realtime/v2.rs` `Call::codex` already records a Codex realtime error after the SDP answer as a recoverable error. Still
  fatal: the same error before the answer (`crates/goat2-engine-codex/src/realtime.rs`, handshake loop), the `closed`
  notification that follows it, and typed input that fails because the sideband is gone.
- A v2 session ends when its event socket ends (`v2.rs` `Call::message`), whatever the cause.
- `liveVoiceV2.ts` `releaseLiveV2Session` opens and closes a socket because v2 has no stop route.

## Plan (diff level)

### 1. Approval payload
- `goat2-contracts/src/live_voice_v2.rs`: new `LiveV2Approval { action: LiveV2Id, text: LiveV2Input, digest: LiveV2Id }`.
  `LiveV2Work.approval: Option<LiveV2Approval>` and `LiveV2Decide.approval_digest: Option<LiveV2Id>`, both
  `default` + `skip_serializing_if`. Regenerate `packages/contracts-rs`.
- Create: `dispatch.rs` `prepare` (digest over request id, bound target, action, delivery mode and text, using the
  length-framed `receipts::digest`). Clear: `Job::transition`. Serialize: `events.rs` (unchanged). Decode: `liveVoiceV2.ts`
  `isWork`, `goat2-client-core` `protocol_types.rs` + `validate_work` (that mirror denies unknown fields). Consume:
  `packages/goat2-client` `workToLiveActivity` -> `LiveActivity.approval` -> `LiveActivityCard.tsx`.
- `LiveActionPort::decide` gains `digest: Option<&LiveV2Id>`. `confirm` refuses an approval whose digest is missing or
  different and leaves the request pending. A decline needs no digest. `enqueue` recomputes the digest of what it sends.
- Compatibility: only the local owner can decide (`scope::writable`), and no shipped local client approves host jobs, so
  requiring the digest breaks no client. Phones never receive a pending approval, so older strict decoders never see the field.

### 2. Stop route
- `POST /api/speech/live/v2/sessions/{session_id}/stop` in `realtime/http.rs`, mounted in `relay/mod.rs` with its preflight.
  Same bearer check and owner match as the upgrade. 200 `{ok:true}` after the session let go (bounded by
  `BRIDGE_STOP_TIMEOUT`), 404 when unknown, 400 for a bad id. The session closes with `user_end`.
- Web: `postLiveVoiceStop` posts it for protocol 2 (`keepalive`), `releaseLiveV2Session` is deleted.

### 3. Codex sideband
- `goat2-engine-codex`: `is_sideband_unavailable(message)` (websocket handshake failure). Before the SDP answer such an error
  is queued as an event and the handshake goes on to its deadline. Any other error still fails the start.
- `v2.rs`: a sideband error sets `degraded`. Then `closed` with reason `error` or `transport_closed` drops the event stream and
  keeps the call, and a failed typed input is a recoverable error. A lost child process still ends the call.
- Web: remove `V1_UNLESS_OPTED_IN` and `isLiveV2OptedIn`; `isLiveV2TransportAllowed` follows the kill switch only.

### 4. Compressed dictation
- New `relay/compressed_audio.rs`. Types `audio/mp4`, `audio/m4a`, `audio/x-m4a` need `ftyp` at byte 4; `audio/ogg`, `audio/opus` need
  `OggS` and `OpusHead`. A mismatch is 400 `invalid_audio`. Input cap 10 MiB. Decoded frames are counted while decoding and
  more than 300 s is 413 `audio_too_long`: a declared duration is never trusted. Mono or stereo only, mixed to mono, 16 kHz PCM16.
- Pure Rust decoders, listed with their licences in `docs/structure/40_deps.md`. Decoding runs in `spawn_blocking` under the existing
  transcription permit.

### 5. Sentence prefetch
- `modular_tts.rs`: `split_sentences` and `prefetch_sentences(generation, turns, sentences, synth)`: ordered output, two requests
  ahead, each result tagged with its generation. A task selects first on the turn watch (`MonotonicTurnGate::subscribe_turn`)
  and on receiver drop, so in-flight requests are dropped at once.
- `LiveVoiceTtsRequest` gains optional `sessionId` and `turnId`. With them `run_tts` prefetches and streams MP3, or joins PCM into
  one WAV for the provider that returns WAV. A stale turn is 409 `tts_cancelled`. Without them the request behaves as today.
- Web: `speakModularAssistantReply` sends the call's session and turn.

### 6. SDP fingerprint and grace
- New `realtime/sdp.rs`: every `a=fingerprint` must be `sha-256` with 32 hex pairs, all equal, at least one present, and every
  media section covered. Applied to offers and answers on v1 and v2. Bad offer: 400. Bad answer: provider error.
- `v2.rs`: for the two WebRTC transports an abrupt socket loss (no close frame) detaches instead of ending. The entry can be
  claimed again for 120 s. A close frame with no code, 1000 or 1001 ends the call as before, and so do stop, revocation and shutdown.
  While detached the host microphone lock is released, and it is taken again on reattach (`mic_busy` ends the call if it is taken).
  A new start by the same owner ends that owner's detached sessions first.
- Web: new `liveVoiceV2Reattach.ts`. After an unexpected close of a WebRTC session it reopens the event socket with the
  same session id. A refused socket means the session is gone, and today's new-session reconnect runs. An unreachable host is retried until
  the grace ends.

### Not in this PR
- `apps/mobile-*`, the v1 socket lifecycle, PCM transports in the grace (their audio is the socket), WebM.

### Verifiers
`cargo test` for goat2-contracts, goat2-host-speech, goat2-engine-codex, goat2-host-mcp-dispatch, goat2-client-core, goat2-host-ws (phone scope) and
`goat2-host --test live_action_bridge`; Clippy and fmt on the touched crates; `vitest` on `apps/web/src/voice` and `packages/goat2-client`; web
typecheck; `pnpm check:ratchets`, `pnpm check:parity`, `scripts/check-discipline.ts`, `scripts/check-layers.py`.

## Plan audit (round 1) and amendments

Independent audit of this plan at the baseline: Opus 5.6 (high), read-only, GO-WITH-FIXES, 5 P1, 11 P2, 1 P3. Judged a near-pass: every P1
is folded in below. Where this section differs from the plan above, this section wins.

- A1 (P1, prefetch had no production caller): every request of two or more sentences to `POST /api/speech/live/tts` uses the prefetch, which
  the Settings preview reaches today. `sessionId` and `turnId` add the barge-in binding. A session the host does not hold answers 409
  `tts_cancelled`. Known gap, unchanged here: no host path emits an assistant reply on the modular pipeline yet, so the in-call caller
  (`speakModularAssistantReply`) stays idle until one does. The web client still waits for the whole body before it plays.
- A2 (P1, older pages refuse unknown keys): a socket opts in with `caps=approval,reattach` in its query, which older hosts ignore. The host removes
  `approval` from work frames and snapshots of every other socket. The web sends `approvalDigest` only for a frame that carried an approval.
- A3 (P1, reattach after sleep): the same owner may replace the socket of a session that opted in. The host pings such a socket every 20 s and treats 50 s
  without any frame as lost. The web asks for a socket ticket first: no ticket means the host is unreachable (retry until the grace ends), a ticket and
  a refused socket twice in a row means the session is gone (today's reconnect runs).
- A4 (P1, detach mechanism): the entry holds a one-slot queue instead of a oneshot, and each detach sets a new deadline. `client()` reports a message, an
  intended close (no code, 1000, 1001), a loss (any other code, read error, end of stream, failed or late write) or a failed encoding, which ends the call.
  Detaching drops the per-socket revocation watch and keeps the one from the start request.
- A5 (P1, dead child after degradation): the Codex pump keeps reading after `closed` and drops its sender only when the child is gone, so `drive` still sees it.
- A6 (P2): the proposal stores its request id and digest; the digest is checked before the request is consumed and is part of the decision
  fingerprint; text with control or bidirectional characters is refused; the card names the delivery action.
- A8 (P2): the microphone lock is kept during the grace. A new start by the same owner ends its detached sessions and waits for them first. All windows of
  this machine are one owner, so a new call in one window ends a detached call of another. After a crashed page dictation can be refused until the grace ends.
- A9 (P2): only sockets that opt in get the grace, so shipped phones behave as before. No phone route for stop: no phone client would call it.
- A10 (P2): stop has its own signal and closes with `user_end`. 200 once released, 202 when teardown outlasts the bound.
- A11 (P2): the matcher follows the text observed on a real host in
  [2026-12-17-live-web-v2-activation.md](./2026-12-17-live-web-v2-activation.md) and close wordings of the same failure. The reason is free text, so a
  different wording is treated as before (fatal before the answer, a warning after it). Before the answer the start waits at most 5 s more, then returns
  the original error.
- A12 (P2): rejected media sections are skipped, session-level fingerprints count, names compare without case, SHA-384/512 lines may sit beside SHA-256, weak or malformed lines
  are refused.
- A13 (P2): audio is mixed and resampled (low-pass) while decoding, the permit moves into the blocking task, a cancel flag and a 30 s limit stop it, a decoder panic is a 400. A chained
  stream is refused. `sampleRateHz` is ignored for these types: the container names its rate. No shipped client sends them yet: this is the host API only.
- A14-A16 (P2): dependency notes and licence notices added, new logic in new files, and one golden frame read by the contract, client-core and web tests.

## Found while checking

- The production web build put the lazy Live session chunk at 21,098 B gzip against its 21,000 B ceiling. The transcript test vectors were exported from
  the public entry of `@goat2/client/live-transcript` and shipped in that chunk. Their one test now imports them directly: 20,742 B, ceiling unchanged.
- A socket that opened just after the kill switch was set during a reattach stayed open. It is closed now (regression test failed first).

## Code review (round 1) and fixes

Independent review at `6e193ca02e3`: Opus 5.6 (high), read-only, NO-GO with 1 P1, 3 P2, 4 P3. No way was found to send anything other than the
text on the card. Each fix below has a regression test that failed first, except where noted.

- R1 (P1): a reattached call could stay silent and say "Listening", because only the event socket was restored. The page now watches the audio
  connection. When it fails the call gets a new session, at once if the host is attached, or as soon as the host can be reached again.
- R2 (P2): the turn watch kept its old value while nobody listened, so session-bound speech after the first turn change was refused.
- R3 (P2): the kill switch is watched for the whole session, also while its socket is away, and a ticket request ends after 10 s.
- R4 (P2, open): a page that is newer than its host uses v2 there too. On a host without this change a sideband failure still ends a Codex call, an
  OpenAI call can decline or open a host job but not approve it, and an abandoned start holds the microphone for up to 15 s. The page has no version signal to tell
  such a host apart. The kill switch returns the page to v1.
- R5 (P3): the page refuses the same hidden characters as the host, so the model hears of it at once. The set gained blank letters and soft hyphens.
- R6 (P3, no test of its own): an action without words is left out of the card instead of shown as a raw code.
- R7 (P3): a close that follows a sideband failure before the answer no longer cuts the wait for the answer.

Round 2 at `3b24a51e197`: GO, no P0 or P1, all findings but R4 closed. One new P2, fixed after it with a test that failed first: when the audio failed while
the page still believed its socket was open and the host was out of reach, the renewal failed at once and ended the call. The page now closes that socket with
code 4000, which the host treats as a loss, and the call waits for the host like after any other loss. This last fix was not reviewed again.

## Visual change

`LiveActivityCard.tsx` keeps its layout, sizes and styles, and no CSS changed. A host job that waits for the person now uses the approval form that client
tools already used: the thread's name in the title, the exact text, and "Don't send" and "Send" where "Open thread" and "Don't send" were. The existing
meta line says when the text arrives (after the current work, or into it), in all nine languages. Before and after pictures come from
`apps/web/src/voice/LiveActivityCard.browser.test.tsx` and the same test against the card of the base commit.

## Proofs

Code head `f8e8b62bc51395e2c3008b26a80b865380c60e97`, with `origin/goat2` at `2dabcb1fe3808ad71290d168550a25a6adcbeb5c` merged in. Linux, one build job, two test
threads. The Rust runs were made at `3b24a51e197ed2aecc5c3c421351f065df3eebcc`. Only web files and this entry changed after it.

- Rust tests: goat2-contracts `generated` and `live_voice_v2` 14, goat2-engine-codex `realtime` 17, goat2-host-speech 219, goat2-client-core `live_voice` 12,
  goat2-host-mcp-dispatch `live_actions` 24, goat2-host-ws lib 711 (1 ignored), goat2-host `live_action_bridge` 10. All passed.
- Clippy with warnings denied on contracts, engine-codex, host-speech, client-core, host-mcp-dispatch and host-ws (all targets), and `cargo fmt --all --check`: clean.
- Web unit tests of `src/voice` 184, `@goat2/client` 4169, Live browser tests in Chrome 22: all passed. Web and client typecheck and oxlint: clean.
- Production web build: live-voice-session 20,920 of 21,000 B gzip, limits unchanged.
- `check:ratchets` (no cap changed, host-core source untouched), `check:parity`, `check-discipline`, `check:frontend` and `check-layers`: passed.

## NOT RUN

- NOT RUN: a real Codex, OpenAI or speech provider call. The sideband failure is reproduced with a fake child process.
- NOT RUN: a real sleep, network change or audio connection failure in a browser. Tests use fake sockets and peers.
- NOT RUN: this page against an older host (see R4).
- NOT RUN: compressed dictation from a phone. No shipped client sends M4A or Opus yet.
- NOT RUN: fuzzing of the audio decoders.
- NOT RUN: macOS and Windows builds, the whole workspace test suite, and `apps/mobile-*` (unchanged).
- NOT RUN: repeated runs of the new tests under CPU load.

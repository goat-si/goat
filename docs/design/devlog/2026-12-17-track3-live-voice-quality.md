# Track 3: Live Voice motion, speech accuracy and correction

## Goal and base

Base `a0d476596ef50186d79963bd7f90872180c70ca5` (`origin/goat2`). Live Voice on web trailed current voice apps in
motion and in what the person sees of their own speech. Verified on the base: the orb smoothed levels per call (two orbs
or a render that read the meter made it move faster), it had no noise gate, it drew the person's voice and GOAT's voice
the same way, the PCM routes (Gemini, on-device) fed it no reply level, the five waiting states shared one spinner, and a
user's line showed nothing until a word settled. A conversation held by another machine (a secondary desktop looking at
a peer thread or the Hub's bot) fell back to a v1 start on this host with an id this host does not hold.

## Web motion (lead)

- `apps/web/src/voice/orbMotion.ts` (new): frame-rate independent level follower, damped spring (stiffness 220,
  damping 26, settles in about 240 ms without visible overshoot; a 64 ms clamp so a stalled tab never jumps), input noise
  floor (rises 3 dB/s, falls 24 dB/s, gate at floor + 6 dB and never below -50 dBFS), two-band split (120-700 Hz,
  1.8-4.2 kHz) and the pose each state pulls the orb to.
- `liveVoiceAudioMeter.ts`: microphone follows at 28 ms attack and 160 ms release, the reply at 45/200 ms; a second read
  in the same frame returns the first reading; renders use `peekLiveVoiceAudioLevels` and never advance the meter; the
  floor learns the room only while the reading sits near it; a latched `inputSpeaking` (on at 0.08, off after 250 ms below
  0.05) replaces the raw threshold in `deriveLiveVoiceOrbState`, so the "hearing you" state no longer flickers.
- `liveVoicePcm.ts`: the PCM player taps its gain node with an analyser and registers it (`attachOutputAnalyser`), so
  the orb follows Gemini and on-device replies.
- `LiveVoiceOrbCanvas.tsx` + `liveVoiceOrb.css`: the person's voice opens a halo around a nearly still disc, GOAT's voice
  moves the disc, a barge-in contracts it, other states rest; state changes glide on the spring; the loop stops after
  450 ms of silence and a 120 ms check wakes it (before, it waited for the next React render, up to a second). Rings:
  one arc (connecting, switching), two arcs (working), dots (thinking), a pulsing dashed ring (reconnecting). Reduced
  motion (OS or `html[data-reduced-motion]`) draws every state still and shows one dotted ring instead of a frozen arc.
  Listening stays a still draw, as decided in [the orb UX entry](./2026-12-14-live-voice-orb-and-composer-ux.md).

## Captions and correction (lead)

- `packages/goat2-client/src/liveTranscript/phantom.ts` (new, exported as `@goat2/client/live-transcript/phantom`): a
  settled user line that is only a known silence phantom (video outros, subtitle credits, music notes) is recognized, and
  a phrase of one to six words repeated three or more times collapses to one; ordinary short replies and doubled words
  stay. The web row (`LiveUtteranceBlock.tsx`) and the pill preview apply it when they show the person's words; the
  timeline itself keeps every row. It is a module and subpath of its own because the Live session chunk is at its budget
  (`check:entry-bundle` `live-voice-session` 21,000 B gzip): kept in `normalize.ts` or re-exported from the package index
  it landed in that chunk (21,430 B) or merged the session into the panel chunk. Mobile does not apply it yet; its row
  can adopt the same two functions.
- `LiveUtteranceBlock.tsx`: while the person speaks, the settled words keep full ink and the words still open to revision
  follow in muted ink (`held`), so the line grows in place. A settled line of the person's offers a fix (pencil beside the
  bubble, on hover or focus; always visible on touch) where the call takes typed input; the inline editor is IME safe,
  Escape closes it, and `liveVoiceCorrection.ts` stops a reply in progress and sends the corrected words with a short
  correction preamble; the transcript shows the corrected words only. The call goes on.
- `voiceCapture.ts`: every Live and dictation microphone asks for mono with echo cancellation, noise suppression and
  automatic gain (`openLiveMicrophone`), and falls back to a plain request on `OverconstrainedError`. The WebRTC routes
  used a bare `{ audio: true }` before.

## Secondary machine routing (lead, P0-7)

- `liveVoiceV2Binding.ts`: a user or worker thread another machine holds (`:remote:[node, id]` key) is named on v2 by its
  own id (`thread:<id>`); the host resolves a unique, reachable peer card for it and refuses anything else
  (`live_actions/scope.rs`). A bot's chat on another machine cannot be named.
- `liveVoiceSession.ts` `connect`: when such a call would run on v1, only the OpenAI key route may serve it (its tools run on
  this page and name the machine). Any other v1 route ends with the new cause `remote_machine`, which says the
  conversation is on another computer and offers Voice settings. Mobile through a secondary already refuses a remote
  thread (`liveConversation.ts`); routing a phone's call to the Hub needs a host relay and is left open.

## Verification (lead)

- `@goat2/client` vitest `src/liveTranscript`: 46 passed, including the phantom and repetition cases.
- `apps/web` vitest unit + unit-compiled `src/voice`: 158 passed; `orbMotion.test.ts` 13, meter timing 4 new.
  `liveVoiceV2Scope.test.ts` 3 new tests failed on the base binding and session (v1 start posted for a remote thread and
  the Hub bot; peer thread not named on v2) and pass now.
- Chromium (`--project browser src/voice`): 14 passed, including `LiveVoiceOrb.browser.test.tsx` (states by pixel: halo
  only for the person's voice, barge-in contraction, ring per state; motion: no frame carries more than a third of a
  level step; reduced motion ring; tentative tail, a hidden phantom line, a loop shown once and the correction form in light and dark).
- `pnpm typecheck` in `apps/web`, `pnpm check:ratchets`, `pnpm lint:oxlint` on the touched folders, `check:entry-bundle`
  (session 20,866 / 21,000 B, panel 21,206 / 24,000 B gzip): pass.

NOT RUN: a real microphone in a real room and a listening test with the trained on-device model; motion was checked with
synthetic levels in Chromium. NOT RUN: mobile UI (no mobile file changed; the shared transcript change reaches mobile
through `@goat2/client`).

## Host speech (Astra)

Base `a0d476596ef50186d79963bd7f90872180c70ca5`. This section describes the working tree before the lead's commit.
Paths below are relative to `crates/goat2-host-speech/src/speech/`.

- `endpoint.rs` classifies the latest accepted nonempty preview and stores its ending category. `realtime/ws.rs` uses it in local v2 and composable v1. Both stop at the first endpoint in packed PCM and process the remainder as a new turn. Explicit v1 commits still finish immediately.
- `vad.rs` counts debounced voiced frames separately from pre-roll and quiet frames. The new limit preserves elapsed silence and takes effect on the next complete frame. Resumed speech can still cancel the end. Dictation and other transports keep fixed thresholds and a 300 ms default.
- `transcript_guard.rs` screens previews and finals for whole outro and credit lines, nonverbal output, and more than six words from under 250 ms of voice. It reduces three or more consecutive copies of a one-to-six-word phrase to one and preserves doubled words. A rejected final yields an empty v2 discard or no v1 transcript.

| Latest signal, in precedence order | Silence target | Reason |
| --- | ---: | --- |
| Unfinished Korean or English ending, comma or ellipsis | 1400 ms | Leave room for a continuation even after a brief fragment |
| Known reply, or at most two words under 700 ms voiced | 550 ms | Return short replies sooner than uncertain turns |
| Sentence punctuation or a Korean final ending | 650 ms | Allow a short pause after a likely sentence |
| Unknown or missing preview | 800 ms | Avoid assuming that little audio means a complete answer |

Targets are capped at 2000 ms and rounded up to 20 ms frames (550 becomes 560 and 650 becomes 660).
The opt-in noise estimate learns only from idle frames, rising at 4 dB/s and falling at 32 dB/s between -50 and -34 dBFS.
Onset and release use the greater of the configured threshold and the floor plus 9 and 5 dB respectively.
The ceiling leaves room for -24 dBFS speech. Synthetic tests cover a -40 dBFS bed, two-frame onset, a mid-sentence pause and recovery in a quiet room.

Observed red before implementation, then green in the final run:

- `adaptive_floor_releases_over_noise_and_still_hears_speech`
- `local_waits_for_unfinished_phrases_and_counts_only_voiced_frames`
- `local_suppresses_phantom_previews_and_discards_finals`
- `local_collapses_repeating_phrases_in_previews_and_finals`
- `composable_filters_both_paths_and_keeps_the_latest_nonempty_partial_until_commit`

The expanded `drops_only_whole_outros_credits_and_nonverbal_captions` also failed on an ellipsis in a news sign-off before normalization was corrected.

Final local checks on this slice:

- `scripts/disk-preflight.sh` passed with 835 GB free and kache 2.4.0 ready.
- `cargo fmt -p goat2-host-speech -- --check` exited 0.
- `cargo test -p goat2-host-speech` passed 170 tests with 0 failed, 0 ignored and 0 filtered out. No doc tests were defined.
- `cargo clippy -p goat2-host-speech --all-targets -- -D warnings` exited 0.
- All touched Rust files are below 1000 lines. Local worker tests moved from `realtime/v2_tests.rs` to `realtime/local_v2_tests.rs`.

NOT RUN: Physical microphone and trained-model listening tests. Synthetic PCM and scripted transcripts verify timing and filtering, not recognition accuracy in real rooms.
NOT RUN: Workspace-wide checks, packaged app and CI. Suffixes can be ambiguous and a noise source already above onset at startup may be classified as speech before the floor settles.

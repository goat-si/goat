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
  stay. The web row (`LiveUtteranceBlock.tsx`) applies it to recognized user lines; the timeline itself keeps every row. It is a module and subpath of its own because the Live session chunk is at its budget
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

- `liveVoiceV2Binding.ts`: a thread another machine holds (a `:remote:[node, id]` key, or a card that names a machine) is
  never named on v2. The host resolves `thread:<id>` to whichever machine holds that id now
  (`live_actions/scope.rs` `peer_card`), without the machine the page asked for, so the call could bind a same-id
  thread elsewhere (review round 1, P0). Naming the machine needs a host contract change and is left open.
- `liveVoiceSession.ts` `connect`: such a call runs only on the OpenAI key route (v1, whose tools run on this page and name
  the machine). Every other route, Gemini included, ends with the new cause `remote_machine` ("this conversation is on
  another computer", Voice settings). A running v1 call that follows into such a thread restarts through the same gate
  instead of moving in place. Mobile through a secondary already refuses a remote thread (`liveConversation.ts`);
  routing a phone's call to the Hub needs a host relay and is left open. Open (P2): Live > switch to the bot names only a
  bot id, so a Hub bot picked there is not recognized as remote on v1 (unchanged from the base).

## Review round 1 (Astra 6.3 and Neon on 26ee980bcb3)

Astra: 2 P0 / 6 P1; Neon: 0 P0 / 3 P1 (overlapping). All fixed, each with a test:

- P0 wrong machine: above (v2 peer naming removed; follow restarts through the gate).
- P0 stale correction: only rows after the last scope change or earlier session offer a fix (`correctableFrom` in
  `liveVoiceCorrection.ts`); a correction always goes to the call's current target.
- P1 phantom/loops: digits never collapse ("1000000", "123123123"), unspaced collapse only for Hangul units of three or
  more syllables, stage directions only in brackets, broadcaster sign-offs only with a three-syllable name, Amara only as
  a credit; typed lines (`LiveUtterance.typed`) and GOAT's words are never filtered; the pill shows the raw tail again.
- P1 rejected v1 preview: the host clears an emitted preview with an empty same-turn user delta (Host speech section).
- P1 v2 correction text: v2 sends the corrected words alone (the host captions what it receives).
- P1 Escape: the correction editor is an Escape owner (`data-slot="live-correct-popup"`), with an IME guard.
- P1 reduced motion: the OS media query now matches the per-state ring selectors' specificity.
- Found while proving Neon's P2 (orb restarts on every render): the orb never re-synced after mount at all. Its
  post-commit ref callback kept one identity under React Compiler, so a state change (listening to speaking) left the
  pose and loop as they were; this was already so on the base. A key on the sync marker now remounts it on every
  visual change (browser test fails on the earlier canvas), and a render that changes nothing draws no frames.

## Review round 2 (final; Astra 6.3 and Neon on 71c23759a0b)

Neon: 0 P0 / 0 P1 (round 1 P1s verified fixed; three P3 notes). Astra: 2 P0 / 3 P1. Round 2 is the last review round
the owner rules allow, so these were fixed after it with a test each (red on 71c23759a0b, green after) and checked by
the lead; no third review ran.

- P0 v2 correction across a scope change: the host's scope-change snapshot replays the previous target's finals and
  drops the marker, so `correctableFrom` cannot tell old lines from new ones on v2. Inline correction is now v1 only
  (`sendLiveVoiceCorrection` refuses protocol 2; the pencil is not offered there); on v1 the page owns the timeline,
  a session change archives rows and a follow writes a marker.
- P0 recent threads menu: `recentLiveVoiceTargets` returned a peer card's raw id (already so on the base), so picking a
  peer's thread named a same-id local thread. It now returns the store key (`threadKey`), which the remote gate sees.
- P1 typed echoes on v2: the host's caption of typed text is not marked, so speech clean-up (phantoms, loops) applies only
  where every user line is heard or marked typed (v1, or a call without typed input).
- P1 late withdrawal: an empty on-device preview now also withdraws the same turn's line after the 8 s timeout settled it
  (`reduce.ts`).
- P1 host loops of numbers: `transcript_guard.rs` no longer collapses a repeated phrase that holds a digit ("7 7 7").

NOT RUN: a third independent review of these five fixes (owner rule: at most two rounds); the coordinator then ran an
exact-head review (next section).

## Coordinator exact-head review of f326572e2d7 (Astra, 3 P0 / 3 P1)

Each finding has a test that fails on f326572e2d7 and passes after:

- P0 Live > switch to the bot sent only `bot:<id>`, so a Hub bot's call read as this host's bot. The shell context now
  carries the open bot chat under its store key (`activeBotChatKey`, from `Workspace.tsx` `botThreadKey`) and
  `liveVoiceHeaderTarget.ts` names it, so the remote gate sees the machine.
- P0 a BYOK proposal resolved a peer's thread by its store key but saved the raw id, so approving it dispatched to a
  same-id local thread and Thread Live refused its own remote thread. The pending approval and its card keep the key.
- P0 a line whose empty reservation started on target A, expired, and settled after a follow to B sat after the marker
  and offered a fix that would go to B. A line now offers a fix only if it started after the last scope change
  (`correctableFrom` returns the marker; `ItemRow` compares `startedAtMs`), and the editor captures the call's binding
  when it opens; `sendLiveVoiceCorrection` refuses a fix whose binding changed.
- P1 speech clean-up used the call's protocol, which resets when the call ends, so archived typed lines got cleaned.
  Each line now carries its provenance (`LiveUtterance.heard`: every part came from a recognizer); only heard lines are
  cleaned, during and after the call.
- P1 an empty on-device preview now withdraws settled parts of its turn also while a newer preview of the turn is open.
- P1 digits of any script (`\p{Nd}` on web, `char::is_numeric` on the host) keep a repeated phrase ("７ ７ ７").
- P2 (optional, done): while an orb draws no frames (rest, reduced motion) it reads the meter every 200 ms, so the
  latched "hearing you" state lets go.

## Coordinator second exact-head review of a67fe227225 (Astra, 1 P0 / 2 P1)

Each finding has a test that fails on a67fe227225 and passes after:

- P0 the correction boundary still leaned on what is visible: a late final at the same millisecond as the marker, or a
  marker pushed off the 200-row screen, left an old target's line correctable. `liveVoiceTimeline.ts` now keeps a
  scope generation that grows on every target change (marker), session rollover, end and reset (v2 scope changes do not
  count: inline correction is v1 only);
  each row keeps the generation it first appeared in (a late-filled reservation keeps the one it started in). The
  pencil (`LiveTranscript.tsx` `ItemRow`) and the submit (`sendLiveVoiceCorrection` with the row id) both require the
  current generation; the marker and timestamp checks are gone.
- P1 the thread preview returned the card's raw id, so Open thread (and Follow after it) went to a same-id local thread.
  The preview and the recent threads menu moved to `liveVoicePanelData.ts` (panel chunk); the preview returns the key it
  was opened with.
- P1 `list_active_threads`, the context lines (Active Thread, Focused Thread, siblings), the thread read output and the
  search card rows gave the model and the screen raw ids, so a delegate_to_thread with one proposed the local thread.
  They now use the store key (`keyOf` = `threadKey(card.id, card.machine)`), and the active marker compares keys.

## Coordinator third exact-head review of e3c8418fef7 (Astra, 1 P0 / 1 P1)

Each finding has a test that fails on e3c8418fef7 and passes after:

- P0 the row generation map evicted oldest-first at 1,000 entries, so after a target change and enough activity rows an
  open reservation lost its generation and its late final inherited the new one. Only the person's lines are tracked
  now (the only lines a fix can come from), and none is forgotten during a call, even after the reducer drops the
  reservation's segment; a new call starts empty. Past 50,000 lines the map stops answering for the rest of the call,
  so no line offers a fix (fail closed).
- P1 the compiled row cached `rowIsInCurrentScope(item.id)` (React Compiler saw no reactive input), so after an ordinary
  follow the pencil stayed on the old target's line. The transcript subscribes to the generation
  (`useLiveScopeGeneration`) and passes it to each row, which compares its own generation against that prop.

## Verification (lead)

- `@goat2/client` vitest `src/liveTranscript`: 49 passed, including the phantom, repetition, digit, provenance and withdrawal cases.
- `apps/web` vitest unit + unit-compiled `src/voice`: 166 passed after the third coordinator review fixes; `orbMotion.test.ts` 13, meter timing 4 new.
  `liveVoiceV2Scope.test.ts` 3 new tests failed on the base binding and session (v1 start posted for a remote thread and
  the Hub bot) and pass now; round 1 replaced the v2 peer naming tests with ones that expect `remote_machine`, and added
  the v2 correction text test (red on the earlier session) and `correctableFrom`.
- Chromium (`--project browser src/voice`): 18 passed after the third coordinator review fixes, including `LiveVoiceOrb.browser.test.tsx` (states by pixel: halo
  only for the person's voice, barge-in contraction, ring per state; motion: no frame carries more than a third of a
  level step; reduced motion ring; tentative tail, a hidden phantom line, a loop shown once and the correction form in light and dark).
- `pnpm typecheck` in `apps/web`, `pnpm check:ratchets`, `pnpm lint:oxlint` on the touched folders, `check:entry-bundle`
  (session 20,990 / 21,000 B, panel 21,865 / 24,000 B gzip): pass.

NOT RUN: a real microphone in a real room and a listening test with the trained on-device model; motion was checked with
synthetic levels in Chromium. NOT RUN: mobile UI (no mobile file changed; the shared transcript change reaches mobile
through `@goat2/client`).

## Host speech (Astra)

Original base `a0d476596ef50186d79963bd7f90872180c70ca5`. Review fixes are relative to `26ee980bcb393f0c818841eaa8be70e8e79b2614`.
Paths below are relative to `crates/goat2-host-speech/src/speech/`.

- `endpoint.rs` classifies the latest accepted nonempty preview and stores its ending category. `realtime/ws.rs` uses it in local v2 and composable v1. Both stop at the first endpoint in packed PCM and process the remainder as a new turn. Explicit v1 commits still finish immediately.
- `vad.rs` counts debounced voiced frames separately from pre-roll and quiet frames. The new limit preserves elapsed silence and takes effect on the next complete frame. Resumed speech can still cancel the end. Dictation and other transports keep fixed thresholds and a 300 ms default.
- `transcript_guard.rs` screens previews and finals for whole outro and credit lines, nonverbal output, and more than six words from under 250 ms of voice. It reduces three or more consecutive copies of a one-to-six-word phrase to one and preserves doubled words. A rejected final yields a v2 discard. Composable v1 clears a previously emitted preview with an empty user delta on the same turn.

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

### Host review fixes

All three new regressions failed on the reviewed code and passed after the fixes.

- `rejected_or_empty_final_clears_only_an_emitted_user_preview` caught missing replacements after both a rejected and a blank final. In `realtime/ws.rs`, the open slot tracks whether it sent a preview. Accepted finals and slots with no visible preview send no empty delta. The wire format stays unchanged.
- `barge_in_restores_split_onset_and_preroll_without_duplicating_a_partial_frame` measured 1160 bytes in the new slot before the fix. It now verifies all 3200 expected bytes in order. On a VAD interruption the new slot gets the two pre-roll frames, the debounced onset and the trailing partial frame exactly once.
- `standalone_korean_answers_do_not_override_continuations` caught a 1400 ms hold on a brief standalone answer. Only the exact words 사과, 보고서 and 여기서 bypass the suffix heuristic when used alone. A comma, ellipsis or longer phrase retains the continuation rules.

Final local checks after review:

- `scripts/disk-preflight.sh` passed with 830 GB free and kache 2.4.0 ready.
- `cargo fmt -p goat2-host-speech -- --check` exited 0.
- `cargo test -p goat2-host-speech` passed 173 tests with 0 failed, 0 ignored and 0 filtered out. No doc tests were defined.
- `cargo clippy -p goat2-host-speech --all-targets -- -D warnings` exited 0.
- All touched Rust files are below 1000 lines. Local worker tests moved from `realtime/v2_tests.rs` to `realtime/local_v2_tests.rs`.

NOT RUN: Physical microphone and trained-model listening tests. Synthetic PCM and scripted transcripts verify timing and filtering, not recognition accuracy in real rooms.
NOT RUN: Workspace-wide checks, packaged app and CI. Suffixes can be ambiguous and a noise source already above onset at startup may be classified as speech before the floor settles.

# Live on mobile: call sheet, call pill, shared transcript

## Scope

Base `6a01df57431cafa9908ceaa6bd498a211e43f74f` (PR 1, the Live v2 contracts and `@goat2/client/live-transcript`).
The branch was rebased onto `ee9d55bc011` after the transport (#6165) and action (#6166) slices landed;
neither touches `apps/mobile`. This slice moves the phone's Live surface onto the shared timeline reducer, replaces the centered
two-line caption with a call sheet and a call pill, and fixes the reproduced mobile defects. It
touches `apps/mobile` only. Class C3; the media bridge, consent and capture lifetime were treated as C4.

## What changed

- `apps/mobile/src/state/liveTimeline.ts` is the one writer of the transcript: events go through
  `reduceLiveTimeline`, React sees at most ten commits a second, and one timer is armed at
  `nextFlushAtMs`. A v2 epoch gets a fresh reducer and earlier epochs stay on screen as history.
- `liveSpeech.ts` and `liveRtc.ts` no longer keep their own caption strings. Composable and
  legacy previews reach the reducer as replace, realtime deltas as per-role append, both through
  `adaptLegacyLiveEvent`. Turn ids are scoped by host session. A host session `closed` event is
  never forwarded as the end of the call.
- `liveConversation.ts` separates the call (ownership, pairing, grant, scope) from capture (unmuted,
  foreground). Mute or backgrounding aborts the current capture generation, stops native capture and
  removes the unsent preview; listeners, the thread mount, the transcript and reply playback stay.
  On the realtime route mute is a message to the media document (`liveMediaBridge.ts`); the WebView
  stays mounted and the microphone track starts disabled until the answer arrives with the mute state.
- Failures carry a cause (`mic_denied`, `mic_busy`, `host_offline`, `disconnected`, `limit`,
  `start_failed`, `host_outdated`, `not_allowed`) with its own sentence and recovery step. An
  established session that drops reconnects once on the same route within eight seconds, after the
  call is revalidated; a refusal is never retried or rerouted and nothing spoken is sent again.
- `liveReply.ts` streams the thread's answer as one assistant utterance and shows the run as one
  card with its last five steps. A run that ends without an answer marks the card and the call goes on.
- UI: `LiveCallSheet`, `LiveTranscriptList` (start-aligned, full text, Korean word wrapping,
  auto-scroll that yields with a "Jump to latest" pill), `LiveUtteranceRow`, `LiveActivityRow`,
  `LiveThreadPreviewSheet`, `LiveDock` (Mute, Stop speaking, Type, ink-filled End),
  `LivePresenceOrb` (still in silence, ring only while waiting, scale only while someone speaks)
  and `LiveCallPill` with working Mute and End. Hue appears only on the needs-you dot and on errors.
- Consent: `liveVoiceConsent` in `mobile-preferences.ts` stores `environmentId|penNodeId`. It
  only skips the disclosure text on a fresh open; every start still checks pairing, grant and scope,
  a cross-computer switch never starts by itself, and a re-paired computer shows the disclosure again.
- End in the sheet releases the call at once and leaves a read-only ended transcript (Call again,
  Close). End in the pill closes at once. Type opens the existing thread composer.
- 43 new `gt()` strings in all nine catalogs.

## Decisions and limits

- Live v2 sessions are behind a build switch that is off by default (`liveV2Enabled()`,
  `EXPO_PUBLIC_LIVE_V2=1`). `apps/mobile/src/connection/penHttpTunnel.ts:677` accepts
  `/ws/speech/live/<id>` but not `/ws/speech/live/v2/<id>`, and that file is outside this slice. With
  the switch off no v2 request is made. With it on, the phone asks the host's own route
  (`/api/speech/live/v2/capabilities`, 404 keeps the v1 routes), starts with
  `thread:<id>` or `bot:<id>` as the host resolves it
  (`crates/goat2-host-speech/src/speech/realtime/http.rs`, `target_kind`), and reads the coded status of a
  refused start. `liveV2.ts` validates the capabilities, the start reply and every frame (256 KiB cap,
  session, epoch, kinds), maps phases and codes, sends one resync per gap, declines open requests
  before stop and never calls the thread turn: in a v2 session the host is the only consumer of what
  is said. Only `codex_webrtc` is used; the other transports stay on v1. Not exercised against a
  running v2 host.
- Approve is offered only when a card carries the exact payload (`approval.text`) with a request id
  and the approve action. `LiveV2Work` has no such field today, so a real v2 request shows the host's
  title and summary, Decline and Open thread. A request still open when the call ends on the phone is
  marked cancelled; only a host frame can mark it declined.
- Not built: grouping of three or more read-only cards, the overflow menu (the speaker toggle sits in
  the header), typed input into the call on v1 routes, a saved call summary.
- `apps/mobile/src/hermesRuntimeSafety.test.ts` gained one `CHECKED_SAFE` entry for
  `packages/goat2-client/src/liveTranscript/normalize.ts`: the phone bundle now reaches
  `graphemePrefix`, which returns its fallback first when `Intl.Segmenter` is missing.
- The transcript list uses LegendList (`legendListGuard.test.ts` forbids a production FlatList).

## Evidence

Red on the base, replayed against the base copies of `liveSpeech.ts` and `liveRtc.ts`:
previews "오늘" then "오늘 날씨" rendered `오늘오늘 날씨`; interleaved "네", "PR", " 열게요." rendered
`네PR 열게요.`. The base tests also encode mute as teardown
(`liveConversation.test.ts` "discards late speech after mute" expected zero listeners;
`LiveOrb.test.tsx` expected a second dispose after backgrounding).

Green on this slice (counts from the final run are on the PR):

- `pnpm --filter @goat/mobile test liveConversation liveSpeech liveRtc LiveOrb liveV2 liveMediaBridge startupModuleGraph`
- `pnpm --filter @goat/mobile test` (whole mobile suite, including `catalogs`, `colorClassCoverage`,
  `hermesRuntimeSafety`, `legendListGuard`)
- `pnpm --filter @goat/mobile typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`,
  `node scripts/check-discipline.ts origin/goat2`, `git diff --check`

Exact-head review, round one (FAIL, four P1), all folded with tests: a final that arrives while
mute or leaving the foreground lands during session teardown is neither shown nor sent (the caller
now shows or drops the final); a realtime microphone track is disabled whenever the app is not in
front, not only when muted; a session the host closes on purpose (`client_revoked`, `host_shutdown`,
any explicit close or error) is final and only a silent drop reconnects; a retry starts only when
the disclosure was accepted under the current pairing and voice grant, otherwise it returns to the
disclosure, and the stored key now includes the voice grant id.

Round two left one P1 on the composable route: a revocation or a refused start that arrived
together with a pause (mute, leaving the foreground) was treated as that pause and capture started
again on return. An explicit failure is now reported before pause handling; only an attempt this
side cancelled is swallowed. Two tests failed without the change and pass with it.

The confirmation pass found one more ordering case and it is folded too: a pause releases the
audio session token, so a pending activation answers false; that is this side's cancellation, not
a busy microphone, and a microphone the system takes away as the app leaves the foreground is part
of the pause as well. Both have tests that fail without the change.

Open before the v2 switch is turned on (review P2): the speech tunnel route for
`/ws/speech/live/v2/<id>`; the `bot:<bot>:thread:<thread>` target form for a bot tab; driving the phase
label from reducer state after a snapshot instead of the raw frame; a paired run against a v2 host.

Plan audit: three rounds by an independent reviewer; five P1 from round one and two partial P1 from
round two were folded before the build (v2 switch and route, capture generation, consent identity,
approval payload, end-time decline, baseline captures and the foreground-return regression).

Simulator, Release Hermes build of the Dev variant with `EXPO_PUBLIC_SHOWCASE=1`, iPhone 17 simulator
(iOS 27.0), paired to the scratch Dev host started by `scripts/mobile-paired-e2e.ts --udid`. The app was
built from the source tree of the commit recorded on the PR. The brief named this device class and
kept the shared `GOAT Dev iPhone` free.

- Before, base `6a01df57431c`, same device and pairing: the disclosure as centered text under the
  sphere; the call as a sphere with one status word and no transcript; collapsed, a 60 pt sphere
  over the thread header with no mute and no end.
- After, real entry from the composer's Live button: disclosure and "Start call"; the microphone
  prompt; "Listening" with the empty state; Mute shows "Muted" and "Turn the mic on to talk.",
  Unmute returns to "Listening" with no "Connecting" between; Home and reopen leaves the call open
  and muted (still open 12 s later); the pill sits under the thread header with Mute and End; End
  in the sheet shows "Call ended" with the call's length, "Call again" and "Close".
- After, staged fixture (`showcaseLiveCall.ts`, scenes `live-light`, `live-dark`, `live-pill-light`,
  `live-pill-dark`): the populated sheet with Korean and English text, a host search card, a running
  thread card, the approval card with its exact text and the dock, and the pill over a thread, in
  Light and Dark. The conversation and the search card are v2 server frames through the reducer;
  the run card and the approval card are staged local activities.
- JS_ERROR_EVENTS=0: no line matching a JS exception pattern (unhandled JS exception, RCTFatal,
  invariant violation, TypeError or ReferenceError) in the app's log for the final run, and the app
  stayed up through every flow. The line count of that log is on the PR.
- Observed and left as is: when the app leaves the foreground during an unmuted composable call the
  speech session drops, one reconnect completes, and then the background event mutes the call. The
  transcript shows "Reconnected" and the call ends up muted, with no error.
- Phone Use drove every tap and read every state. PNG files were written with
  `xcrun simctl io <udid> screenshot` because Phone Use returns no file. Phone Use refused every
  swipe with `policy_denied` (nothing sent).
- NOT RUN on the device: touch scrolling of the transcript with the "Jump to latest" pill, the
  swipe-down collapse and dragging the pill (swipes refused, see above); these are covered by
  `LiveOrb.test.tsx` only.

- NOT RUN: a real call with two-way audio on a device; the simulator has no usable microphone path
  to a voice provider.
- NOT RUN: a live v2 host, a real network drop and reconnect, a headset route change.
- NOT RUN: Android. Hangul line breaking on Android and the word-joiner fallback are unverified.

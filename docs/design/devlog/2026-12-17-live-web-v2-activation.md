# Live v2 on web: on by default, Codex and OpenAI held on v1 (PR 4.5)

## Scope

Base `c4cd423907fc5979bfb01af3fe264875222c1eaf` (`origin/goat2` with PR 1 to 5, 3.5 #6167 and 3.6 #6170). Closes
the list in [2026-12-17-live-web.md](./2026-12-17-live-web.md), "Before the v2 switch flips", and turns the v2 wire
on for web. Every change is in `apps/web/src/voice/`; no crate, mobile or shared package file changed.

## What changed

- Default on, with a kill switch. `isLiveV2Enabled` (`apps/web/src/voice/liveVoicePreferences.ts`) is true unless
  `localStorage["goat2:live-v2"]` is `"0"`; `"0"` turns v2 off at once, a running call included, as before. A host
  without `GET /api/speech/live/v2/capabilities` (404, refusal, malformed body) stays on v1.
- Codex and OpenAI stay on v1. `pickLiveV2Transport` returns null for those routes unless the switch is `"1"`
  (`isLiveV2OptedIn`, `isLiveV2TransportAllowed`), so "auto" runs them on v1 and never trades one for another
  provider. Codex: see "Real host". OpenAI: on v2 a send becomes a host job that this page cannot approve yet (the
  `work` frame carries no exact payload), where v1 approves it on screen. Gemini (v2 only) and on-device (the same
  local transcription as v1) use v2 when the host offers them. The opt-in is read again at every step of a start.
- Scope changes wait for the host. `LiveV2Channel.selectScope` (`apps/web/src/voice/liveVoiceV2.ts`) sends
  `select_scope` and holds every later control (bounded, 64) until a frame with a higher `scopeRevision` arrives
  (the host's snapshot from `events.rs` `change_scope`). Held controls then go out in order, stamped with the new
  revision; approvals, job cancels and tool proposals of the old target are dropped and reported undelivered. A
  second move during the first is sent after the first is acknowledged (the host refuses two at once). An error at
  the old revision during a move, or no answer within 12 s (the host's resolve bound is 10 s), abandons the move and
  starts a new session on the target the screen names (`liveVoiceV2Binding.ts`, `createLiveV2ScopeSwitchWatch`).
- A call with no traffic ends within 2 s of the kill switch being set (`openLiveV2Session` watches it while the
  socket is open); before, it ended with the next frame.
- Canonical targets. `liveV2TargetRef` emits `thread:<id>`, `bot:<id>` for the bot's default chat and
  `bot:<id>:thread:<id>` for a chat tab, as `crates/goat2-host-mcp-dispatch/src/live_actions/scope.rs` resolves them.
  A machine-scoped chat id cannot be named on this host's wire and stays on v1 (before, a remote bot's call named
  the local `bot:<id>`). Thread Live names a user or worker thread `thread:<id>` and a bot's chat by its bot
  (`bot:<id>[:thread:<id>]`), as the host resolves them.
- Move or restart. The host keeps a session through `select_scope` only when the new scope grants the same features
  (`v2.rs` `complete`, otherwise `revoked`): a follow moves the session only between two known local user or worker
  threads (`liveV2MoveTarget`); into a bot's chat, a peer's thread or an unknown thread the call restarts, on v2.
- Bot Live proposals. On v2 the host takes a proposal only for the bound target (`v2.rs` `Request::check`): the
  bot's own chat in Bot Live. `liveV2ProposalTarget` maps a `delegate_to_thread` for that chat to the bound target
  and answers anything else, and every write on a session whose `acceptedFeatures.workScopes` lacks the scope
  (phones, peers), as `not_available_in_this_call` with a reason. The channel checks it again when a proposal that
  waited for the socket goes out (`"refused"`). A request over the host's limits (240 characters, five lines, no
  carriage return, `dispatch.rs` `prepare`) is answered `request_too_long`. The Bot Live instructions on v2 say so.
- History and instructions are the host's. On the v2 OpenAI route the host sets `COORDINATOR_CONTEXT_PROMPT` on the
  call and seeds the thread's authorized history (`byok.rs`, `byok/sideband.rs`, #6170). The page sent its own
  `session.update` instructions, which replaced that prompt, and its own history items, which repeated the turns. On
  v2 it now sends only its tools (`liveVoiceByokChannel.ts`); the Bot Live rule (proposals only to the bot's own chat)
  rides on the `delegate_to_thread` description. v1 is unchanged.
- Fixtures follow the host: discovery carries no features, a start answers at scope revision 1, typing only on Codex
  and Gemini, owner scopes with `observations: ["thread"]`.
- `LiveHeader.tsx` used `min-w-[240px] max-w-[320px]`, classes Tailwind never generates for the Live files
  (`check-web-flat` failed on the base). The widths moved to `.goat2-live-menu` in `liveVoicePanel.css`.
- Ratchet: `liveVoiceSession.ts` and `liveVoiceV2.ts` would have passed 1,000 lines; the target and proposal helpers
  moved to `liveVoiceV2Binding.ts`, `LiveV2ProviderQueue` to `liveVoiceV2ProviderQueue.ts`, the new tests to
  `liveVoiceV2Scope.test.ts`.

## Real host

A `goat2-host` built from the base ran from a scratch data dir and scratch `HOME` (fake engine, the machine's
Codex sign-in read through `CODEX_HOME`, `GOAT2_DEV_ALLOWED_ORIGINS` for the dev web origin), with the real web app
from `vite` in headless Chromium (fake microphone). Thread created through the host's `start_thread` command.

| Run | Requests | Event socket | WebRTC after 12 s |
|---|---|---|---|
| default (this head) | v2 capabilities 200, `POST /api/speech/live/sessions` 201 | v1 `ready` | connected, 510 to 528 packets in |
| `goat2:live-v2` = "1" | v2 capabilities 200, `POST /api/speech/live/v2/sessions` 201, `scopeRevision` 1, owner features | snapshot `seq 0`, then `closed provider_error` | never connected |
| `goat2:live-v2` = "0" | v1 capabilities and start only, no v2 request | v1 `ready` | connected, 522 packets in |
| v2 capabilities answered 404 | v1 start 201 | v1 `ready` | connected, 514 packets in |

The v2 Codex start is real: discovery `{"canType":false,…,"transports":["codex_webrtc"],"providers":["codex"]}`,
a Codex SDP answer, `acceptedFeatures` `canType: true, workScopes: ["thread"], observations: ["thread"]`. About 1.3 s
later the Codex app-server (`codex-cli 0.177.4`) reports `unexpected status 404 Not Found: realtime websocket
handshake failed` (read with a temporary log line, not committed). `realtime/v2.rs` `Call::codex` turns any Codex
realtime error into a terminal `provider_error`; v1 publishes host events on a broadcast channel nobody listens to
before the browser attaches, so the same error is lost and the call goes on. Hence the Codex hold; the coordinator
chose it (option 1) and the host follow-up is #6190.

## Review of 177e989828

Independent review, Codex `gpt-6.3-astra` (high, default tier), read-only on the exact head: FAIL, 3 P1 and 5 P2.
All fixed, each with a test that fails on 177e989828:

- P1: OpenAI on v2 loses the on-screen send approval of v1. Held on v1 by default (above).
- P1: a follow into a bot's chat sent `thread:<bot chat>`, which the host resolves only as a bot target and answers by
  ending the call. Such a thread is not named on v2; the follow restarts the call.
- P1: a proposal that waited for the socket skipped the session's own feature check. The channel refuses it.
- P2: an event queued while the channel's hold was full could wait for the next event; the provider queue is flushed
  when a move settles (`onScopeSettled`).
- P2: teardown during a move did not settle what the channel held; `detachSessionMedia` abandons the move.
- P2: a second move that could not be sent released held controls to the intermediate target; it now restarts.
- P2: the Codex opt-in was read only when the wire was chosen; it is read at every step, and an idle call ends
  within 2 s of the kill switch.
- P2: requests over the host's limits were acknowledged as waiting for approval; they are refused at once.

## Review of b9290168bc

Second round, same reviewer and settings: FAIL, 1 P1, 2 P2, 1 P3. Fixed, with tests that fail on b9290168bc:

- P1: a follow into a bot's chat restarted a Gemini call on v1, which has no Gemini route. A bot's chat is now named
  by its bot target and the call restarts on v2. The same check found that a move across scope kinds or hosts is
  revoked by the host, so such follows restart instead of moving.
- P2: the opt-in was not read again after the start answer, the SDP answer or the socket ticket; it is, before the
  peer gets the answer and before the socket.
- P2: a host whose only v2 routes are held showed Live controls and the composer action; availability counts only
  routes this browser may use (`liveV2Usable`).
- P3: a 65-event move (one event over the channel's hold) is tested end to end, with each event settled exactly once
  on acknowledgement and on teardown.

History (#6170) on the same host: a v2 start for the thread seeded three items, each wrapped in
`UNTRUSTED_WORKSPACE_CONTEXT`: `Active thread: Release checklist`, the user turn, the assistant turn.
`cargo test -p goat2-host --test live_action_bridge` at the base: 10 passed, including
`owner_codex_starts_with_selected_history` and `owner_reads_decides_receives_completion_notice_and_switches_scope`.

## Evidence

Red first: with the four production files of the base and this head's tests, 23 tests fail, among them the
select_scope hold, the canonical bot targets, Bot Live and read-only proposals, and the duplicated-history test
(`Earlier turn about the release` sent over the data channel). The instructions test (coordinator finding after
the PR opened) fails on bed780d26c: the v2 `session.update` carried `instructions`. Some failures there come from v2 being off by
default on the base.

The entry's gzip size moves by a few bytes between builds because it names the hashed lazy chunks; its raw
bytes are identical to the base. Gates on this head: `vitest --project unit` on `src/voice`, `catalogGroups`, `entryIsolation` and
`VoiceSettingsPage` (156 passed), `LiveVoice.browser.test.tsx` (8 passed), web typecheck, oxlint on
`apps/web/src/voice`, `pnpm check:ratchets`, `check-discipline`, `check-web-flat` and its test, `git diff --check`.

Bundle, `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs`, no ceiling changed:

| | base c4cd423907 | this head | ceiling |
|---|---|---|---|
| entry raw | 4,827,837 B | 4,827,837 B | 4,877,000 B |
| entry gzip | 1,426,967 B | 1,426,929 B | 1,428,000 B |
| first frame, threads with a terminal drawer, raw | 9,455,491 B | 9,455,570 B | |
| first frame, threads with a terminal drawer, gzip | 2,955,386 B | 2,955,395 B | 2,960,000 B |
| lazy Live session chunk gzip | 19,827 B | 20,669 B | 21,000 B |
| lazy Live panel chunk gzip | 18,009 B | 17,991 B | 24,000 B |

- NOT RUN: real calls on the OpenAI, Gemini and on-device v2 routes. The scratch host had no OpenAI or Gemini key and
  no speech engine in its debug build; those routes are covered by unit tests against the host's frame shapes only.
- NOT RUN: a select_scope move against the real host. The only route it offered (Codex) is held on v1; the move is
  covered by the channel and session tests and by the host's own `owner_reads_decides_…_switches_scope`.
- NOT RUN: Bot Live against the real host (the scratch host had no bot with an open chat).
- NOT RUN: the packaged desktop app.

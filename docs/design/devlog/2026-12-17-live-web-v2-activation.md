# Live v2 on web: on by default, Codex held on v1 (PR 4.5)

## Scope

Base `c4cd423907fc5979bfb01af3fe264875222c1eaf` (`origin/goat2` with PR 1 to 5, 3.5 #6167 and 3.6 #6170). Closes
the list in [2026-12-17-live-web.md](./2026-12-17-live-web.md), "Before the v2 switch flips", and turns the v2 wire
on for web. Every change is in `apps/web/src/voice/`; no crate, mobile or shared package file changed.

## What changed

- Default on, with a kill switch. `isLiveV2Enabled` (`apps/web/src/voice/liveVoicePreferences.ts`) is true unless
  `localStorage["goat2:live-v2"]` is `"0"`; `"0"` turns v2 off at once, a running call included, as before. A host
  without `GET /api/speech/live/v2/capabilities` (404, refusal, malformed body) stays on v1.
- Codex stays on v1. `pickLiveV2Transport` returns null for the Codex route unless the switch is `"1"`
  (`isLiveV2CodexEnabled`), so "auto" runs Codex on v1 and never trades it for another provider. Reason under
  "Real host". OpenAI, Gemini and on-device use v2 when the host offers them.
- Scope changes wait for the host. `LiveV2Channel.selectScope` (`apps/web/src/voice/liveVoiceV2.ts`) sends
  `select_scope` and holds every later control (bounded, 64) until a frame with a higher `scopeRevision` arrives
  (the host's snapshot from `events.rs` `change_scope`). Held controls then go out in order, stamped with the new
  revision; approvals, job cancels and tool proposals of the old target are dropped and reported undelivered. A
  second move during the first is sent after the first is acknowledged (the host refuses two at once). An error at
  the old revision during a move, or no answer within 12 s (the host's resolve bound is 10 s), abandons the move and
  starts a new session on the target the screen names (`liveVoiceV2Binding.ts`, `createLiveV2ScopeSwitchWatch`).
- Canonical targets. `liveV2TargetRef` emits `thread:<id>`, `bot:<id>` for the bot's default chat and
  `bot:<id>:thread:<id>` for a chat tab, as `crates/goat2-host-mcp-dispatch/src/live_actions/scope.rs` resolves them.
  A machine-scoped chat id cannot be named on this host's wire and stays on v1 (before, a remote bot's call named
  the local `bot:<id>`).
- Bot Live proposals. On v2 the host takes a proposal only for the bound target (`v2.rs` `Request::check`): the
  bot's own chat in Bot Live. `liveV2ProposalTarget` maps a `delegate_to_thread` for that chat to the bound target
  and answers anything else, and every write on a session whose `acceptedFeatures.workScopes` lacks the scope
  (phones, peers), as `not_available_in_this_call` with a reason. The Bot Live instructions on v2 say so.
- History once. On the v2 OpenAI route the host seeds the thread's sanitized history itself (`byok.rs` sideband,
  `v2/startup.rs`); the page sent its own turns again over the data channel. It now sends only its workspace header.
- Fixtures follow the host: discovery carries no features, a start answers at scope revision 1, typing only on Codex
  and Gemini, owner scopes with `observations: ["thread"]`.
- `LiveHeader.tsx` used `min-w-[240px] max-w-[320px]`, classes Tailwind never generates for the Live files
  (`check-web-flat` failed on the base). The widths moved to `.goat2-live-menu` in `liveVoicePanel.css`.
- Ratchet: `liveVoiceSession.ts` would have passed 1,000 lines; the target and proposal helpers moved to
  `liveVoiceV2Binding.ts` and the new tests to `liveVoiceV2Scope.test.ts`.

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

History (#6170) on the same host: a v2 start for the thread seeded three items, each wrapped in
`UNTRUSTED_WORKSPACE_CONTEXT`: `Active thread: Release checklist`, the user turn, the assistant turn.
`cargo test -p goat2-host --test live_action_bridge` at the base: 10 passed, including
`owner_codex_starts_with_selected_history` and `owner_reads_decides_receives_completion_notice_and_switches_scope`.

## Evidence

Red first: with the four production files of the base and this head's tests, 23 tests fail, among them the
select_scope hold, the canonical bot targets, Bot Live and read-only proposals, and the duplicated-history test
(`Earlier turn about the release` sent over the data channel). Some failures there come from v2 being off by
default on the base.

Gates on this head: `vitest --project unit` on `src/voice`, `catalogGroups`, `entryIsolation` and
`VoiceSettingsPage` (143 passed), `LiveVoice.browser.test.tsx` (8 passed), web typecheck, oxlint on
`apps/web/src/voice`, `pnpm check:ratchets`, `check-discipline`, `check-web-flat` and its test, `git diff --check`.

Bundle, `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs`, no ceiling changed:

| | base c4cd423907 | this head | ceiling |
|---|---|---|---|
| entry raw | 4,827,837 B | 4,827,837 B | 4,877,000 B |
| entry gzip | 1,426,967 B | 1,426,956 B | 1,428,000 B |
| first frame, threads with a terminal drawer, gzip | 2,955,386 B | 2,955,341 B | 2,960,000 B |
| lazy Live session chunk gzip | 19,827 B | 20,181 B | 21,000 B |
| lazy Live panel chunk gzip | 18,009 B | 17,990 B | 24,000 B |

- NOT RUN: real calls on the OpenAI, Gemini and on-device v2 routes. The scratch host had no OpenAI or Gemini key and
  no speech engine in its debug build; those routes are covered by unit tests against the host's frame shapes only.
- NOT RUN: a select_scope move against the real host. The only route it offered (Codex) is held on v1; the move is
  covered by the channel and session tests and by the host's own `owner_reads_decides_…_switches_scope`.
- NOT RUN: Bot Live against the real host (the scratch host had no bot with an open chat).
- NOT RUN: the packaged desktop app.

# 2026-12-12 Mobile notifications: no spam, rich alerts, direct taps

Branch `fix/mobile-bot-chat-alerts-attach-menu` from `origin/goat2` `d290e75ae4`. Morning QA fixes #8 to #11
(owner screenshots of a bot reply banner over the open bot chat, the composer + menu order, a bare "Bot replied"
banner, and a coordinator thread whose lanes, PR watches and reports kept ringing the phone).

## Decisions

- **In the app, no OS alert at all** (owner rule): the foreground handler
  (`apps/mobile/src/features/agent-awareness/foregroundNotificationBehavior.ts`) hides every alert while the app is
  active, and the phone's own socket and GOAT Bot attention alerts (`goatBotLocalAlerts.ts`) are never posted then.
  The older "same thread on screen" and "Inbox open" rules are subsumed and removed. Presence still reports the
  thread or bot chat in front (`botChatOnScreen.ts`, `mobilePresence.ts`) so the computer skips those pushes.
- **Host rings only for work a person asked for** (`crates/goat2-host-ports/src/push/ring.rs`, `wake.rs`): a
  finished or failed turn rings for a top-level `user` thread (no `parent`, no `launchedBy`, no `botWorkKind`)
  whose run held a person's input (`InputSource::is_human`, from `input.accepted` then `run.started.inputIds` or
  a steer's `input.delivered`). Schedules, PR watches, remote reports, agent messages (all `System`), child
  reports and runs the host did not see start end quietly. A bot's result rings for a person's message or a child
  report on delegated work, never for its own system wakes; a runless host notice keeps ringing. Asks
  (`needs_you`, never usage limits) ring as before. Burst coalescing stays the doorbell's existing per-thread
  settle/dismiss and the phone's fatigue policy.
- **Preview only on the encrypted socket**: `HostFrame::PhoneAlert.preview` (optional, at most 160 characters,
  first plain line of the answer, failure reason or ask summary, read from the first 512 bytes only,
  `push/preview.rs`). The push relay body is built without the event, so doorbells stay content-free
  (`doorbell_tests.rs` `the_preview_reaches_the_phone_socket_and_never_the_push_relay`).
- **Mobile alert text**: heading `<thread or bot> · <short status>` (thread name capped at 36 characters), body the
  computer's preview, else the thread's cached `latestAnswerExcerpt` (never for an ask), read with one keyed
  `quietThreadShellAtom` lookup.
- **Taps open the conversation**: a doorbell with a paired machine and thread opens that thread, needs_you
  included; a reply from the GOAT Bot conversation the bot chat shows opens `/bot`; other bots' conversations open
  as their thread. A warm tap routes without waiting on the catalog subscription.
- **Composer + menu on iOS** lists Photo Library first and Media Studio last (UIKit reverses an upward menu).

## Verification

- RED first: the six `push::ring` tests against the parent `ring.rs` failed 5 of 6 (the quiet-thread guard passes
  on both); with the change `cargo test -p goat2-host-ports --lib push::` 38 passed.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`, then `--test generated --test roundtrip
  --test phone_alert_frame`: all passed.
- `pnpm --filter @goat/mobile typecheck` exit 0; mobile `src/features/agent-awareness/`, `src/features/goat-bot/`,
  `reactCompilerCoverage` and `colorClassCoverage`: 166 files, 3307 tests passed.

## Review (Codex gpt-6.1-terra, high) on 59a7cedd13: FAIL 3 P1, fixed or answered

- P1 declined steer: `wake.rs` now joins a steer to a run only on `outcome: accepted`; a declined or unanswered
  steer stays pending for the run that takes it, a refused one is dropped (`ring_tests.rs`
  `a_declined_steer_waits_for_the_run_that_takes_it`).
- P1 restart: first answered with a bounded log recall; round 2 (FAIL 1 P1) showed a queue behind more than 2,048
  lines still lost its person. Final fix: the actor names each input's source from the durable queue
  (`QueuedInput.source`) right before it writes `run.started` (`begin_run.rs`, `started.rs` fail-before-send) or
  `input.steering` (`steer.rs`), through `Doorbell::note_inputs` (called from `classify_background_wake_batch` and `steer_now`); no log reads. Tests:
  `ring_tests.rs` `a_queued_message_the_durable_queue_names_keeps_its_person`, host-core `bot/routing.rs`
  `a_queued_message_from_before_a_restart_rings_only_when_a_person_wrote_it` (fails with the wake tracking stubbed out, passes wired). This also covers round 2's P2 (a steer evicted from the tracker).
- P1 preview on the push path: answered as a limitation. A phone registered at the relay shows the relay's
  content-free push in the background (the owner's privacy rule); the computer publishes the socket alert before it
  sends the push, so a local replacement would lose the race and double the banner. Enriching pushes needs a native
  notification service extension that reads the alert over the encrypted socket: follow-up, not this PR.
- P2 fixed: a cold tap waits for preferences as well as the catalog (bot chat route); bot chat presence uses the
  screen's own "on screen" test (foreground, not covered by a file or the Home sheet); tracker eviction drops the
  oldest entry instead of clearing all.


# 2026-12-16 Bot, Auto Hub, channels and scheduler regression audit

Base `origin/goat2` de5ec10b87c (#6111). Branch `goat2_bot-guard-cancelled-input`. Scope: landings #6039-#6111
before the release after 20261215.1, with Bot Home and routines, Auto Hub archive/transfer and mixed-version
fleets, channels (Slack, Discord, Telegram) and memory. Method: one live log reproduction, three read-only
audit passes (Bot/scheduler, Auto Hub, channels+memory), then a source check of every candidate by the lead
before it counted as verified. Each fix has a test that failed on de5ec10b87c and passes on the branch.

## Verified and fixed

| # | Sev | Finding | Where (de5ec10b87c) | Fix | Test (RED on base, GREEN on branch) |
|---|---|---|---|---|---|
| 1 | P1 | A queued message to a bot that the person cancelled still got the 20 s host line "I'll start on it as soon as I finish the one before it". Live in 20261215.1: seq 6517 accepted, 6519 `input.changed cancelled`, 6520 fallback line. The guard never heard of the cancel, and the same applied to the 55 s line. | `crates/goat2-host-bot/src/bot/guards.rs:516-546` (watch), `:639-665` (check), `:599-627` (commit); cancel writers `crates/goat2-host-core/src/core/actor/steer.rs:439-461`, `resolve.rs:641,878`, `begin_run.rs:841` | The publish hook notes cancelled inputs of bot threads in their own set (never under the guards lock). `commit` checks it under the guards lock and ends the guard with no line. A `Seen::Cancelled` message clears the entry at once. | `goat2-host/tests/bot_runtime.rs` `a_cancelled_queued_message_gets_no_host_line` (RED printed the exact live line) |
| 2 | P1 | A bot that set `bot.wait_until` and said it would report later was told to start real work, then the person got "no background task or watcher is currently running". | `crates/goat2-host-bot/src/bot/guards/promise_and_reports.rs:81` (`active_waits: 0`) | Count the bot's active waits. | `a_promise_backed_by_an_active_wait_is_not_nudged` |
| 3 | P1 | Cancelling a queued scheduled firing (from the queue, or by `schedule.delete`) told the person "Scheduled task ... failed: scheduled input was cancelled" and, for automatic firings, armed the failure backoff, which fired it again about 2 min later. | `crates/goat2-host-scheduler/src/runner/watch.rs:109-123,312-378` | A cancelled firing settles silently and gets no backoff. Restart recovery uses the same outcome. | `cadence_tests.rs` (scheduler worker) |
| 4 | P1 | Team routine step output read the newest assistant message in the bot's last 64 log lines without checking the run, so a step that wrote no text handed an older, unrelated answer to the next step. | `crates/goat2-host-scheduler/src/team_routines.rs:864-883` | Only the step run's top-level messages count. | `part8_autonomy_tests.rs` |
| 5 | P1 | After step A succeeded and step B failed, automatic backoff ran the whole routine again, repeating A's report. | `crates/goat2-host-scheduler/src/runner/dispatch.rs:443-462` | No automatic backoff after a partial success. | `cadence_tests.rs` |
| 6 | P1 | A timed-out team step left in a busy bot's queue ran after its schedule was deleted. It was registered as `team-routine:<id>`, and the purge never matched team step request ids. | `team_routines.rs:693-720`, `runner.rs:92-105`, `steer.rs:478-488` | Register steps under the owning task id and purge team step inputs too. | `cadence_tests.rs` |
| 7 | P0 | Mixed-version fleets. The owner on a build with #6098 exports a `boards` field. A 20261215.1 learner refuses it (`deny_unknown_fields`). The sealed copy is re-sent to the same learner forever, and every later bot write in a two-machine fleet is refused with "Hub copy awaiting acknowledgment". | `auto_hub/archive.rs:35-46`, `transfer/replication.rs:327-344,747-775,112-118`, `transfer.rs:253-260`; old reader at tag `goat2-v0.1.0-nightly.20261215.1` `auto_hub/archive.rs:34-41` | A snapshot that carries boards only goes to receivers whose Fleet Hub handshake has `board/1`. With none, the existing sole-owner unprotected revision applies. Boards are never dropped and no Clean receipt is made up. `tick` no longer re-reserves when every reachable peer already holds a clean copy, except when it recovers a revision left dirty under an old fence. | `auto_hub/tests.rs`, `pool_tests.rs` (Auto Hub worker) |
| 8 | P1 | A file over 32 MiB (allowed up to 50 MiB) sent to a Hub bot made every later Hub export fail, so later unrelated bot sends returned `unknown_outcome`. | `crates/goat2-contracts/src/limits.rs:282` vs `auto_hub/archive.rs:29`, `archive/history.rs:202-244`, `core/actor/bot_write.rs:175-187` | Refuse such files on Hub bot threads before `input.accepted` (`payload_too_large`). | `auto_hub/tests.rs` |
| 9 | P1 | A Telegram photo in a Hub-routed conversation was refused by the Hub, and the poller retried the same offset forever, blocking every later message on that connection. | `auto_hub/connectors.rs:453-474`, `goat2-host-channels/src/telegram/bot_api.rs:554-569`, `unified_runtime.rs:1376-1386` | Hub routes get the caption plus a fixed "attachment unavailable" notice. Telegram download URLs carry the bot token and never go to the Hub. Local routes keep the files. | `goat2-host-channels/src/hub_ingress_tests.rs` |
| 10 | P1 | An ordinary Discord gateway message whose Hub admission failed was dropped silently, because the gateway had already advanced its resume point. | `discord/gateway.rs:674-701`, `unified_runtime.rs:817-866,1141-1168` | Queue a fenced reply to the original message: "GOAT couldn't confirm delivery. If you don't get a reply, please try again." | `hub_ingress_tests.rs` |

Severity: #7 locks bot writes for every two-machine fleet during a staggered upgrade once a board exists. The others
send a person a wrong message, lose or duplicate work, or block a channel, each with no workaround in the app.

## Checked and not fixed here

| Candidate | Why |
|---|---|
| A bot routine with `FailedRunsOnly` still shows the bot's successful answer in its chat (`goat2-host-bot/src/bot/mod.rs:640-655`, `guards.rs` run_finished, `scheduler/runner/watch.rs:299-316`) | Real, but the guard sent scheduled bot answers before #6108 too, so this is not a regression of the window. The fix needs the schedule's policy routed into the guard right after #6108 changed that path. P2, follow-up. |
| Auto Hub: a failed solo adoption keeps local bot admission frozen (`auto_hub/formation.rs:393-410`) | Needs a solo machine with a missing historical blob joining a newer Fleet. The chain was not traced end to end. Unverified, follow-up. |
| Auto Hub: a receiver block corrupted on disk after the cursor completed is never re-sent (`transfer/store.rs:100-120`) | Needs disk corruption. P2. |
| Telegram: replacing a BYOB bot keeps the old polling offset (`telegram/manager.rs:338-346`, `config_store.rs:266-274`) | Real for a token swap on an existing connection. A rare edit, and a new connection works. P2. |
| Memory: an extraction holding a stale shard snapshot can write back a fact that forget removed meanwhile (`goat2-host-memory/src/memory/extract/shard.rs:220,281`, `service/store_ops.rs:158-162`) | Real race with a narrow window (forget during one extraction append). P2. Serializing shard writes with forget is the follow-up. |
| Morning briefing published after it was switched off during a blocked harvest (`proactive/engine.rs:470-502`) | Narrow window. P2. |
| Unmapped Slack channel poisoning the archive | Fixed on base: `auto_hub/archive/channels.rs:157-171` returns None and `archive.rs:232-240` skips it, covered by `archive/tests.rs:623-672`. |
| 225 ms relayed Raft timeout | Fixed on base: cold start picks relay timing (`goat2-host-mesh/src/control_plane/handle/config.rs:175-187`). |
| Scheduled Bot duplicate reply | Fixed by #6108. |

## Verification

- RED to GREEN per fix as listed. Lead-run: #1 and #2 (`cargo test -p goat2-host --test bot_runtime <name>`). The workers ran the rest in their own worktrees, and the lead re-ran the crate suites on the combined branch (see the PR).
- `cargo test -p goat2-host --test bot_runtime` on a loaded Mac (load 23-34 on 18 cores, three worker builds running): five existing timer tests fail intermittently (`wait_lines_follow_the_language_the_person_wrote_in`, `a_message_during_a_bot_turn_is_steered_in_when_the_engine_can`, `a_working_session_without_its_line_gets_the_20s_progress_line_only`, `an_ack_in_the_start_window_is_the_messages_receipt`, `each_message_keeps_its_own_receipt_timer`). They fail the same way with the three base bot files restored (5, 2, then 0 failures in three runs), so the cause is load, not this branch.
- NOT RUN: packaged-app or cross-machine end-to-end with a real 20261215.1 binary (the Auto Hub tests model the old strict reader on the real OpenRaft fixture), live Slack/Discord/Telegram, CI (freeze: no `ci:*` labels), load proofs (never on this machine).

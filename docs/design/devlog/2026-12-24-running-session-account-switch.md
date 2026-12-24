# Threads move to the new account (issue #7245)

Branch `fix/7245-running-session-switch`, based on `goat2` at `a372950d35`. Work class C4 (settings contract, account
edits, thread runs). Status: built, reviewed and tested. The plan was audited (7 P1, 7 P2) and changed below.

## Problem

`runningSessionSwitchPolicy` is stored and no code reads it. When an account reaches its limit, each thread stops with
`needs_you: usage_limit` and a person has to change every thread by hand, also while another account is ready.
`automaticAccountSwitching` only covers work that names no account.

## Decisions

1. **Unset means `restart`.** `HostSettings::effective_running_session_switch_policy()` decides for the host and the CLI,
   `effectiveRunningSessionSwitchPolicy` in `@goat2/client` for the web. The stored field stays optional, so a saved
   `ask` or `keep` is never rewritten and the default adds no bytes to the settings feed.
2. **Two triggers.** A person changes a driver's default account (`patch_provider_accounts` or `update_settings`), or a
   thread stops at a limit while `automaticAccountSwitching` is on. A default that moves because of a sign-out or a
   removed account moves no thread: threads on a third account would be interrupted for nothing.
3. **Which threads a default change moves.** Same provider, another account, not archived, and either running, queued or
   stopped at a usage limit. Idle threads stay. A thread that waits for a person's answer moves once it is answered.
4. **A limited thread** goes to the new account with its request still open, then its messages are sent again and the
   request closes. If the host stops in between, the open request names a run of another account than the thread's, so the
   next start finishes the job. Nothing else has to be stored.
5. **One step of the actor** (`Msg::MoveAccount`) moves a thread. It checks everything that could refuse the switch, stores
   a "continue" message first in the queue, stops the turn, switches and starts. The plan sent two messages, and a turn
   ending between them would have continued on the old account (audit P1-1, P1-2).
6. **The stop of a move belongs to the host.** Wait-mode children keep running, and neither the parent nor a launcher is
   told that the thread ended, because it goes on. The actor holds that report. It is told after all when the thread does
   not go on: the message is cancelled, the thread is stopped or signed out, or no account takes over (audit P1-4, P1-5).
   Everyone who waits for a run asks one rule first (`goat2-host-ports/src/core/run_follow.rs`, on
   `Providers::{failover_decided, carried_on, limit_passes}`): thread waits, reply waits, the wakes of a launcher and
   scheduled tasks follow the work into its next run, for a stopped turn and for one that reached a limit (audit P1-7,
   review round 1). The mark that a thread is failing over is set before the run end is in the log, every way out of a
   move ends it, and a mark older than 120 seconds no longer counts, so no waiter can hang on it (review round 2).
   An active goal ends with the old session, so its text goes into the "continue" message (audit P1-6).
   Messages that wait in the queue start only once it is decided, and after the work that goes on.
7. **Bot chats are never interrupted.** Their existing deferred switch applies when the turn ends.
8. **Automatic failover** picks an account that is signed in, on, not paused, open for the model and not used up.
   `excludeApiKeysFromAutoSwitch` leaves out every API key account here, also a chosen default. `codexAllowExtraCredits`
   decides through the account health, as for new work. A second entry of the same sign-in is no way out either.
9. **No ping-pong.** The tried accounts come from the thread's log: each account on which a usage limit opened since the
   last completed run or the last message of a person. One is tried again only after its stated reset, at least five
   minutes after the limit. This survives a restart.
10. **Old stops stay.** Automatic failover covers limits of the last 24 hours. After an update, threads left for weeks do
    not all start again. Changing the default account does move them, because a person asked for it.
11. **`ask`.** The answer to the default change carries `affectedThreads`. The client asks once and sends
    `move_threads`, a new `ProviderAccountEdit`. The limit bar uses the same edit for this thread or all limited ones.
12. **`keep`** does nothing.
13. **Agents keep their limits.** `thread.set_model` stays scoped to an agent's own children. `move_threads` has no MCP
    path. `provider.use` changes a default, which moves threads as the owner asked for MCP too, and it needs its approval.
14. **No capability flag for `move_threads`.** A client sends it after a host answered with `affectedThreads`, which only a
    host that knows the edit does, and an older host in between drops the field. The limit bar offers it for this machine's
    threads only. From another machine it needs `ControlThreads`.
15. **A log that comes back** (#7241, merged on 2026-12-24). A failed log write used to stop a thread until the host
    restarted, and now the thread recovers in the same process. Two rules follow. A move cut off by such a failure stays
    wanted: the actor reports it as not done, and the runner waits for a thread it cannot read. A parent that comes back
    asks what its quiet children did, and a child that is failing over has no result yet, so it is left out.

## Files

- Contracts: `account_settings.rs`, `settings.rs`, generated bindings, `packages/contracts`, `packages/goat2-client/src/settings.ts`.
- Selection: `goat2-host-engines/src/providers/account_moves.rs` (which threads, which account, tried accounts) and `account_edit.rs`.
- Orchestration: `goat2-host-control-runtime/src/control/account_moves.rs`, started from `goat2-host/src/server.rs`.
- `goat2-host-core`: `actor/account_move.rs`, `switch.rs`, `finish.rs`, `completion_gate.rs` and the settings
  command. Paid for by shorter `NewInput` literals and by moving pure rules to `goat2-host-ports`: 4 lines fewer than `goat2` after the merge.
- Web: `accountView.ts`, `providerOrder.ts`, `RateLimitRecoveryBar.tsx`, the question for `ask` in the confirm dialog, nine locales.
- CLI and MCP: `provider use` and `provider.use` say how many threads are affected. `--move-threads` is the CLI's answer to `ask`.
- Mobile: `phone_policy.rs` keeps `patch_provider_accounts` on the computer, so a phone has no default-account control and no
  text for this setting. Nothing to change unless the audit finds a reader.

## Tests

The first 16 tests of `account_moves.rs` were seen failing before the runner was on. The later ones came with the fixes of
the two review rounds, and most of those were not run against the old code.

1. Default change with nothing saved: a running thread continues and a limited one resumes on the new account.
2. `ask`: nothing moves, the answer counts the threads, `move_threads` moves them. `keep`: nothing moves, no count.
3. Archived threads, idle threads and threads of another driver stay.
4. Failover: the next ready account takes over. Not with switching off, `ask` or `keep`.
5. All accounts limited: each is tried once and the thread stays stopped. Also after a restart.
6. Only an API key account left: no failover. Paused, signed-out and duplicate accounts are passed over.
7. A moved child does not report an interruption to its parent, and its own children keep running.
8. A restart between the switch and the retry still resumes the thread.
9. A thread that waits for an answer moves after the answer.
10. A limit older than 24 hours stays stopped: no test yet, the rule is only read in `fail_over`.
11. Web: the unset default, the question, the limit bar, a refused move.
12. A saved `ask` or `keep` survives reading and an unrelated settings change.
13. A move cut off by a failed log write is finished once the log is back.
14. A recovered parent hears nothing of a child that is failing over, and hears its end once.

## Known limits

- A bot's limited message is not sent again when another message is already queued, or when the host stops between the
  switch and the retry. It stays in the history. The switch of a bot chat closes the limit before the retry.
- A thread that is only queued loses its active goal when it moves. Its queued message goes along.
- GOAT's own snooze is not known after a restart, so a snoozed limited thread can go on at the next start.
- `set_default` from another machine needs `ManageSettings` only, although it moves threads with the policy `restart`.
- Live voice action cards read the log on their own and still say that the turn failed at a limit.

## Verification Proofs

- Red first: with the runner off, `cargo test -p goat2-host --test account_moves` gave 3 passed, 13 failed. The 3 are the
  cases where nothing may move.
- On the merge with `goat2` at `7d4c0c8129` (`4ac0b13296`): the tests of the 14 affected crates gave 8,348 passed
  and 14 failed. 13 of the failures are the sandbox suites, which refuse the world-writable cargo folder in `PATH` on this
  machine. Their three binaries pass with `PATH=/usr/bin:/bin` (6, 5 and 6 tests). The last one,
  `auto_hub_idle_passes_send_no_heartbeats`, failed beside a clippy run and passes 5 of 5 alone.
- On `a8ad12b01b`, after two small refactors in `goat2-host-core`: `cargo clippy --workspace --all-targets -- -D warnings` exit 0,
  `--test account_moves` 27 passed, `--test core_behaviour` 390 passed, the library tests of `goat2-host-core` and
  `goat2-host-mcp-dispatch` 1,452 passed, `check:ratchets` exit 0.
- Web on the merge: typecheck exit 0, 1,726 unit tests of the touched areas passed, `e2e/multi-account.spec.ts` 14 passed. The
  whole unit suite ran before the merge: 10 failures, of which 7 also fail on the base and 3 were timeouts that pass alone.
- `check:parity`, `check:i18n`, `check:frontend`, `check-layers.py` and `check-discipline.ts`: exit 0 on the merge.
- Code review (independent, `claude-opus-5-6`, high): round 1 found 2 P1, round 2 found 2 P1, the check of those fixes ended
  at APPROVE with no P0 or P1. Two of its P2 were fixed after it (the order of the queue after a move, a race in
  `limit_passes`), and no reviewer has read that last change.
- Web entry bundle: 4,642,581 B raw against 4,642,612 B on the base, 1,387,295 B gzip against 1,387,157 B.
- On the second merge with `goat2` at `2dabcb1fe3` (#7301 and #7306): `--test account_moves` 29 passed and
  `--test core_behaviour` 394 passed. The library tests of `goat2-host-core`, `goat2-host-control-runtime`,
  `goat2-host-engines` and `goat2-host-mcp-dispatch` gave 1,864 passed, 3 ignored. The contract tests for generated files,
  account settings and round trips passed, and so did the store tests for large payloads and thread recovery.
  `cargo clippy --all-targets -- -D warnings` on the 11 changed crates: exit 0.
- Web on that merge: typecheck exit 0, 860 tests around the confirm dialog, accounts and translations passed. The entry
  bundle check, `check:ratchets`, `check:parity`, `check:i18n`, `check:frontend`, `check-layers.py` and
  `check-discipline.ts` passed.
- Tests 13 and 14 failed on that merge before their fixes. No reviewer has read the merge or these fixes.
- NOT RUN: iOS xcodebuild/swift test on Linux. No mobile file changed.

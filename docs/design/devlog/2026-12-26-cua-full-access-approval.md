# Computer use in full access: no per-app approval card

## Goal
In a conversation whose effective mode is `full-access`, computer use never asks "Allow GOAT to use <app>?", also when
a bot, a schedule, a report or another machine started the run. Lower modes ask as before, and a child never gets more
than its parents have.

Owner directive, 2026-12-26: per-app computer use is always allowed in full access.

## Baseline & Audit Evidence
Baseline `1d7b55b4f6d808b4325ebc860021ba11d31ad7b9` (`goat2`), 2026-12-26. Work class C4 (permission boundary).

- Reported by the owner: a task a bot launched with `runtimeMode: full-access` put the card
  "Allow GOAT to use com.apple.finder?" on the phone. The lane could not read that thread's log, so which of the
  shapes below it had is inferred, not observed.
- Read in code: the mode is not lost. `thread_start.rs:449` and `thread_launch.rs:71` refuse a child above its caller,
  `peer_launch.rs:81` checks again on the receiving machine, and `peer_launch.rs:557` stores the effective mode.
- Read in code: the gate asks for more than the mode. `engine/approve_list.rs:77` calls `full_access_run`, which is
  `desk_log/provenance.rs:669`: every run up the launch chain must also lead back to something a person typed. These
  full-access runs therefore ask:
  1. a `task.create` from another machine. Its card is `Worker` + `DelegateTask` (`peer_launch.rs:570`, `:612`), which
     `provenance.rs:303-307` refuses on every run, also one the person typed;
  2. the first turn of a `thread.launch` from another machine;
  3. scheduled runs and runs started only by a report, a pull request watch or a background wait, and every child
     launched from such a run.
- `computer_use.request` and `computer_use.update` ask the same question (`extra_dispatch/computer_use.rs:87`, `:522`).
- The existing tests state this rule on purpose (#4917, #5986). The directive replaces it for the per-app card only.

## Decisions
- A new check, `is_full_access_app_run_with_views` (`desk_log/app_admission.rs`), answers only "may this run use
  this app without the card". It holds when
  1. the thread and every ancestor this machine holds are `full-access` now, not in Plan mode, not an outside channel's
     conversation (nor a fork of one, through any number of forks) and not an untrusted bot's;
  2. a launch from another machine, `thread.launch` or `task.create`, carries that machine's vouch (below). If the
     launcher's card is on this machine, it is walked as well;
  3. the log shows the run and every input it holds, and no outsider is behind it, through any number of sends,
     launches and reports on this machine: no outside channel, no untrusted bot, no thread below either, no outside MCP
     client, and no message from another machine without a vouch. When no record names a sending run any more (after a
     restart), the runs its thread had around the time the input was accepted are all checked. A retry is judged as the
     input it repeats, together with the run it goes on with. A message a person approved later asks, since its line
     is written long after the sending run;
  4. the person has not revoked the app in this thread since its last "Always allow".
  A run that passes the old check still passes, so a person's own run is as before, also after a revoke.
- Vouch: `launch_thread` and `send_thread` get an optional `insideOrigin`, sent only to a peer with the new capability
  `remote_dispatch.inside_origin/1` and accepted only from a peer that may control threads here. The sending machine sets
  it when the run that launches or sends passes the new check there. A launch's vouch is kept with the origin binding.
  A message's is kept in memory and counts only from the thread's own launcher, so after a restart such a message asks.
  Absent means false: older machines, and threads launched before this change, keep the card.
- The old check, `is_full_access_cua_run_with_views`, is unchanged and keeps its other users: foreground control, secret
  fill in the foreground, and the control gates of `full_access_person_run` (bot.write, terminal grants, vault, merge).
- Users of the new check: `CuaAppEngine::approved`, the apps part of `computer_use.request` and `computer_use.update`, and
  live preview and live control of an app that was admitted (otherwise the preview goes blank).
- Unchanged and still first: Plan mode, excluded apps, a Decline in this run, revokes, pause (`user_in_control`),
  emergency stop, lock screen, secure input, send and payment guards, macOS permission dialogs.
- Why no person is needed: a full-access run already has an unsandboxed shell without prompts, so the mode is the
  boundary.
- Card text, for the modes that still ask: the title shows a known app's name ("Finder") from a fixed list of exact
  bundle ids, and the description keeps the bundle id. Names an app reports about itself are not used, since an app
  could call itself "Finder". `computer_use_app` and the request ids keep the bundle id, so stored answers still match.
  The web card shows that name as its target, and the host's description in the interface language. A description that
  says more (an expiry, a single call) stays as the host wrote it.

## Plan audit
Independent, Claude Opus 5.6 at high, 2026-12-26: P0 0, P1 3. All three were accepted before the build.
1. The receiving machine cannot see that a remote launch came from an untrusted bot or a channel. Fixed by the vouch.
2. The desk's log view dropped remote sends, so the sender check could not see them. The view now keeps every input
   without its text, and an input it does not know refuses the run.
3. A revoke no longer held on unattended runs. Fixed by rule 4. The view's compaction keeps the revoke.

## Code review
Independent, Claude Opus 5.6 at high, on the first build, 2026-12-26: P0 0, P1 3, P2 2. All five were fixed.
1. Only the sending thread was checked, so an owner's thread could pass on what a channel had asked for. The check now
   walks the sending runs.
2. A channel conversation restored on another hub has a plain id, and an unvouched launch could send to a vouched one.
   Sending threads now need a known origin too.
3. One launch vouch covered every later message of that launcher. Each message now carries its own.
4. (P2) One revoked app brought back the cards of the others in one request. Each app is now decided alone.
5. (P2) Revoking an app that only full access had admitted wrote nothing. The revoke is now recorded.

Round 2, same reviewer, on the fixes: P0 0, P1 2, both cases where a bot's own work would ask again. A long chain of
tasks and reports ran into the walk's limit of 64 runs, so finished runs that passed are now remembered and the limit is
512. After a restart no record named a local sending run, so the logs now do.

Delta check, a second Claude Opus 5.6 at high, on those two: P0 0, P1 2. Retries and approved messages are accepted long
after they were sent, so time picked the wrong runs. Fixed as in rule 3. Its last pass: P0 0, P1 0. From its P2 list the
steers before a retry, the account move and the clock case were fixed as well. A record it had led to for approved
messages was taken out again, because the old check would have read it too.
A last pass over the final code: P0 0, P1 0.

## Phases
1. RED: tests for the shapes above, then the existing per-app expectations that the directive replaces.
2. Check, engine and MCP callers, live preview. Card text.
3. Negative tests: each lower mode, a lowered parent, Plan, channel and untrusted-bot senders, Decline, excluded app,
   foreground still asks on an unattended run.
4. Independent review, then fmt, Clippy, affected suites, ratchets, parity, discipline, layers.

## Verification
Observed on 2026-12-26, Linux, at the branch tip with `goat2` `15b46e72cf` merged in.

- RED: with the new check answering what the old one answers, 6 of the new tests fail (bot's tasks and launches, launches
  from another machine, wake-only runs, a revoked app, child and parent modes, other guards), and those for lower modes
  and outside senders pass.
- `cargo test --locked --lib`: goat2-host-core 772 passed, goat2-host-cua 1237 passed, goat2-host-peer 97 passed,
  goat2-host-mcp-dispatch 830 passed and 2 failed. The two are `screen::headless_browser_host_tests`
  (`disabled_browser_skill_refuses_tab_calls_and_leaves_other_surfaces_alone`,
  `headless_host_screen_run_routes_tabs_through_the_headless_browser`). They fail the same way on `1d7b55b4f6`.
- `cargo test --locked -p goat2-host`: `remote_dispatch_pen2` 151 passed (two hosts, a bot's `task.create`,
  `thread.launch` and `thread.send`), `bot_runtime` 127, `provider_account_edits` 8, `remote_computer_use` 5,
  `remote_thread_view` 99, `codex_import` passed.
- Clippy with `-D warnings` on the five crates and all targets, `cargo fmt --check`, ratchets (goat2-host-core 87,985 of
  88,000 lines), parity, i18n, regex-linear, discipline, layers: pass.
- Web: `src/dock`, `src/i18n`, `src/cua`, `src/requests` and `src/inbox` 404 passed, typecheck passes. The card was captured
  in Korean, light and dark, before and after.
- NOT RUN: a real Mac with the driver, or the owner's phone. The tests stop at the missing driver, after the approval.
- NOT RUN: the log of the reported thread was not readable from this lane, so its exact shape is not confirmed.
- NOT RUN: Windows, macOS, the full workspace suite, Playwright, native apps.

## Open
- The launching machine's mode is checked at launch. If the launcher is lowered later, this machine does not learn it.
- The check follows runs, not what a thread remembers. If an outsider wrote to a full-access thread earlier, a later
  run of that thread that the host itself starts (a schedule, a reminder) needs no card.
- An agent that edits a message waiting in a queue leaves it under its first sender, so an outsider's words can get in
  under a person's or an owner's name. This is older than this change and reaches the old check too. The edit should
  record who made it.
- A remembered clean run checks its own thread's trust again, not that of the threads behind it.
  It may also come from a log read a moment before the run took one more steer. The window is very small.
- A turn the engine started itself has no input, so a run that goes on with it after an account move asks.
- Two messages of one launcher sent at the same moment with the same key can leave the vouch on the wrong one.
- A card that is already open when a thread is raised to full access stays visible until it is answered (as before).
- The phone apps show the bundle id from `computerUseApp` on their own card. A
  notification takes its text from the title, so it shows the name.

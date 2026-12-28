# Aside ACP: messages into the running turn

## Goal
A message sent while Aside works goes into the running turn, over Remote Control and over the local CLI. Before, the
bridge refused a second `session/prompt`, so GOAT stopped the turn and started it again.

## What official Aside does (CLI 2.26.1224.1830, probed on the coordinator's Mac on 2026-12-28)
- `aside session steer --json <id> -- <text>` returns in about 0.3 s with `{"session":{…,"status":"running"},"outcome":"steered"}`.
- The `aside exec` that runs the turn stays attached, stops mid-sentence, prints the answer to the steer and exits 0.
- On an idle session the same command also answers `steered` with exit 0, and starts a run nobody follows.
- `aside session stop --json <id>` on an idle session exits 0 with `"outcome":"stopped"`.
- `steer`, `queue` and `delete` reject hosts other than this machine.
- The public documentation does not describe the Remote Control WebSocket. The steer frame follows the brief.

## Decisions
1. **One owner for the prompts of a turn** (`crates/goat2-aside-acp/src/steer.rs`, `TurnPrompts`). The engine ends its turn on
   the answer to its newest prompt. So when Aside takes a steer, the prompt before it is answered `end_turn` and the steer
   gets the turn's result, as with Antigravity.
2. **A refused steer gets an error while an earlier prompt is open.** The engine then drops only the steer and GOAT queues it. The
   engine settles each answer in a task of its own, and a refusal settled after the result would fail the turn, so the result
   goes out at least 50 ms after the last refusal.
3. **No queue of its own in the bridge.** A steer that was never sent when the turn ends goes back to GOAT with an error.
4. **CLI: the attached process has to print something after the confirmation.** Otherwise the run was over, and Aside may be working
   on the steer unattached. The session is stopped, and the message runs with `aside session resume` under the same prompt.
   A steer command never outlives the run it was meant for: it is killed before `aside session stop`. A run that took a steer
   ends with `aside session stop` too, also when the CLI failed, so nothing is left working.
5. **Remote Control: only Aside's own word ends a steered turn.** A steer interrupts a step, and that step may have an end of its own.
   After the first steer was taken, a `turnEnd` ends the turn once `sessions.get` reports neither `running` nor `suspended`. Three
   questions without an answer fail the turn and interrupt the session, which can take a minute when each one times out. The same
   question decides when the connection drops after such an end. A steer without an acknowledgement 5 s after the end is
   interrupted with `sessions.interrupt` and runs as the next prompt.
6. **`$/cancel_request`** takes back a steer that was not sent yet (`-32800`), under the same lock that sends it.
7. **`/proactive` during a turn** is a command. With a task, Remote Control applies the option and steers. The CLI refuses it,
   as options start with a new turn there.
8. **The turn lock is per session.** The account-wide lock kept two Aside threads from running at once, and blocked an Aside
   thread waiting for another it had started. A turn now stops only what its own session left behind, and the startup sweep skips
   every session whose lock is held. The lock uses `std::fs::File::lock`, so it also works on Windows.
9. **Remote `session/delete`** calls `sessions.archive` directly. Without a Remote Control client the CLI is still tried.

## Already right before this change
- Model ids with slashes (`opencodex/anthropic/claude-opus-5-6`) keep their provider, from Remote Control and from local files. The
  `openrouter/google/gemini-4-neon` case is now in the test.
- The stderr parser joined multiline arguments, a missing `[id]` and multiline output. One case was fixed: an empty output line
  whose mark lost its trailing space.

## Known limits
- Taking back a steer in the moment between sending it and Aside's confirmation is not answered, and the engine reports after 2 s
  that it does not know. ACP has no answer for "already sent" that keeps the turn open.
- The 50 ms distance in decision 2 is not a guarantee. A fix in the engine would be to end the turn as finished when the prompt
  before a refused steer already succeeded.
- A CLI steer whose whole answer is printed before `aside session steer` returns, or whose command does not return within 10 s, can
  reach Aside twice. In the probe the command returned after 0.3 s, long before the answer.
- Text the CLI still prints from before a steer counts as its effect. If the run had just ended, the steer's own run is then stopped,
  and GOAT shows the message as delivered without an answer.
- `cli::queue_session` has no caller in the bridge. The brief asks for it, and decision 3 keeps queueing in GOAT.

## Review
- Plan audit and two code review rounds by `anthropic/claude-opus-5-6` (high) in fresh subagents. Plan: 7 blockers, folded in before
  the code. Round 1: one P1 (the end of a second interrupted step ended the turn), fixed. Round 2: one P1 (a connection lost before
  the acknowledgement made the loop spin), fixed after the round with a test that hung before the fix. No third round was run.
- A review by `gemini-4-neon` was asked for and did not run: the provider refuses requests from subagents.

## Verification (Linux, 2026-12-29)
- `cargo test --locked -p goat2-aside-acp -p goat2-engine-acp`: 1482 passed, 0 failed, 2 ignored.
- `cargo clippy --locked --all-targets -p goat2-aside-acp -p goat2-engine-acp -- -D warnings`: exit 0.
- `cargo fmt --all -- --check`: exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `node scripts/check-ratchets.ts`: exit 0. The first push failed it in CI, as `server.rs` had grown past 1000 lines. Deleting a session
  moved to `session_delete.rs` for that, without a change in behaviour.
- `python3 scripts/check-layers.py --manifests`: 0 layer violations. `.dSYM` bundles in `target/debug/deps`: 0.
- `tests/steer.rs` 50 times, 8 at once, with a busy loop on every core: 50 of 50 passed.
- NOT RUN: the built bridge against a real Aside, over the CLI or Remote Control. Aside is not installed on this machine. The CLI
  commands were probed by hand on another one, the `steer` submit frame and the `status` of `sessions.get` only against a mock.
- NOT RUN: tests on macOS and Windows, and the whole workspace.

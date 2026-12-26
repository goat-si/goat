# Computer use in full access: no foreground approval card

## Goal
In a conversation whose effective mode is `full-access`, computer use never asks "Allow GOAT foreground computer use?",
also when a bot, a child task, a schedule, a report or another machine started the run.

Owner decision, 2026-12-26, on the foreground card that a bot's task still showed: remove all of it, everything is allowed.
It extends [the per-app change](2026-12-26-cua-full-access-approval.md), whose text on foreground control this entry
replaces. Work class C4 (permission boundary). Base: `6aa3f7046437c5e655cd179758fcfba82d9fda65`.

## Decision
- The foreground follows the same rule as an app: `is_full_access_app_run` with no app. The thread and its ancestors are
  in full access now, not in Plan mode, and no outsider is behind the run. Outside channels, untrusted bots and launches
  nobody vouched for still ask, as they do for an app.
- `computer_use.request({ foreground: true })` and the engine's foreground gate ask the new
  `ApprovalDesk::full_access_foreground_run`. `full_access_run` is unchanged for its other callers.
- Typing a saved secret in the foreground still needs a person's run or the person's approval. The request call now
  answers "granted" in these runs, so it can no longer open that card. The secret fill opens it itself, under the same
  ids, once per run.
- `endForeground` gives up a person's approval only when there is one. Before, a call made earlier in the run would have
  voided the approval the person gives later for the secret. This holds in every mode.

## What stays
Decline of the card, a revoked, declined or excluded app, Plan mode, emergency stop, the pause when the person uses the
mouse or keyboard, the guards for private surfaces, and the control gates of `full_access_person_run`. Lower modes ask.

## Verification
- RED: with the new check in place and no gate asking it, 12 tests fail because the foreground card still opens. The
  tests for lower modes and outside senders pass.
- `cargo test --lib`: goat2-host-cua 1238 passed, goat2-host-mcp-dispatch 830 passed and 2 failed. The two are the
  `screen::headless_browser_host_tests` that also fail on `1d7b55b4f6` (see the per-app entry).

## Open
- A foreground card that was open before this change stays visible until it is answered. The run no longer waits for it.
- The limits listed in the per-app entry apply here too, because the rule is the same.

# Computer use in full access: no foreground approval card

## Goal
In a conversation whose effective mode is `full-access`, computer use never asks "Allow GOAT foreground computer use?",
also when a bot, a child task, a schedule, a report or another machine started the run. One exception remains: typing a
saved secret in the foreground of a run no person started opens that card.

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
  ids. A run has at most one such card open or decided.
- The same holds for a fill that names no foreground delivery, once a run raised a window of that app with nobody's
  approval but full access. `endForeground` leaves the window in front, so the engine remembers the process until the
  host restarts, for every run and mode.
- `endForeground` still gives up a person's approval for the rest of the run. In a run that has the foreground from full
  access alone there is none to give up, so an approval the person gives later for the secret counts.

## What stays
Decline of the card, a revoked, declined or excluded app, Plan mode, emergency stop, the pause when the person uses the
mouse or keyboard, the guards for private surfaces, and the control gates of `full_access_person_run`. Lower modes ask.

## Review
First round (independent, Opus 5.6, high) on `c755cec478`: P0 0, P1 1, P2 1, P3 3.
- P1: `app.fillSecret` names no delivery, so after a `bringToFront` without a card it skipped the person check. Fixed as
  above. The regression test failed before the fix.
- P2: after `endForeground` gave an approval up, the refusal pointed at a request that answers "granted". It now says
  that the approval does not come back.
- P3: a log read error during `endForeground` could keep an approval in a lower mode, two test texts, this entry. Fixed.

Second round on `a549115166`: P0 0, P1 0, P2 0, P3 2, both fixed. A run that gave the foreground up gets no card that could
not help it, and a test covers a fill from another thread and run.

## Verification
- RED: with the new check in place and no gate asking it, 12 tests fail because the foreground card still opens. The
  tests for lower modes and outside senders pass.
- The secret fill without a delivery mode: the regression test failed on `c755cec478` and passes since `a549115166`.

Observed on 2026-12-26, Linux, with `goat2` `9c4a181538` (which has the per-app change) merged in:

- `cargo test --locked --lib`: goat2-host-core 775 passed. goat2-host-cua 1259 passed and 2 failed
  (`a_new_picture_renews_its_own_points_and_keys_only`, `a_threads_own_input_never_makes_its_look_old`). They fail the
  same way with the sources of `9c4a181538`.
- goat2-host-mcp-dispatch: its tests do not compile on `9c4a181538`, because two fixtures lack `quoted_message`. With the
  two lines of #7441 added for the run only: 836 passed and 2 failed, the known `screen::headless_browser_host_tests`.
- `cargo test --locked -p goat2-host`: `remote_dispatch_pen2` 152 and `remote_computer_use` 5 passed.
- Clippy with `-D warnings` on the three crates and all targets (with the same two lines), `cargo fmt --check`, parity,
  discipline and layers pass.
- Ratchets: `host-core-src-lines` fails. `9c4a181538` alone has 88,199 of 88,000, this change adds 14. #7441 lowers it.
- NOT RUN: a real Mac with the driver, the owner's phone, Windows, macOS, the full workspace suite.

## Open
- A foreground card that was open before this change stays visible until it is answered. The run no longer waits for it.
- A window raised by a person's run or with a person's approval is not remembered, so a later fill into it that names no
  foreground delivery is not checked (as before). Neither is an app that something other than computer use brought to
  the front, for example a shell command.
- The limits listed in the per-app entry apply here too, because the rule is the same.

# Console history follows a frame into its second document

## Goal

A value a sensitive field held in a frame is masked in what the page logged before the first `logs` read, also when
the frame is gone again in the same turn. What nobody could see is withheld and counted, never shown.

Work class: C4 (secret masking). Rust host and its injected scripts only, no wire change.

## Baseline & Audit Evidence

Baseline `c55889c822` (goat2, 2026-12-25), native Windows 11, Chrome 159.0.8154.113, headless.

Observed: `cargo test --locked -p goat2-host-screen a_value_logged_and_cleared_before_the_first_read_stays_masked`
fails (0 passed, 1 failed) on the page whose `srcdoc` frame is removed in its own `onload`. The line reads
`got:hunter2secret`. Reported by the QA of Cut #5: 5 of 5 runs alone, at `1636d966ec1`.

Observed with a throw-away CDP probe that loads the same scripts and writes down what runs where:

1. The script registered with `Page.addScriptToEvaluateOnNewDocument` runs in the frame's initial `about:blank`. It does
   not run again in the first same-origin document (`srcdoc` or `src`), because Chrome keeps the window, and with it
   the script context, for that one navigation.
2. In the kept window `document` is the new document. Timers and window listeners go on. The `MutationObserver`, the
   `DOMContentLoaded` listener and the two live field lists of `sensitive_history.js` belong to the old document.
3. So the history only sees the new document with a later event or the next 100 ms look, and by then the frame is gone.
   It still answers `complete` with no gap (`values: [], complete: true, since: 0`), so the line is shown unmasked.
4. `pagehide` reaches the window before the switch. A timer of 0 ms set there runs in the new document before it holds
   any field (5 of 5 probe pages). `pagehide` comes again when the frame is removed, also when the document's own inline
   script removes it, and the fields can still be read then.
5. The second navigation of a frame gets a new window and the script runs at its start, as designed.

Not a Windows rule: nothing in the cause depends on the system. Which browsers besides 159 do this was not measured.

## Plan

1. `js/sensitive_history.js`: every look first compares `document` with the one being watched. For another one it takes
   the new field lists, observes the new document and reads everything. `pagehide` also sets a 0 ms timer for a look,
   and `readystatechange` (which reaches the window) is a look, so the new document is noticed before its first field,
   and at the latest before the `load` handler of the page around it.
2. The time from the last look at the old document to the first at the new one was watched by nobody. The history keeps
   it as a gap and hands it to the readable page around it, as it does with values, since a removed frame takes its
   history along. The gap ends on the next millisecond of the clock, so a line of the same millisecond falls inside.
   At most 64 gaps are kept. One more turns them all into "nothing before now is covered".
   A new document that has no element yet when that timer notices it leaves no gap, as it has held nothing. That was so in 36 of
   36 probed switches. Without this rule a page lost lines it logged itself while its frames loaded:
   `cross_origin_frames_in_the_pages_process_work_the_same` failed in 2 of 51 single runs of the draft.
3. `js/sensitive_history_read.js` answers the gaps of every document it visited. `ops_logs_console.rs` withholds a
   replayed line inside a gap. An answer without a readable list of gaps covers nothing.

4. (From the plan audit.) `pagehide` always reads everything, whatever the read allowance. Editable elements and shadow
   roots are only seen by the full read, and this is the last one a removed frame gets.
5. (From the plan audit.) What a frame's history missed for lack of allowance, or could not read completely, goes to the
   page around it as well. It was forgotten with the frame.

Only the gap is withheld, because every page with a same-origin frame has one. Moving `since` would withhold all
lines such a page logged before its frame came.

## Plan audit

Claude Opus 5.6 (high), separate thread, 2026-12-25: 0 P0, 2 P1, 2 P2, 3 P3, with its own probe of the base and the draft.

| Finding | Answer |
|---|---|
| P1: a value in an editable element or shadow root leaks when its frame is removed (3 of 3) | step 4, `a_value_still_in_a_frame_when_it_is_removed_stays_masked` |
| P1: what a frame missed is forgotten when it is removed (19 of 20 lines raw) | step 5, `what_a_removed_frame_could_not_keep_up_with_is_withheld` |
| P2: a value stored during a gap and logged after it is shown | known limit below |
| P2: the known limits were too narrow | corrected below |
| P3: the wait for the next millisecond had no end, a clock set back made an empty gap, `since` was rounded down | bounded, treated as an incomplete history, one millisecond later |

Both P1 leak on the baseline too. Their tests failed through the real host on the draft before steps 4 and 5.

## Code review

The same reviewer, 2026-12-25, on `0d270d0a21` with a probe of `bbfcdb4519`: 0 P0, 0 P1, 3 P2, 4 P3.

| Finding | Answer |
|---|---|
| P2: a document emptied by its own script left no gap when it was noticed late | only the 0 ms timer may skip the gap, new case `/emptied` |
| P2: a value set and logged in a `pagehide` handler is shown | known limit below, so on the baseline |
| P2: two new tests asserted more than a very loaded machine gives | they accept lines that are withheld and counted |
| P3: a clock set back | the history counts as incomplete |
| P3: known limits | completed below |
| P3: more than 64 frames cost all earlier lines | plain frames leave no gap since `bbfcdb4519` |
| P3: the plain nested page was masked on the baseline too | kept as coverage, the nested editable page proves the fix |

Final round on `94696a1c6b`: 0 P0, 0 P1, 1 P2, 4 P3. The P2 (the test of the switch could fail at 20x CPU throttling) and
the texts are fixed after it.

## Found after the review

Full runs of the crate next to the baseline showed `cross_origin_frames_in_the_pages_process_work_the_same` failing in 2 of 3
with the change and 0 of 3 without: the line `widget ready` was withheld, nothing leaked. Under load the 100 ms look came
before the 0 ms timer, and since the code review only that timer may skip the gap. The interval now pauses from
`pagehide` until the timer has run. The test alone, 8 copies at once on 16 cores:

| Build | Passed | Line withheld |
|---|---|---|
| baseline | 96 of 96 | 0 |
| `321a93cb4b` | 52 of 96, then 29 of 48 | 44, then 19 |
| `a838ea8f49`, interval paused | 192 of 192 | 0 |
| `3b2fc96408` | 192 of 192 | 0 |

Last round on `a838ea8f49`: 0 P0, 0 P1, 1 P2, 2 P3. The P2 was a page that cancels only the timer of the switch, which
stopped the interval for good. `3b2fc96408` starts it again as soon as the new document is noticed, as the reviewer
proposed and probed. That line had no round of its own.

## 2026-12-26: frames without a history in between

Observed in the Cut #6 full run on `15b46e72cf` (Linux) and on macOS arm64 with chrome-headless-shell 159.0.8154.6:
`the_first_document_of_a_frame_is_watched_from_its_start` fails, on macOS in 3 of 3 runs. The line reads
`got:hunter2secret`, with nothing withheld.

Observed with a CDP probe that loads the same scripts and writes down what runs where:

1. This Chrome starts the registered script in a frame only when a script context is made there. A `srcdoc` frame that
   holds nothing but another frame has none, so it has no history.
2. The inner frame saw the value and told `window.parent`, which had no history, so the value was dropped. When the
   inner script removed the outer frame, the page still answered `complete` with no gap.
3. A frame of another origin in between has the same effect, because reading its history throws. There the value was
   missing also when nothing was removed, since the read of the page does not go through such a frame.

What is known about a window now lives in that window, in a store of the isolated world, and no longer in the history
that runs there. A history writes values, gaps and "not complete" into the store of its own window and of every window
around it that can be read, whether a history runs there yet or not. One that starts later goes on with that store.

Code review by Claude Opus 5.6 (high) in a separate thread. Round 1 on `93c73d27ae`, which told only the nearest history
above: 0 P0, 1 P1, 1 P2, 1 P3. Round 2 on `6a3de9adb5`, where a history that starts asked the frames below it: 0 P0,
1 P1, 1 P3.
The last one on `02f16b2526`, the store: 0 P0, 0 P1, 0 P2, 1 P3. The test now uses the name of the store as well.

| Finding | Answer |
|---|---|
| Round 1, P1: the page at the top can get its history after the frame did, and what the frame had by then was lost | the store above |
| Round 1, P2: an element or a frame of the page with the name of the history stops it, or stops the passing on | only own properties of a readable window count |
| Round 1, P3: this entry claimed that the top gets everything | corrected |
| Round 2, P1: a frame that submitted a form or went on is gone when the top asks, and one in a shadow root is not found | the store above, nobody asks any more |
| Round 2, P3: a gap told twice can use up the limit of gaps | every store is told once |

Reported by the reviewer: these pages leak on the baseline too, except for the name in the frame itself, which was not
run there.

- The nested page fails on the old script and passes on the new one. So does a page of another origin in between, when
  it runs alone: `got:hunter2secret` before, `got:[REDACTED]` after.
- `a_value_a_frame_held_before_the_page_had_a_history_stays_masked` has eight pages. Five showed the value on
  `93c73d27ae`, the other three on `6a3de9adb5`, and none does now.
- `cargo test --locked -p goat2-host-screen --lib ops_logs`: 21 passed, 5 of 5 runs on chrome-headless-shell
  159.0.8154.6 and 2 of 2 on Chrome 157.0.8103.38, macOS arm64.

NOT RUN: Windows, and Chrome 159.0.8154.113 from the first part.

## Known limits that stay

The history polls and listens, so it does not see every value. These were so before this change:

- A value put in and taken out within one synchronous turn, with no event (`innerHTML`, `document.write`).
- A plain field changed by a script without an event and cleared again within 100 ms.
- An editable element or shadow root field changed or filled by the markup and cleared by a script without an event
  within about 1 s (longer on a heavy page).
- A value that is set and logged in a `pagehide` handler, after the history has read the fields.
- Gaps and `since` apply to lines from before the console was on. Later lines are masked with the values known.

New with the gaps: a page that keeps a value from inside a gap in a variable and logs it later is not covered. Gaps were
1 to 7 ms in the probes. It took a page that cancels all timers of the frame to get a value into one. A clock that is set
back by less than the length of a gap, while that gap is open, hides the end of it.

## Verification Proofs

On native Windows 11 with Chrome 159.0.8154.113.

- Baseline: the reported test, 0 passed and 1 failed (`got:hunter2secret`).
- Draft without steps 4 and 5: the two audit tests, 0 passed and 2 failed.

On `3b2fc96408`, the last change of code:

- The reported test: 10 of 10 runs pass.
- `cargo test --locked -p goat2-host-screen --lib ops_logs`: 20 passed, 0 failed.
- `direct_cdp`: 341 passed and 0 failed in 3 of 4 runs. The fourth failed `waits_answer_the_shared_cases`.
- `cargo clippy --locked -p goat2-host-screen --all-targets -- -D warnings` and `cargo fmt --check`: clean.

NOT RUN: other systems, other versions of Chrome, the opt-in CI jobs.

## Open Gaps

- A full parallel run of the crate is not green on the test machine, with or without this change: 1 to 3 tests fail per
  run, not the same ones. The change was compared with the baseline for this. `waits_answer_the_shared_cases` (a wait of
  400 ms) fails 13 of 72 loaded runs on the baseline and 5 of 72 with the change. Others are deadlines in
  `shot_browser_tests` and `screen::tabs::tests`, and the cleanup of a Windows sandbox profile. They need their own work.

# One screen lane per browser tab

## Goal
Cells on different browser tabs work at the same time, whichever engine or thread they use. Cells on one tab still take
turns. The desktop and the phone keep their lanes as they were.

## Baseline & Audit Evidence
Base `aee688e6c9e`, 2027-01-01.

- Observed in code: `crates/goat2-host-screen/src/screen/lanes.rs` held one semaphore for every browser tab on the host. A cell
  took it at its first input and kept it to its end, so a cell on any other tab waited 10 s and got `screen_busy`.
- Reported by live QA: a built-in cell failed with `screen_busy` after 10,002 ms while an extension cell and an Aside CLI cell
  ran. Two built-in cells on different tabs did not block each other in that run. In the code every input on a tab took the
  same lane, and only looking took none. That run was not examined further.
- Observed in code: no other host-wide lock holds browser calls. The `Screen` lane of `ExecutionConcurrencyGate` has no
  production caller, and `RoutingTabPort` holds no lock while an engine works.

## Decisions
- The lane belongs to the tab id, without the thread, because a second thread can claim a Chrome tab the first one has.
- A claim may say `42`, `chrome:42` or `chrome:<profile>:42`. All three are one lane, the Chrome tab number. Two profiles
  with the same number would share a lane, which costs a wait and never mixes input.
- Opening a tab takes no lane, because there is no tab yet.
- The map holds weak references. Only cells that hold or wait for a tab keep its lane, and the next lookup drops the rest.
- When a call is refused with `user_in_control` or `not_in_control`, also inside a batch, the cell gives that tab's lane back.
  Another cell that wants the tab then hears that the person has it. A cell that makes no more calls on a taken tab keeps the
  lane to its end.

## Verification Proofs
- The tests in `supervisor/lane_tests.rs` run real cells through `RoutingTabPort` with GOAT browser, a Chrome extension engine
  and an Aside CLI engine, all three scripted. With one lane for all tabs, the concurrency and takeover tests fail. Without the
  give-back, the takeover test gets `screen_busy`.
- The pull request lists the commands and results for its final head.
- Both of these results were observed on `53c704e7a97`, before the takeover test also covered a batch.
- An independent review of `53c704e7a97` and then of `c13670a0061` found no P0 or P1. Its findings are fixed or listed under
  Open Gaps.
- NOT RUN: live cells against a real Chrome, Aside and GOAT browser.

## Open Gaps
- The Aside CLI has one session, so calls on two of its tabs queue inside that engine until their own deadline. While that
  session starts, a second open can be refused as busy.
- A tab the Aside CLI opened has an id of its own. If the Aside extension connects later, another thread can claim the same page
  as a Chrome tab, and the two cells do not wait for each other. Nothing in the two ids links them. The shared lane covered this
  before. Next step: let the engines report one identity for a page.
- Two cells that each hold a tab the other one wants wait 10 s and then get `screen_busy`, with nothing sent.
- Two threads that open the last free Chrome tab at once can both start. GOAT then tries to close the extra
  tab, and its cell gets `unknown_outcome` instead of `tab_limit`, which also stops the rest of that cell's input.
- A tab held for a CAPTCHA is refused as `bot_challenge`, which does not give the lane back. Another thread that wants the tab
  waits 10 s and gets `screen_busy` while that cell runs.
- Cells that copy with the keyboard on different tabs at the same moment share the system clipboard, where tabs can use it. One
  cell can then be allowed to paste the other cell's text. On macOS this needs a copy that changes nothing. Windows and Linux
  accept a counter that moved by up to four, so two ordinary copies are enough there. A browser cell and a desktop cell could
  already meet in this way.

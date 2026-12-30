# MOB-3: both native apps send composer references through the Rust codec

## Goal
Make the iOS and Android thread and new task composers encode, decode and check their references (tabs, apps, windows, threads, bots
and capabilities) with the Rust codec of PR 1 (#7968), and delete the four hand-written Swift and Kotlin codecs in the same pull request.

## Baseline & Audit Evidence
- Base: `781f9ac788` on `goat2`, merged into the branch (it contains #7941).
- Plan audit, two rounds by gemini-4-hydrogen at high effort: FAIL, then PASS. The answers were folded into the plan.
- iOS on macOS with the Rust core: the 34 test classes with a failure were also run on the base. The same 58 tests fail and the same
  test, `LiveTF3GoatBotParityTests.testCGateR1_P1_RepeatedTextOptimisticReconciliationPreservesPendingAndFailedRows`, hangs on both.
- Android without the library: 5544 tests, 267 failed. All 267 fail on the base too, with the same messages.
- `Beta25NewTaskTest` with the library fails on the base as well, except for its first test, because the library keeps one sign-in
  registry per process.

## Decisions
Made by the lane.

- The app passes only what a link cannot carry and only the app knows: the machine and bot of a thread, and the address of a tab.
- A message that Rust refuses is not sent. The words stay with the person, who reads why. This also holds for an edited message, a
  waiting message and "Work locally".
- A reference that a queued message already carries stays with it. Older builds named some targets in ways the text alone does not show.
- A fleet computer without a valid id gets no request from the new task menus. The request went to the connected computer before, which
  answered with its own files and skills.
- `ComposerContextWireCodec` remains as a `typealias` of the bridge, because `GoatBotFullViewModel.kt` belongs to open PR #7857. It holds no
  codec and goes away once that pull request has landed.
- Tests that only repeated wire rules are deleted, because the golden tests in `goat2-client-core` and `goat2-client-ffi` hold them. The tests of
  the bridge, the outbox, saved drafts and the send paths stay. Those that need the library are named in
  `apps/mobile-ios/Tests/rust-list-tests.txt` and `rustListTestPatterns`, so the CI run with the library runs them.

Known and unchanged: the iOS new task composer colours only the first word of a reference with several words. What it sends is complete.

## Replacement Check
`ComposerContextWireSerializer.swift` (517 lines), `ComposerContextSerializer.swift` (674), `NewTaskContextWireCodec.kt` (509) and
`ComposerContextWireCodec.kt` (552) are deleted. A whole-word search of `apps`, `crates`, `packages` and `scripts` finds no consumer of any of
these codecs. The only hits are the `typealias` above and its use in `GoatBotFullViewModel.kt`, which reaches the Rust bridge.

## Review
Independent review by gemini-4-hydrogen at high effort, three rounds: FAIL (an edit without the library crashed), FAIL (the queue editor closed
before the refusal), PASS.

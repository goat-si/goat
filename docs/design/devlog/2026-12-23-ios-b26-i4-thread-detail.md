# iOS: thread screen (Build 26, I4)

## Goal

Links in a thread open in the app, the composer shows names in place of markdown, and what the phone does on a slow or broken
link is said and correct.

Base: 2f3c2e15df.

## What changed

- **Pull request and issue links (owner request, I-01, I-02).** `ThreadForgeLinks` puts one `openURL` handler around the thread.
  Links in messages, tables, pull request updates, work rows, HTML renders, live visuals and MCP app cards all reach it. It opens
  the pull request or issue screen when a project of the thread's computer fits the link, and leaves the rest to the browser.
  `pullRequestLinksOpenInApp` turns it off. The markdown renderers hand web links to the handler of the screen around them, so
  pull request, issue and bot screens can do the same.
- **Other links.** Live visuals had dead links (I-07). File output keeps its line (I-15). File paths in inline code open the file
  (I-16). `localhost` opens at the computer's direct address, or its browser screen without one (I-18). A name or partial path
  opens the one file it fits (D1-NEW-07).
- **Composer (owner report, CT-01 to CT-24).** Threads, files, pull requests and app windows read as `@name` or `#12` also
  after they come back from the host. A thread is no longer named twice. Long thread titles are cut in the editor and sent
  whole. A thread on another computer keeps that computer in the draft. Delete takes a whole mention. Review comments are chips.
- **Forks and resends (D1-NEW-13, D1-NEW-14, D1-NEW-15).** A fork under an inherited reply names the thread that has the reply. A
  resend whose answer got lost uses the same request ID, waits 120 s (165 s with files), and is refused once the message was
  replaced. The restore preview lists files, edits made outside GOAT and the diff.
- **History (RP-01, D5, D1-NEW-55).** Older messages of a fork load past its first line. An open request of the parent is not
  asked in the fork. Older lines wait as long as the first page.
- **Slow links (D1-NEW-16, D1-NEW-17).** A message can be sent before the thread loaded, unless its card says that it waits for
  an answer. Delivery states are in nine languages and name the computer.
- **D1-NEW-06, D1-NEW-08, D1-NEW-09.** The setup card shows while the folder is prepared. An approval in a script names the
  blocked call. A model of another provider waits for the end of the turn, or stops it on request.
- **P2.** FR-17, FR-18, FR-19, NQ-12, RP-11, capability blocks in queued rows and Work locally, "Open browser" without a tab.
- **D3-NEW-03.** Two date comparisons no longer use `<=` and `>=`.

## Decisions

- **GitLab issues stay in the browser.** The issue screens read GitHub and GitHub Enterprise only. GitLab merge requests open in
  the app.
- **The setup state comes from the log.** The card is a fold of the same `thread.changed` lines, and the card parser is outside this
  lane. The host reports no single steps, so the card shows the first one as running.
- **A lost stream piece** leaves the text as it was until the host sent the item again, and asks at most every 3 s.
- **CT-31 is unchanged.** The caret is not reported while a syllable is composed. `Build18ComposerBounceVideoTests` guards that on
  purpose, because the update made the composer jump.
- **A file search** that takes over 3 s opens the link as written. Two files that fit open neither.

## Verification Proofs

- Red first: 16 tests of `Build26ThreadStateTests`, `Build26ThreadHistoryTests` and `Build26ComposerTokenTests` ran on the sources
  before the fixes, and all 16 failed. The fork, resend, restore and date tests of `Build26ThreadBranchTests` and the owner's mention
  test failed first as well. Tests that name new types do not compile there: file lookup, paths in code, `localhost`, held model,
  approval in a script, review comment chips, whole mention delete, delivery words, link routing and FR-18. FR-19 and the I-07 and
  I-15 wiring have no test of their own.
- `swift build --build-tests`: 0 warnings. Full `swift test` on the final sources: 871 Swift Testing tests pass, and XCTest fails
  `testTheWorkDotStopsWhenTheAppGoesAway` and `testTheThreadsTabShowsNoMadeUpFace`, which fail on the base too, and
  `testSavedMessagesShowBeforeTheMachineAnswers` (Build 25) once, while the simulator build ran beside it. That one passed 12 of 12
  runs alone. It looked for the page request in the moment the saved messages showed, and now waits for it. The full run was not
  repeated after this change to the test.
- `GOAT2Native` Debug simulator build: passed. iOS file size ratchet 0 / 0, discipline check 0 findings. NOT RUN:
  `check-ratchets.ts`, which needs `node_modules`.
- Independent review, round 1: 1 P0, 2 P1, 1 P2. Two review comments without text crashed the composer, a typed code fence dropped
  a pending review comment, a repeated background fill hid older messages, and a pasted review comment was copied with every key.
  All four were reproduced by tests first and are fixed.
- Round 2: no P0 or P1, 1 P2, 3 P3, all about review comments in unusual texts and diffs with CRLF. Fixed after the review, with
  tests for the comments. One case stays: a comment pasted together with other text shows its tags in the editor until the text is
  replaced, and an edit inside such a paste can store parts of it twice.
- Renders in Light and Dark (`Build26ThreadRenderTests`) were looked at for the stopped run, the approval, the notices and the
  restore preview.
- `testForkLoadsEarlierMessagesWhenThePageStartsAtThePrompt` (Build 24) failed once at a machine load of 25 and passed six of six
  runs after that. It reads a state that the background fill changes.
- NOT RUN: taps on a device or simulator. Links, the Delete key and Korean input were checked by tests only.

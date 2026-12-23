# iOS Build 26, lane I1: files and review

## Goal

On the native iOS app:

- A downloaded HTML or PDF file offers something that works in place of "Open in Safari" (D4-NEW-04).
- Text files can be edited and saved (DV-02).
- Files can be searched by their contents, and a match opens at its line (DV-03).
- Office, zip and other binary files open in Quick Look or the share sheet (DV-04).
- The review can show one commit (RP-08), with syntax colors and changed words (D4-NEW-20).
- A photo over 10 MB on a review comment is made smaller and attached (NQ-05).
- Find in file, Go to line, Git marks in the tree (DV-12) and comments on lines of a file (DV-10).
- Links and images in a Markdown preview work, and pull request links in previews open in the app (I-20, I-21).

## Baseline & Audit Evidence

Baseline `2f3c2e15df`. Read in the source:

- `fileAssetURL` answers with a file on the phone for every HTML and PDF file. `FileNavigationPolicy.allowsExternal` takes only http and
  https, so "Open in Safari" never did anything on a live connection.
- The shared read (`loadFileContent`) drops the file's version, its text format and the reason of a refusal. A save needs the first
  two, and `binary_file` arrives only in the third.
- The host refuses to write mixed line endings and text that is not UTF-8 (`write_file.rs` `encode`).
- A missing file is refused with `deleted_on_disk`, for reads as for writes (`read_file.rs`).
- The host mints an asset URL for any file inside the workspace (`host_media.rs` `mint_workspace_asset`).
- `vcs_diff` with scope `commit` needs a full object ID that is on the thread's branch (`checkpoint/local_commits.rs`).
- Every live HTML preview is a downloaded file, and the navigation policy blocked every link out of one. All of its web links
  were dead, not only those to pull requests.

## Decisions

- **Own read and write calls**: `GoatWorkspaceFilesClientProtocol` in the Files folder keeps the version, the format and the reason. The
  shared models stay as they are.
- **Edit is offered only where a save can work**: a whole UTF-8 file with one kind of line ending, inside a thread's workspace, when
  this phone may write files.
- **Conflicts**: the draft always stays. Overwrite reads the current version first and names it in the save, so a change made after
  the choice is a new conflict. After a deletion the file is written without a version only when the host says again that it is gone.
- **Lost answers**: a repeated save that finds its own text on disk counts as saved.
- **Drafts**: unsaved text is kept in memory until it is saved or discarded, because on iPad another file can take the screen's
  place. It does not survive the end of the app. An editor puts itself back in the store with every unsaved change, so a screen that
  is done with it cannot drop what is typed on another one. Two windows on one file share one editor. A kept draft opens in Source.
- **Full paths**: links in chat name files by their full path. One inside the known workspace folder is saved by its relative path.
  Paths outside it, with ".." or with "~" stay read-only.
- **Editor**: a plain text view without smart quotes, dashes or correction, which would change code. Text being composed in Korean or
  Japanese is never replaced.
- **Open PDF is Quick Look already**, so a PDF gets only "Save or share" beside it.
- **Commits share the branch kind**: `ThreadReviewSectionKind` belongs to another lane. A commit is a section with the ID
  `commit:<sha>`. Its diff counts whitespace changes, as a turn's does.
- **Colors**: each side of a diff is read as the file it was, off the main thread. Changed words are marked only when a third or more
  of the two lines is the same.
- **Comments on a file** use the markup Web writes (`buildFileReviewComment`), so both read each other's comments.
- **A line opens text**: HTML and SVG files opened at a line show their source. RN did this for Markdown and tables only.
- **Links out of a downloaded page** need a tap and https. WebKit gives a script's click the same navigation type as a touch, so a
  listener in its own content world reports trusted clicks. One report opens that one link, within a second.
- **Issue links** open in the browser. The native app has no issue screen yet.
- **Layout**: without word wrap, short files stood in the middle of the screen. They now start at the top.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_ios_b26_i1_files_review` | iOS-B26-I1 | this entry | see the branch, based on `2f3c2e15df` |

## Verification Proofs

At `bfb920918e`, on a Mac with iOS 27.3 simulators:

- Red first, on the baseline sources: 7 probe tests fail (D4-NEW-04, DV-02, DV-03, DV-04, RP-08, NQ-05, I-21), and the drawn diff has
  0 pixels in the color of type names in Light and Dark (D4-NEW-20). DV-02 and DV-03 call code the baseline does not have, so their
  probes only show that the editor and the contents search are missing. DV-10, DV-12 and I-20 are new and have no baseline run.
- Red first, on the state before the review fixes: the four tests for a page that clicks its own link, a save that ends on an old
  screen, a save seen from another screen, and a file opened by its full path. Before the fixes after round 2: two windows that edit
  one file, and a kept draft of an HTML page.
- `swift build --build-tests`: 0 warnings, 0 errors.
- `swift test`: 5,391 tests, 86 skipped, 2 failures. Both fail on the baseline too: Build24BotsTests
  `testTheWorkDotStopsWhenTheAppGoesAway` and Build24IntegrationTests `testTheThreadsTabShowsNoMadeUpFace`.
  An earlier full run of the same code had a third failure, Build20BotsCrossProviderTests
  `testS1P0_2_RemoteHubSecondaryTabSendsChangeThreadWithMachineInsteadOfUpdateBot`: a `list_bots` call was in its log too. It
  passed 15 of 15 repeats of its suite and the second full run. This lane changes no Bots code.
- GOAT2Native Debug Simulator build: succeeded, 0 warnings.
- Simulator tests (Build26FilesReviewTests, Build26FileEditorTests, FileFullScreenPDFTests): 48 passed.
- Native mobile ratchets 0 / 0, `pnpm check:ratchets` passed, discipline 0 findings.

NOT RUN: the app paired to a host on a Simulator or a phone. The screens were drawn from the real views with a scripted host.
NOT RUN: a touch on a link in a web preview on iOS. The click test uses a mouse click in the macOS build of the same view.

## Review

- Round 1 (Sonnet 5.6, high) at `632d45d188`: FAIL with three P1s (a page's own click opened links, a save on an old screen dropped a
  newer draft, no Edit for full paths). Fixed in `88abe8b886`.
- Round 2 (Sonnet 5.6, high) at `88abe8b886`: PASS, no P0 or P1, three P2s and one P3. Two P2s are fixed in `bfb920918e`, which no
  reviewer has read: two windows on one file could lose a draft, and a saved draft of an HTML page was drawn as Markdown.
- Not changed: marking many matches in a very long line. 2,000 matches in a line of 440,000 characters took 11 ms on a Mac.
- Open (P3): Git marks in the tree wait while files change without a pause of 250 ms.
- Open: "Open" in the long-press menu of a link in a downloaded page may do nothing, because no click comes before it.

# Native iOS Files s6b

## Goal and baseline

Rebuild the native Files tree and first file-viewer slice against RN behavior. Base:
`e07f88e40bcc67293c83de899379a1648d7afce3`. RN references include
`apps/mobile/src/features/files/ThreadFilesHeaders.tsx:20-55`,
`apps/mobile/src/features/files/ThreadFilesRouteScreen.tsx:100-118,203-225,751-859`, and
`apps/mobile/src/features/files/useWorkspaceNewFolder.tsx:23-26,61-77`.

## Work and decisions

- Added route wrappers, expandable tree, search, new-folder sheet, and separate file screen in
  `apps/mobile-ios/Sources/Features/FilesBrowser/`. Existing browser initializers remain available.
- Added host operations with unconfigured defaults, cutover gating and preview support in
  `apps/mobile-ios/Sources/Protocols/`. Live core binding is another lane's work.
- Added opt-in simulator snapshots and behavior tests under `apps/mobile-ios/Tests/GoatMobileiOSTests/`.

## Evidence and remaining work

- `swift test`: 627 tests, 8 skipped, 0 failures on the working tree after the UI changes.
- `swift build --build-tests -Xswiftc -warnings-as-errors`: passed on the working tree.
- Generic iOS Simulator `xcodebuild` with Swift warnings as errors: passed on the working tree.
- Simulator `FilesSnapshotTests`: passed; inspected eight headless tree, Markdown, and source PNGs in light and dark.
- NOT RUN: live-host permission, remote context and reconnect checks; this base has no live core binding.
- SVG image rendering remains open: RN sends SVG to its web renderer (`ThreadFilesRouteScreen.tsx:188-189`),
  whose navigation and egress lockdown is deferred to the follow-up slice. Image full-screen presentation is not implemented; busy-state tests and live visual parity also still need verification. Treat this work as incomplete until resolved.

- File operations still expose thread ID only; machine/project/cwd scoping needs live-binding verification.

## State at the first pull request (2026-12-19)

Branch `goat2_nt_ios_s6b_files_terminal`, which also carries #6524 (thread chrome) because #6524 has not reached
the trunk yet.

- Files scope: `GoatFilesContext.fromRouteParams` applies RN's `environmentId ?? machineId` and treats a blank
  param as absent (`ThreadFilesRouteScreen.tsx:87-90,285-289`), so a machine-only link opens that machine's files
  and never a thread's. A `ProjectFiles` link keeps the project id from its path over a query `projectId`.
  Tests: `FilesScopeTests` (machine fallback, blank params, machine-only threadless scope, link precedence).
- Folder expansion and search use the scoped client calls; an environment-only scope never reaches a thread call.
- Headless snapshots: tree (iPhone and iPad), Source and Markdown, Light and Dark, inspected.
- Open: the Markdown preview keeps single newlines inside a paragraph as line breaks. RN's `FileMarkdownPreview`
  does not pass `preserveSoftBreaks`, so RN joins them with a space. The parser
  (`Features/Thread/ThreadDetailState.swift:1315`) and renderer belong to the feed lane; the file preview needs an
  option there.
- Deferred by coordinator ruling to the second pull request: audio, video, web and HTML, PDF, delimited tables,
  zip, media actions and the iPad file navigator.

NOT RUN: live-host file access, permissions and reconnect (the app root still uses `UnconfiguredGoatCoreClient`).


## Pass-6 audit rows (2026-12-19, branch goat2_nt_ios_s6d_files_terminal_fixes)

Follow-up to #6561 against the trunk, one commit per row:

- P6G2-01: closing or exiting a terminal moves to the previous live terminal (RN `previousLiveTerminalId`) or
  leaves the screen; the "No terminal" state is gone. Tests: `TerminalViewModelTests` (RN picker cases, close to
  previous, close last, shell exit), failed against inert stubs first.
- P6G2-02, 03, 07: reconnecting pill in place of the invented banner and Reconnect button, key bar only as the
  keyboard accessory with Dismiss keyboard, keyboard-down row with Compose and a floating Show keyboard, "Tap to fit"
  overlaid on the viewport, "Back to chat" in split view. Proof is the Light and Dark renders.
  "Attach output" / "Attach visible output" stay hidden: the native composer has no attachment hand-off yet.
- P6G2-04: a `ThreadFile` path that is a folder shows the Files browser alone (Files, folder path as subtitle) and
  pushes files in the route context.
- P6G2-05: the thread header's Close terminal submenu confirms with RN's copy and closes on the host, with RN's
  failure alert.
- P6G2-06: New folder focuses its field; Return closes when empty, else creates or explains.
- P6G2-08: Library project rows pass the project folder and title to ProjectFiles.
- P6G2-09: word wrap is the shared `codeWordBreak` appearance preference; Files search is the system search bar.
- Soft breaks: the Markdown preview joins single newlines with a space (RN FileMarkdownPreview).

Rows 04, 05, 06, 08 and 09 were each checked by breaking the fix and watching the new test fail.
NOT RUN: live host terminal exit and close, simulator interaction (keyboard show and hide, search), composited
captures (the app target needs XcodeGen).


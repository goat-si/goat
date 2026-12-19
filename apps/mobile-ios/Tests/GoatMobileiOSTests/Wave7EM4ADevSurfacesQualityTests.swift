import Dispatch
import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class Wave7EM4ADevSurfacesQualityTests: XCTestCase {
    // MARK: - P0-1 & P0-2: Terminal Palette Tokens & Tab Status WCAG Contrast

    func testTerminalPaletteExtensionTokensAndCanvasContrastMeetWCAGAA() {
        for palette in [GoatColorPalette.light, GoatColorPalette.dark] {
            XCTAssertEqual(palette.terminalBorder.hexString, "#2F2F2F")

            let ansiTokens = [
                palette.terminalAnsiRed,
                palette.terminalAnsiGreen,
                palette.terminalAnsiYellow,
                palette.terminalAnsiBlue,
                palette.terminalAnsiMagenta,
                palette.terminalAnsiCyan,
            ]
            for token in ansiTokens {
                XCTAssertGreaterThanOrEqual(
                    token.contrastRatio(against: palette.terminalCanvas),
                    4.5,
                    "ANSI token \(token.hexString) must meet WCAG AA >= 4.5:1 on terminalCanvas \(palette.terminalCanvas.hexString)"
                )
            }
        }
    }

    func testTerminalTabStatusIndicatorFollowsPhil02SilenceAndWCAGAAContrast() {
        let palettes: [(String, GoatColorPalette)] = [
            ("Light", .light),
            ("Dark", .dark),
        ]

        for (label, palette) in palettes {
            // PHIL-02: Healthy default states (.running, .starting) show NO status dot.
            XCTAssertNil(palette.terminalTabStatusIndicatorColor(for: .running, isSelected: true))
            XCTAssertNil(palette.terminalTabStatusIndicatorColor(for: .running, isSelected: false))
            XCTAssertNil(palette.terminalTabStatusIndicatorColor(for: .starting, isSelected: true))
            XCTAssertNil(palette.terminalTabStatusIndicatorColor(for: .starting, isSelected: false))

            // Abnormal states surface with WCAG AA >= 4.5:1 contrast on both selected (primary) and unselected (groupedCard) tabs.
            let abnormal: [TerminalStatus] = [.reconnecting, .error, .closed, .exited]
            for status in abnormal {
                let selectedColor = palette.terminalTabStatusIndicatorColor(for: status, isSelected: true)
                XCTAssertNotNil(selectedColor, "\(label) selected tab should show indicator for \(status)")
                if let selectedColor {
                    XCTAssertGreaterThanOrEqual(
                        selectedColor.contrastRatio(against: palette.primary),
                        4.5,
                        "\(label) selected tab indicator for \(status) (\(selectedColor.hexString)) fails AA against \(palette.primary.hexString)"
                    )
                }

                let unselectedColor = palette.terminalTabStatusIndicatorColor(for: status, isSelected: false)
                XCTAssertNotNil(unselectedColor, "\(label) unselected tab should show indicator for \(status)")
                if let unselectedColor {
                    XCTAssertGreaterThanOrEqual(
                        unselectedColor.contrastRatio(against: palette.groupedCard),
                        4.5,
                        "\(label) unselected tab indicator for \(status) (\(unselectedColor.hexString)) fails AA against \(palette.groupedCard.hexString)"
                    )
                }
            }
        }
    }

    // MARK: - P0-3: ANSI SGR Index Cursor (256-color, Truecolor, Bold Off, 30/37/97, \r Overwrite)

    func testAnsiParserConsumes256ColorAndTruecolorWithoutMisinterpretingArguments() {
        // 38;5;196 (256-color bright red) followed by 48;2;0;1;32 (background RGB containing 0=reset, 1=bold, 32=green!)
        let spans = TerminalAnsiParser.parse("\u{1B}[38;5;196;48;2;0;1;32mALERT\u{1B}[0m")
        XCTAssertEqual(spans, [TerminalStyledSpan(text: "ALERT", color: .red, isBold: false)])

        // 38;2;0;220;120 (truecolor green) contains `0` as R — must NOT reset color, and must map to green!
        let truecolor = TerminalAnsiParser.parse("\u{1B}[1;38;2;0;220;120mOK\u{1B}[0m")
        XCTAssertEqual(truecolor, [TerminalStyledSpan(text: "OK", color: .green, isBold: true)])

        // 48;5;31 (256-color background with index 31) must NOT turn foreground red!
        let bg256 = TerminalAnsiParser.parse("\u{1B}[36;48;5;31mCYAN\u{1B}[0m")
        XCTAssertEqual(bg256, [TerminalStyledSpan(text: "CYAN", color: .cyan, isBold: false)])

        // Colon subparameter syntax (38:5:196, 48:2::0:1:32) also parses safely
        let colonExtended = TerminalAnsiParser.parse("\u{1B}[38:5:196;48:2::0:1:32mCOLON\u{1B}[0m")
        XCTAssertEqual(colonExtended, [TerminalStyledSpan(text: "COLON", color: .red, isBold: false)])
    }

    func testAnsiParserSupportsSGR22BoldOffAnd30_37_97AndCarriageReturnOverwrite() {
        // SGR 22 disables bold while preserving active foreground color
        let boldOff = TerminalAnsiParser.parse("\u{1B}[1;33mWARN\u{1B}[22m plain-yellow\u{1B}[0m")
        XCTAssertEqual(
            boldOff,
            [
                TerminalStyledSpan(text: "WARN", color: .yellow, isBold: true),
                TerminalStyledSpan(text: " plain-yellow", color: .yellow, isBold: false),
            ]
        )

        // SGR 30 -> muted, SGR 37 / 97 -> standard
        let blacksAndWhites = TerminalAnsiParser.parse("\u{1B}[30mdim\u{1B}[37mwhite\u{1B}[30mdim2\u{1B}[97mbright")
        XCTAssertEqual(
            blacksAndWhites,
            [
                TerminalStyledSpan(text: "dim", color: .muted, isBold: false),
                TerminalStyledSpan(text: "white", color: .standard, isBold: false),
                TerminalStyledSpan(text: "dim2", color: .muted, isBold: false),
                TerminalStyledSpan(text: "bright", color: .standard, isBold: false),
            ]
        )

        // Adjacent SGR 37 + 97 safely coalesce into one standard span
        let coalescedWhites = TerminalAnsiParser.parse("\u{1B}[30mdim\u{1B}[37mwhite\u{1B}[97mbright")
        XCTAssertEqual(
            coalescedWhites,
            [
                TerminalStyledSpan(text: "dim", color: .muted, isBold: false),
                TerminalStyledSpan(text: "whitebright", color: .standard, isBold: false),
            ]
        )

        // Carriage return (\r) normalizes progress-bar overwrites while preserving trailing CRLF lines
        let overwrite = TerminalAnsiParser.parse("Downloading 10%\rDownloading 50%\r\u{1B}[32mDone\u{1B}[0m")
        XCTAssertEqual(overwrite, [TerminalStyledSpan(text: "Done", color: .green, isBold: false)])

        let trailingCR = TerminalAnsiParser.parse("hello world\r")
        XCTAssertEqual(trailingCR, [TerminalStyledSpan(text: "hello world", color: .standard, isBold: false)])
    }

    // MARK: - P0-4 & P1-5: Empty Enter, FIFO Quick Key Serialization, Ctrl Modifier, Memoized Cache, Auto-Scroll

    @MainActor
    func testTerminalAllowsEmptyEnterAndSerializesRapidQuickKeysInFIFOOrder() async {
        let client = Wave7EControlledDevClient()
        let vm = TerminalViewModel(threadID: "thr-ios-scaffold", client: client)
        await vm.load()

        // Empty Enter submits "\r" to interactive PTY prompts
        vm.commandInput = ""
        await vm.submitCommand()
        XCTAssertEqual(client.recordedTerminalInputs, ["\r"])

        // Pause first quick key, fire 3 rapid quick keys while first is in-flight -> zero dropped, strict FIFO order
        client.pauseNextTerminalInput()
        let t1 = Task { await vm.sendQuickKey(.arrowUp) }
        let paused = await client.waitUntilTerminalInputPaused(timeoutMs: 2_000)
        XCTAssertTrue(paused, "Timed out waiting for terminal input gate")
        XCTAssertTrue(vm.isSendingInput)

        let t2 = Task { await vm.sendQuickKey(.arrowDown) }
        let queuedFirst = await waitUntil(timeoutMs: 2_000) { vm.pendingInputCount >= 1 }
        XCTAssertTrue(queuedFirst, "Timed out waiting for first queued quick key")

        let t3 = Task { await vm.sendQuickKey(.ctrlC) }
        let queuedSecond = await waitUntil(timeoutMs: 2_000) { vm.pendingInputCount >= 2 }
        XCTAssertTrue(queuedSecond, "Timed out waiting for second queued quick key")

        client.resumePausedTerminalInput()
        _ = await (t1.value, t2.value, t3.value)

        XCTAssertEqual(
            client.recordedTerminalInputs,
            [
                "\r",
                TerminalQuickKey.arrowUp.sequence,
                TerminalQuickKey.arrowDown.sequence,
                TerminalQuickKey.ctrlC.sequence,
            ]
        )
        XCTAssertFalse(vm.isSendingInput)

        // All quick keys expose spoken VoiceOver labels instead of raw glyph arrows
        for key in TerminalQuickKey.allCases {
            XCTAssertFalse(key.accessibilityLabel.isEmpty)
        }
        XCTAssertEqual(TerminalQuickKey.arrowUp.accessibilityLabel, "Arrow up")
        XCTAssertEqual(TerminalQuickKey.ctrlC.accessibilityLabel, "Control C")
    }

    @MainActor
    func testTerminalCtrlModifierHandlesSpaceQuestionHyphenAndDisarmsAfterSubmit() async {
        let client = Wave7EControlledDevClient()
        let vm = TerminalViewModel(threadID: "thr-ios-scaffold", client: client)
        await vm.load()

        XCTAssertEqual(TerminalCtrlModifier.controlSequence(for: " "), "\u{00}")
        XCTAssertEqual(TerminalCtrlModifier.controlSequence(for: "?"), "\u{7F}")
        XCTAssertEqual(TerminalCtrlModifier.controlSequence(for: "-"), "\u{1F}")
        XCTAssertEqual(TerminalCtrlModifier.controlSequence(for: "/"), "\u{1F}")
        XCTAssertEqual(TerminalCtrlModifier.controlSequence(for: "d"), "\u{04}")
        XCTAssertEqual(TerminalCtrlModifier.controlSequence(for: "L"), "\u{0C}")
        XCTAssertEqual(TerminalCtrlModifier.controlSequence(for: "z"), "\u{1A}")
        XCTAssertNil(TerminalCtrlModifier.controlSequence(for: "ls -la"))

        // Ctrl+Space sends NUL (\u{00}), NOT Enter (\r), and disarms sticky Ctrl
        vm.isCtrlModifierActive = true
        vm.commandInput = " "
        await vm.submitCommand()
        XCTAssertFalse(vm.isCtrlModifierActive)

        // Ctrl+? sends DEL (\u{7F}) and disarms
        vm.isCtrlModifierActive = true
        vm.commandInput = "?"
        await vm.submitCommand()
        XCTAssertFalse(vm.isCtrlModifierActive)

        // Ctrl+- sends US (\u{1F}) and disarms
        vm.isCtrlModifierActive = true
        vm.commandInput = "-"
        await vm.submitCommand()
        XCTAssertFalse(vm.isCtrlModifierActive)

        // Ctrl+l sends FF (\u{0C}) and disarms
        vm.isCtrlModifierActive = true
        vm.commandInput = "l"
        await vm.submitCommand()
        XCTAssertFalse(vm.isCtrlModifierActive)

        // Unmapped multi-char command with Ctrl armed still disarms cleanly
        vm.isCtrlModifierActive = true
        vm.commandInput = "pwd"
        await vm.submitCommand()
        XCTAssertFalse(vm.isCtrlModifierActive)

        XCTAssertEqual(client.recordedTerminalInputs, ["\u{00}", "\u{7F}", "\u{1F}", "\u{0C}", "pwd"])

        // Memoized ANSI cache parses each (id, text) once
        let cache = TerminalAnsiParseCache(maxEntries: 16)
        let line = TerminalOutputLine(id: "ln-1", text: "\u{1B}[32mhello\u{1B}[0m")
        _ = cache.spans(for: line)
        _ = cache.spans(for: line)
        XCTAssertEqual(cache.parseCount, 1)

        // Copy strips ANSI escapes cleanly
        let copied = vm.copyScrollback()
        XCTAssertNotNil(copied)
        XCTAssertFalse(copied?.contains("\u{1B}") ?? true)
        XCTAssertEqual(vm.lastCopiedText, copied)

        // Auto-scroll state stops hijacking when user scrolled up, resumes on bottom or user input
        var autoScroll = TerminalAutoScrollState()
        XCTAssertTrue(autoScroll.didReceiveNewOutput())
        autoScroll.userScrolledAway()
        XCTAssertFalse(autoScroll.isFollowingBottom)
        XCTAssertFalse(autoScroll.didReceiveNewOutput())
        XCTAssertTrue(autoScroll.didSendUserInput())
        XCTAssertTrue(autoScroll.isFollowingBottom)
        autoScroll.userScrolledAway()
        autoScroll.reachedBottom()
        XCTAssertTrue(autoScroll.didReceiveNewOutput())
    }

    @MainActor
    func testTerminalOrdersClearAndInputPerSessionAndIsolatesFailedDraftRestore() async {
        let client = Wave7EControlledDevClient()
        let vm = TerminalViewModel(threadID: "thr-ios-scaffold", client: client)
        await vm.load()

        // 1) Input followed by Clear: serialized so final state on both store and UI is 0 lines (no resurrection)
        client.pauseNextTerminalInput()
        vm.commandInput = "echo hello"
        let sendFirst = Task { await vm.submitCommand() }
        let sendPaused = await client.waitUntilTerminalInputPaused(timeoutMs: 2_000)
        XCTAssertTrue(sendPaused)

        let clearAfterSend = Task { await vm.clearScrollback() }
        await Task.yield()
        client.resumePausedTerminalInput()
        _ = await (sendFirst.value, clearAfterSend.value)
        XCTAssertEqual(vm.activeSession?.outputLines.count, 0)

        // 2) Clear followed by Input: serialized so a late clear NEVER erases subsequent command output!
        client.pauseNextTerminalClear()
        let clearFirst = Task { await vm.clearScrollback() }
        let clearPaused = await client.waitUntilTerminalClearPaused(timeoutMs: 2_000)
        XCTAssertTrue(clearPaused)

        vm.commandInput = "pwd"
        let sendAfterClear = Task { await vm.submitCommand() }
        let inputQueued = await waitUntil(timeoutMs: 2_000) { vm.pendingInputCount >= 1 }
        XCTAssertTrue(inputQueued)

        client.resumePausedTerminalClear()
        _ = await (clearFirst.value, sendAfterClear.value)
        XCTAssertEqual(vm.activeSession?.outputLines.count, 2, "Subsequent command output must survive earlier slow clear")

        // 3) Failed send from session A must NOT restore draft into session B after switching sessions
        client.pauseNextTerminalInput()
        client.failNextTerminalInput = true
        vm.commandInput = "broken-cmd"
        let failingSend = Task { await vm.submitCommand() }
        let paused2 = await client.waitUntilTerminalInputPaused(timeoutMs: 2_000)
        XCTAssertTrue(paused2)

        await vm.selectSession("term-relay-2")
        XCTAssertEqual(vm.activeSession?.sessionID, "term-relay-2")
        XCTAssertEqual(vm.commandInput, "")

        client.resumePausedTerminalInput()
        await failingSend.value
        XCTAssertEqual(vm.commandInput, "", "Failed command from another session must not overwrite active session input")
    }

    // MARK: - P0-8: Bidirectional File Preview Pagination, Refresh Page Preservation & Stale-Response Guards

    @MainActor
    func testFilesBrowserBidirectionalPaginationRefreshPreservationAndStaleResponseGuards() async {
        let client = Wave7EControlledDevClient()
        client.installMultiPageFile(path: "docs/long.txt", totalLines: 450)
        let vm = FilesBrowserViewModel(threadID: "thr-ios-scaffold", client: client)

        await vm.load()
        await vm.openFilePreview(path: "docs/long.txt")
        if case .loaded(let page1) = vm.previewState {
            XCTAssertEqual(page1.slice?.startLine, 1)
            XCTAssertEqual(page1.slice?.endLine, 200)
            XCTAssertFalse(vm.canLoadPreviousPreviewPage)
            XCTAssertTrue(vm.canLoadNextPreviewPage)
        } else {
            return XCTFail("Expected page 1 loaded")
        }

        // Advance to page 2 (201..400), then go BACK to page 1 (1..200) — never trapped!
        await vm.loadNextPreviewPage()
        if case .loaded(let page2) = vm.previewState {
            XCTAssertEqual(page2.slice?.startLine, 201)
            XCTAssertEqual(page2.slice?.endLine, 400)
            XCTAssertTrue(vm.canLoadPreviousPreviewPage)
            XCTAssertTrue(vm.canLoadNextPreviewPage)
        } else {
            return XCTFail("Expected page 2 loaded")
        }

        // Refresh while page 2 is in-flight preserves the requested page range instead of resetting to line 1
        client.pauseNextFilePreview()
        let inFlightPage = Task { await vm.openFilePreview(path: "docs/long.txt", startLine: 201, endLine: 400) }
        let previewPaused = await client.waitUntilFilePreviewPaused(timeoutMs: 2_000)
        XCTAssertTrue(previewPaused)
        await vm.refresh()
        client.resumePausedFilePreview()
        await inFlightPage.value
        if case .loaded(let refreshedPage) = vm.previewState {
            XCTAssertEqual(refreshedPage.slice?.startLine, 201)
            XCTAssertEqual(refreshedPage.slice?.endLine, 400)
        } else {
            return XCTFail("Expected refreshed page 2")
        }

        await vm.loadPreviousPreviewPage()
        if case .loaded(let backToPage1) = vm.previewState {
            XCTAssertEqual(backToPage1.slice?.startLine, 1)
            XCTAssertEqual(backToPage1.slice?.endLine, 200)
            XCTAssertFalse(vm.canLoadPreviousPreviewPage)
            XCTAssertTrue(vm.canLoadNextPreviewPage)
        } else {
            return XCTFail("Expected return to page 1")
        }

        // Stale-response guard: closing preview while a preview request is in-flight must NOT reopen it
        client.pauseNextFilePreview()
        let stalePreviewTask = Task { await vm.openFilePreview(path: "README.md") }
        let pausedClose = await client.waitUntilFilePreviewPaused(timeoutMs: 2_000)
        XCTAssertTrue(pausedClose)
        vm.closePreview()
        XCTAssertEqual(vm.previewState, .idle)
        XCTAssertNil(vm.selectedFilePath)
        client.resumePausedFilePreview()
        await stalePreviewTask.value
        XCTAssertEqual(vm.previewState, .idle)
        XCTAssertNil(vm.selectedFilePath)

        // Failed search clears previous query's stale searchResults
        await vm.executeSearch(for: "GoatTokens")
        XCTAssertFalse(vm.searchResults.isEmpty)
        client.failNextFileSearch = true
        await vm.executeSearch(for: "Nonexistent")
        XCTAssertTrue(vm.searchResults.isEmpty, "Failed search must not retain stale results from prior query")

        // Stale-response guard: clearing search while searchFiles is in-flight must NOT repopulate results
        client.pauseNextFileSearch()
        vm.searchQuery = "GoatTokens"
        let staleSearchTask = Task { await vm.executeSearch(for: "GoatTokens") }
        let pausedSearch = await client.waitUntilFileSearchPaused(timeoutMs: 2_000)
        XCTAssertTrue(pausedSearch)
        vm.searchQuery = ""
        vm.clearSearchResults()
        client.resumePausedFileSearch()
        await staleSearchTask.value
        XCTAssertTrue(vm.searchResults.isEmpty)
        XCTAssertFalse(vm.isSearching)
    }

    // MARK: - P0-8: Diff Comment-Fetch Isolation, Refresh + Queued Toggles & Stale loadFile Guard

    @MainActor
    func testDiffViewerIsolatesCommentsPreservesQueuedTogglesAcrossRefreshAndGuardsStaleLoadFile() async {
        let client = Wave7EControlledDevClient()
        client.failDiffReviewComments = true
        let vm = DiffViewerViewModel(threadID: "thr-ios-scaffold", client: client)

        await vm.load()
        // Diff file MUST still load even though review comments RPC threw!
        if case .loaded(let detail) = vm.fileState {
            XCTAssertEqual(detail.summary.path, "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift")
            XCTAssertFalse(detail.hunks.isEmpty)
        } else {
            XCTFail("Review comments failure must not fail diff file load; got \(vm.fileState)")
        }
        XCTAssertTrue(vm.reviewComments.isEmpty)
        XCTAssertNotNil(vm.commentsWarningMessage)

        // Refresh while overlapping toggleReviewed writes are queued MUST NOT drop accepted review writes!
        client.failDiffReviewComments = false
        client.pauseNextDiffToggleReviewed()
        let toggle1 = Task { await vm.toggleReviewed(path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift") }
        let togglePaused = await client.waitUntilDiffToggleReviewedPaused(timeoutMs: 2_000)
        XCTAssertTrue(togglePaused)

        let toggle2 = Task { await vm.toggleReviewed(path: "apps/mobile-ios/Generated/uniffi_bindings_dump.swift") }
        await Task.yield()

        // Concurrent refresh during queued writes
        await vm.load()

        client.resumePausedDiffToggleReviewed()
        _ = await (toggle1.value, toggle2.value)

        // Originally 1 reviewed (TerminalViewModel.swift); toggling GoatTokens + uniffi_bindings_dump => 3 reviewed
        XCTAssertEqual(vm.snapshot?.reviewedFiles, 3)
        XCTAssertEqual(vm.selectedFileDetail?.summary.reviewed, true)
        XCTAssertEqual(vm.reviewComments.count, 2, "Post-toggle detail reload must preserve review comments")

        // Stale loadFile started BEFORE toggleReviewed must NOT overwrite post-toggle reviewed state!
        client.pauseNextDiffFileLoad()
        let staleLoadFile = Task { await vm.loadFile(path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift") }
        let staleFilePaused = await client.waitUntilDiffFileLoadPaused(timeoutMs: 2_000)
        XCTAssertTrue(staleFilePaused)

        // Toggle GoatTokens back to unreviewed (false) while staleLoadFile (which read old state) is paused
        await vm.toggleReviewed(path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift")
        XCTAssertEqual(vm.selectedFileDetail?.summary.reviewed, false)

        client.resumePausedDiffFileLoad()
        await staleLoadFile.value
        XCTAssertEqual(vm.selectedFileDetail?.summary.reviewed, false, "Older loadFile must not overwrite post-toggle detail")

        // Stale-response guard: switching scope while an older file diff is in-flight drops the stale file
        client.pauseNextDiffFileLoad()
        let staleScopeFileTask = Task { await vm.loadFile(path: "apps/mobile-ios/Sources/Features/Terminal/TerminalViewModel.swift") }
        let filePaused = await client.waitUntilDiffFileLoadPaused(timeoutMs: 2_000)
        XCTAssertTrue(filePaused)

        await vm.selectScope(.staged)
        XCTAssertEqual(vm.selectedScope, .staged)
        XCTAssertEqual(vm.selectedFilePath, "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift")

        client.resumePausedDiffFileLoad()
        await staleScopeFileTask.value
        XCTAssertEqual(vm.selectedScope, .staged)
        XCTAssertEqual(vm.selectedFilePath, "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift")
    }

    @MainActor
    func testDiffViewerPreservesQueuedWritesAcrossScopeSwitchAndRecoversFromReplacementFetchFailure() async {
        let client = Wave7EControlledDevClient()
        let vm = DiffViewerViewModel(threadID: "thr-ios-scaffold", client: client)
        await vm.load()
        XCTAssertEqual(vm.snapshot?.reviewedFiles, 1)

        // 1) Switching to Staged while a Working Tree toggle is queued MUST still execute the queued write
        client.pauseNextDiffToggleReviewed()
        let t1 = Task { await vm.toggleReviewed(path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift") }
        let paused = await client.waitUntilDiffToggleReviewedPaused(timeoutMs: 2_000)
        XCTAssertTrue(paused)

        let t2 = Task { await vm.toggleReviewed(path: "apps/mobile-ios/Generated/uniffi_bindings_dump.swift") }
        let t2Queued = await waitUntil(timeoutMs: 2_000) { vm.pendingReviewToggleCount >= 1 }
        XCTAssertTrue(t2Queued, "Timed out waiting for second review toggle to enqueue before scope switch")

        await vm.selectScope(.staged)
        XCTAssertEqual(vm.selectedScope, .staged)

        client.resumePausedDiffToggleReviewed()
        _ = await (t1.value, t2.value)

        // Switching back to Working Tree observes all 3 reviewed files (zero dropped accepted writes)
        await vm.selectScope(.workingTree)
        XCTAssertEqual(vm.snapshot?.reviewedFiles, 3)

        // 2) If toggleReviewed invalidates an in-flight loadFile and replacement loadDiffFile fails,
        //    fileState transitions to retryable .failed instead of sticking in .loading forever!
        client.pauseNextDiffFileLoad()
        let inFlightLoad = Task { await vm.loadFile(path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift") }
        let loadPaused = await client.waitUntilDiffFileLoadPaused(timeoutMs: 2_000)
        XCTAssertTrue(loadPaused)
        XCTAssertEqual(vm.fileState, .loading)

        client.failNextDiffFileLoad = true
        await vm.toggleReviewed(path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift")
        client.resumePausedDiffFileLoad()
        await inFlightLoad.value

        if case .failed(let msg) = vm.fileState {
            XCTAssertTrue(msg.contains("Diff file reload failed"))
        } else {
            XCTFail("Expected retryable .failed state instead of stuck .loading; got \(vm.fileState)")
        }
    }

    // MARK: - P0-9: PR Action Feedback Tone, Human-Readable Labels, Cancellation Recovery & Detail Scoping

    @MainActor
    func testPullRequestsLabelsActionToneCancellationRecoveryAndLateActionScoping() async {
        // Human-readable labels (never "Timedout" or "Actionrequired")
        XCTAssertEqual(PrCheckConclusion.timedOut.displayLabel, "Timed out")
        XCTAssertEqual(PrCheckConclusion.actionRequired.displayLabel, "Action required")
        XCTAssertEqual(PrCheckConclusion.success.displayLabel, "Passed")
        XCTAssertEqual(PrCheckConclusion.failure.displayLabel, "Failed")
        XCTAssertEqual(PrCheckConclusion.pending.displayLabel, "Pending")
        XCTAssertEqual(PrCheckConclusion.cancelled.displayLabel, "Cancelled")
        XCTAssertEqual(PrCheckConclusion.skipped.displayLabel, "Skipped")
        XCTAssertEqual(PrCheckConclusion.neutral.displayLabel, "Neutral")

        let client = Wave7EControlledDevClient()
        let vm = PullRequestsViewModel(client: client)
        await vm.load()
        XCTAssertEqual(vm.lastKnownWatchedCount, 2)

        // Cancelled search load (A -> AB -> A) MUST NOT stick in .loading or claim lastExecutedSearchQuery == "6436"
        client.pauseNextPrListLoad()
        vm.searchQuery = "6436"
        let cancelledLoad = Task { await vm.load() }
        let listPaused = await client.waitUntilPrListLoadPaused(timeoutMs: 2_000)
        XCTAssertTrue(listPaused)
        XCTAssertEqual(vm.lastKnownWatchedCount, 2, "Watched count stays available while list is loading")
        cancelledLoad.cancel()
        client.resumePausedPrListLoad()
        await cancelledLoad.value
        XCTAssertNotEqual(vm.listState, .loading, "Cancelled load must restore previous loaded state, never stick loading")
        XCTAssertNotEqual(vm.lastExecutedSearchQuery, "6436", "Cancelled search must not mark query as executed")

        vm.searchQuery = ""
        await vm.load()
        await vm.openDetail(prID: "pr-6436")

        // Watch success uses .success tone (NEVER amber .warning!)
        await vm.toggleWatch(prID: "pr-6436", currentlyWatched: true)
        XCTAssertEqual(vm.actionMessageTone, .success)

        // Client-side validation failure uses .warning tone
        vm.reviewFeedbackDraft = "   "
        vm.requestChangesConfirmation()
        XCTAssertEqual(vm.actionMessageTone, .warning)

        // Late PR action completing after switching to another PR MUST NOT wipe the new PR's draft OR leak feedback banner!
        client.pauseNextPrAction()
        vm.reviewFeedbackDraft = "Request changes on 6436"
        vm.requestChangesConfirmation()
        let lateAction = Task { await vm.confirmPendingAction() }
        let actionPaused = await client.waitUntilPrActionPaused(timeoutMs: 2_000)
        XCTAssertTrue(actionPaused)

        await vm.openDetail(prID: "pr-6438")
        vm.reviewFeedbackDraft = "Draft for 6438"
        client.resumePausedPrAction()
        await lateAction.value
        XCTAssertEqual(vm.reviewFeedbackDraft, "Draft for 6438", "Late action on pr-6436 must not wipe pr-6438 draft")
        XCTAssertNil(vm.detailActionMessage, "Late feedback from pr-6436 must not display inside pr-6438 detail sheet")

        // Merge success uses .success tone and shows on its own PR detail sheet
        await vm.openDetail(prID: "pr-6436")
        vm.selectedMergeMethod = .squash
        vm.requestMergeConfirmation()
        await vm.confirmPendingAction()
        XCTAssertEqual(vm.actionMessageTone, .success)
        XCTAssertEqual(vm.detailActionMessage, "Updated PR #6436 (Merged).")

        // Stale-response guard: closing detail while openDetail is in-flight must NOT reopen detailState
        client.pauseNextPrDetailLoad()
        let staleDetailTask = Task { await vm.openDetail(prID: "pr-6437") }
        let detailPaused = await client.waitUntilPrDetailLoadPaused(timeoutMs: 2_000)
        XCTAssertTrue(detailPaused)
        vm.closeDetail()
        XCTAssertEqual(vm.detailState, .idle)
        XCTAssertNil(vm.selectedPrID)
        client.resumePausedPrDetailLoad()
        await staleDetailTask.value
        XCTAssertEqual(vm.detailState, .idle)
        XCTAssertNil(vm.selectedPrID)
    }

    // MARK: - Monotonic Bounded Test Sync Helper (avoids Foundation Date.>= on macOS 27 SwiftPM)

    @MainActor
    private func waitUntil(timeoutMs: UInt64, condition: () -> Bool) async -> Bool {
        let deadlineNs = DispatchTime.now().uptimeNanoseconds &+ (timeoutMs &* 1_000_000)
        while !condition() {
            if DispatchTime.now().uptimeNanoseconds >= deadlineNs {
                return false
            }
            await Task.yield()
        }
        return true
    }
}

// MARK: - Deterministic Monotonic Bounded Async Gate Client for Concurrency & Fault-Injection Tests

private final class AsyncPauseGate: @unchecked Sendable {
    private let lock = NSLock()
    private var shouldPause = false
    private var isPaused = false
    private var resumeEarly = false
    private var pauseContinuation: CheckedContinuation<Void, Never>?

    func arm() {
        lock.withLock {
            shouldPause = true
            isPaused = false
            resumeEarly = false
        }
    }

    func pauseIfArmed() async {
        let active = lock.withLock { () -> Bool in
            if shouldPause {
                shouldPause = false
                return true
            }
            return false
        }
        guard active else { return }
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            let resumeNow = lock.withLock { () -> Bool in
                if resumeEarly {
                    resumeEarly = false
                    isPaused = false
                    return true
                }
                isPaused = true
                pauseContinuation = cont
                return false
            }
            if resumeNow {
                cont.resume()
            }
        }
    }

    func waitUntilPaused(timeoutMs: UInt64) async -> Bool {
        let deadlineNs = DispatchTime.now().uptimeNanoseconds &+ (timeoutMs &* 1_000_000)
        while true {
            if lock.withLock({ isPaused }) {
                return true
            }
            if DispatchTime.now().uptimeNanoseconds >= deadlineNs {
                return false
            }
            await Task.yield()
        }
    }

    func resume() {
        let cont = lock.withLock { () -> CheckedContinuation<Void, Never>? in
            if let current = pauseContinuation {
                pauseContinuation = nil
                isPaused = false
                return current
            }
            resumeEarly = true
            return nil
        }
        cont?.resume()
    }
}

private final class Wave7EControlledDevClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private let inner = PreviewGoatCoreClient()
    private let terminalInputGate = AsyncPauseGate()
    private let terminalClearGate = AsyncPauseGate()
    private let filePreviewGate = AsyncPauseGate()
    private let fileSearchGate = AsyncPauseGate()
    private let diffFileGate = AsyncPauseGate()
    private let diffToggleReviewedGate = AsyncPauseGate()
    private let prListGate = AsyncPauseGate()
    private let prDetailGate = AsyncPauseGate()
    private let prActionGate = AsyncPauseGate()

    private var _recordedTerminalInputs: [String] = []
    private var _failDiffReviewComments = false
    private var _failNextDiffFileLoad = false
    private var _failNextTerminalInput = false
    private var _failNextFileSearch = false

    var recordedTerminalInputs: [String] {
        lock.withLock { _recordedTerminalInputs }
    }

    var failDiffReviewComments: Bool {
        get { lock.withLock { _failDiffReviewComments } }
        set { lock.withLock { _failDiffReviewComments = newValue } }
    }

    var failNextDiffFileLoad: Bool {
        get { lock.withLock { _failNextDiffFileLoad } }
        set { lock.withLock { _failNextDiffFileLoad = newValue } }
    }

    var failNextTerminalInput: Bool {
        get { lock.withLock { _failNextTerminalInput } }
        set { lock.withLock { _failNextTerminalInput = newValue } }
    }

    var failNextFileSearch: Bool {
        get { lock.withLock { _failNextFileSearch } }
        set { lock.withLock { _failNextFileSearch = newValue } }
    }

    func pauseNextTerminalInput() { terminalInputGate.arm() }
    func waitUntilTerminalInputPaused(timeoutMs: UInt64) async -> Bool { await terminalInputGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedTerminalInput() { terminalInputGate.resume() }

    func pauseNextTerminalClear() { terminalClearGate.arm() }
    func waitUntilTerminalClearPaused(timeoutMs: UInt64) async -> Bool { await terminalClearGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedTerminalClear() { terminalClearGate.resume() }

    func pauseNextFilePreview() { filePreviewGate.arm() }
    func waitUntilFilePreviewPaused(timeoutMs: UInt64) async -> Bool { await filePreviewGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedFilePreview() { filePreviewGate.resume() }

    func pauseNextFileSearch() { fileSearchGate.arm() }
    func waitUntilFileSearchPaused(timeoutMs: UInt64) async -> Bool { await fileSearchGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedFileSearch() { fileSearchGate.resume() }

    func pauseNextDiffFileLoad() { diffFileGate.arm() }
    func waitUntilDiffFileLoadPaused(timeoutMs: UInt64) async -> Bool { await diffFileGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedDiffFileLoad() { diffFileGate.resume() }

    func pauseNextDiffToggleReviewed() { diffToggleReviewedGate.arm() }
    func waitUntilDiffToggleReviewedPaused(timeoutMs: UInt64) async -> Bool { await diffToggleReviewedGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedDiffToggleReviewed() { diffToggleReviewedGate.resume() }

    func pauseNextPrListLoad() { prListGate.arm() }
    func waitUntilPrListLoadPaused(timeoutMs: UInt64) async -> Bool { await prListGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedPrListLoad() { prListGate.resume() }

    func pauseNextPrDetailLoad() { prDetailGate.arm() }
    func waitUntilPrDetailLoadPaused(timeoutMs: UInt64) async -> Bool { await prDetailGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedPrDetailLoad() { prDetailGate.resume() }

    func pauseNextPrAction() { prActionGate.arm() }
    func waitUntilPrActionPaused(timeoutMs: UInt64) async -> Bool { await prActionGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedPrAction() { prActionGate.resume() }

    func installMultiPageFile(path: String, totalLines: Int) {
        let lines = (1...totalLines).map { FileLineItem(lineNumber: $0, text: "line \($0)") }
        let meta = FilePreviewMetaItem(
            path: path,
            totalBytes: UInt64(totalLines * 12),
            totalLines: totalLines,
            isBinary: false,
            truncated: totalLines > 200
        )
        let slice = FileLineSliceItem(
            path: path,
            startLine: 1,
            endLine: totalLines,
            totalLines: totalLines,
            isBinary: false,
            hasMore: false,
            lines: lines
        )
        inner.lock.withLock {
            inner.devSurfaces.filePreviews[path] = FilePreviewResult(meta: meta, slice: slice, syntaxHint: "text")
        }
    }

    // MARK: - Forwarding + Gated Overrides

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { try await inner.loadWorkspaceSnapshot() }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await inner.selectMachine(id: id) }
    func reconnectMachine(id: String) async throws -> MachineSummary { try await inner.reconnectMachine(id: id) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await inner.removeMachine(id: id) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await inner.pairMachine(input: input) }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        try await inner.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID)
    }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await inner.searchThreads(query: query) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        try await inner.setThreadPinned(threadID: threadID, isPinned: isPinned)
    }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        try await inner.setThreadArchived(threadID: threadID, isArchived: isArchived)
    }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        try await inner.resolveDecision(decisionID: decisionID, action: action)
    }
    func answerDecision(decisionID: String, answer: String) async throws {
        try await inner.answerDecision(decisionID: decisionID, answer: answer)
    }
    func snoozeInboxItem(itemID: String, durationLabel: String) async throws {
        try await inner.snoozeInboxItem(itemID: itemID, durationLabel: durationLabel)
    }
    func unsnoozeInboxItem(itemID: String) async throws { try await inner.unsnoozeInboxItem(itemID: itemID) }
    func markInboxItemRead(itemID: String) async throws { try await inner.markInboxItemRead(itemID: itemID) }
    func markAllInboxRead() async throws { try await inner.markAllInboxRead() }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        try await inner.loadThreadDetail(threadID: threadID, machineID: machineID)
    }
    func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        try await inner.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration)
    }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await inner.stopThreadRun(threadID: threadID) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration {
        try await inner.updateComposerConfiguration(threadID: threadID, configuration: configuration)
    }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry {
        try await inner.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments)
    }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        try await inner.retryOutboxMessage(entryID: entryID)
    }
    func cancelOutboxMessage(entryID: String) async throws { try await inner.cancelOutboxMessage(entryID: entryID) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot {
        try await inner.loadLibrarySettings(identity: identity)
    }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
        try await inner.updateNotificationPrivacy(mode)
    }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference {
        try await inner.updateAppearancePreference(preference)
    }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try await inner.clearVolatileCache() }

    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot {
        try await inner.loadDiffSnapshot(threadID: threadID, scope: scope)
    }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail {
        let shouldFail = lock.withLock { () -> Bool in
            if _failNextDiffFileLoad {
                _failNextDiffFileLoad = false
                return true
            }
            return false
        }
        if shouldFail {
            throw GoatCoreError.rpcFailure(message: "Diff file reload failed")
        }
        let result = try await inner.loadDiffFile(threadID: threadID, scope: scope, path: path)
        await diffFileGate.pauseIfArmed()
        return result
    }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool {
        await diffToggleReviewedGate.pauseIfArmed()
        return try await inner.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path)
    }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] {
        if failDiffReviewComments {
            throw GoatCoreError.rpcFailure(message: "Review comment service unreachable")
        }
        return try await inner.loadDiffReviewComments(threadID: threadID, path: path)
    }

    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot {
        try await inner.loadFilesSnapshot(threadID: threadID, dirPath: dirPath)
    }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        try await inner.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded)
    }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult {
        await filePreviewGate.pauseIfArmed()
        return try await inner.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine)
    }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        await fileSearchGate.pauseIfArmed()
        let shouldFail = lock.withLock { () -> Bool in
            if _failNextFileSearch {
                _failNextFileSearch = false
                return true
            }
            return false
        }
        if shouldFail {
            throw GoatCoreError.rpcFailure(message: "File search backend unavailable")
        }
        return try await inner.searchFiles(threadID: threadID, query: query, limit: limit)
    }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot {
        try await inner.invalidateFilePath(threadID: threadID, path: path)
    }

    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
        try await inner.loadTerminalSnapshot(threadID: threadID)
    }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        try await inner.selectTerminalSession(sessionID: sessionID)
    }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem {
        try await inner.createTerminalSession(threadID: threadID, cwd: cwd, title: title)
    }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem {
        await terminalInputGate.pauseIfArmed()
        let shouldFail = lock.withLock { () -> Bool in
            if _failNextTerminalInput {
                _failNextTerminalInput = false
                return true
            }
            return false
        }
        if shouldFail {
            throw GoatCoreError.rpcFailure(message: "Terminal write failed")
        }
        lock.withLock { _recordedTerminalInputs.append(input) }
        return try await inner.sendTerminalInput(sessionID: sessionID, input: input)
    }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem {
        await terminalClearGate.pauseIfArmed()
        return try await inner.clearTerminalScrollback(sessionID: sessionID)
    }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
        try await inner.reconnectTerminalSession(sessionID: sessionID)
    }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        try await inner.closeTerminalSession(sessionID: sessionID)
    }

    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot {
        await prListGate.pauseIfArmed()
        return try await inner.loadPullRequests(filter: filter)
    }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem {
        await prDetailGate.pauseIfArmed()
        return try await inner.loadPullRequestDetail(prID: prID)
    }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem {
        try await inner.setPullRequestWatched(prID: prID, watched: watched)
    }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem {
        await prActionGate.pauseIfArmed()
        return try await inner.performPullRequestAction(prID: prID, action: action)
    }
}

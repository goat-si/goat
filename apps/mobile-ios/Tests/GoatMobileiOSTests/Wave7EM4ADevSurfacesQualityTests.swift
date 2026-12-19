import Dispatch
import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class Wave7EM4ADevSurfacesQualityTests: XCTestCase {
    // Terminal writes and clear operations stay ordered across suspension points.
    @MainActor
    func testReconnectWriteFailurePreservesQueuedOrderUntilRetry() async {
        let client = Wave7EControlledDevClient()
        client.prepareReconnectingTerminal()
        let vm = TerminalViewModel(client: client)
        await vm.loadRoute()
        _ = await vm.writeTerminal("first")
        client.failNextTerminalInput = true
        await vm.reconnectActiveSession()
        XCTAssertEqual(vm.pendingInputCount, 1)
        _ = await vm.writeTerminal("second")
        XCTAssertEqual(vm.pendingInputCount, 2)
        XCTAssertTrue(client.recordedTerminalInputs.isEmpty)
        await vm.reconnectActiveSession()
        XCTAssertEqual(client.recordedTerminalInputs, ["first", "second"])
        XCTAssertEqual(vm.pendingInputCount, 0)
    }

    @MainActor
    func testClosingTerminalClearsItsQueuedInput() async {
        let client = Wave7EControlledDevClient()
        client.prepareReconnectingTerminal()
        let vm = TerminalViewModel(client: client)
        await vm.loadRoute()
        _ = await vm.writeTerminal("pending")
        XCTAssertEqual(vm.queuedReconnectInputCount, 1)
        await vm.closeTerminal()
        XCTAssertEqual(vm.pendingInputCount, 0)
    }

    @MainActor
    func testTerminalSerializesInputAndClear() async {
        let client = Wave7EControlledDevClient()
        let vm = TerminalViewModel(threadID: "thr-ios-scaffold", client: client)
        await vm.loadRoute()
        _ = await vm.writeTerminal("\r")
        client.pauseNextTerminalInput()
        let first = Task { await vm.writeTerminal("\u{1B}[A") }
        let inputPaused = await client.waitUntilTerminalInputPaused(timeoutMs: 2_000)
        XCTAssertTrue(inputPaused)
        let second = Task { await vm.writeTerminal("\u{1B}[B") }
        let firstQueued = await waitUntil(timeoutMs: 2_000) { vm.pendingInputCount >= 1 }
        XCTAssertTrue(firstQueued)
        let third = Task { await vm.writeTerminal("\u{03}") }
        let secondQueued = await waitUntil(timeoutMs: 2_000) { vm.pendingInputCount >= 2 }
        XCTAssertTrue(secondQueued)
        client.resumePausedTerminalInput()
        _ = await (first.value, second.value, third.value)
        XCTAssertEqual(client.recordedTerminalInputs, ["\r", "\u{1B}[A", "\u{1B}[B", "\u{03}"])
        XCTAssertFalse(vm.isSendingInput)

        vm.pendingModifier.toggle(.ctrl)
        _ = await vm.writeTerminal("한", applyingModifier: false)
        _ = await vm.writeTerminal("c")
        XCTAssertEqual(Array(client.recordedTerminalInputs.suffix(2)), ["한", "\u{03}"])
        XCTAssertNil(vm.pendingModifier.pending)

        client.pauseNextTerminalInput()
        let write = Task { await vm.writeTerminal("echo hello") }
        let writePaused = await client.waitUntilTerminalInputPaused(timeoutMs: 2_000)
        XCTAssertTrue(writePaused)
        let clear = Task { await vm.clearScrollback() }
        await Task.yield()
        client.resumePausedTerminalInput()
        _ = await (write.value, clear.value)
        XCTAssertEqual(vm.activeSession?.outputLines.count, 0)

        client.pauseNextTerminalClear()
        let firstClear = Task { await vm.clearScrollback() }
        let clearPaused = await client.waitUntilTerminalClearPaused(timeoutMs: 2_000)
        XCTAssertTrue(clearPaused)
        let laterWrite = Task { await vm.writeTerminal("pwd") }
        let laterQueued = await waitUntil(timeoutMs: 2_000) { vm.pendingInputCount >= 1 }
        XCTAssertTrue(laterQueued)
        client.resumePausedTerminalClear()
        _ = await (firstClear.value, laterWrite.value)
        XCTAssertEqual(vm.activeSession?.outputLines.count, 2)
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

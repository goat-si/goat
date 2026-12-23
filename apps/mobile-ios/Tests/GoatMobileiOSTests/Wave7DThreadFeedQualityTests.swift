import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

private struct Wave7DBiometricAuthorizer: BiometricApprovalAuthorizer {
    let outcome: BiometricAuthorizationOutcome
    func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome { outcome }
}

/// Custom controllable client for testing Wave 7D concurrency, refresh failures, and duplicate-ID races.
private final class Wave7DControlledCoreClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private let inner: PreviewGoatCoreClient
    var failLoadThreadDetailAfterCount: Int?
    var failNextSendError: GoatCoreError?
    var loadThreadDetailCallCount: Int = 0
    var resolveDecisionCallCount: Int = 0
    var answerDecisionCallCount: Int = 0
    var fixedSentMessageID: String?

    private var pauseNextResolve = false
    private var pauseNextAnswer = false
    private var pauseNextSend = false
    private var pauseNextLoad = false
    private var gate: CheckedContinuation<Void, Never>?
    private var pausedWaiter: CheckedContinuation<Void, Never>?
    private var isPaused = false
    private var resumeEarly = false
    private var loadGate: CheckedContinuation<Void, Never>?
    private var loadPausedWaiter: CheckedContinuation<Void, Never>?
    private var isLoadPaused = false
    private var resumeLoadEarly = false
    /// A message that only the paused load returns.
    var pausedLoadMessageID: String?

    init(messagesByThreadID: [String: [ThreadMessageItem]]? = nil) {
        if let custom = messagesByThreadID {
            self.inner = PreviewGoatCoreClient(
                snapshot: TestGoatCoreClient.sampleSnapshot,
                page2Threads: [],
                messagesByThreadID: custom
            )
        } else {
            self.inner = PreviewGoatCoreClient()
        }
    }

    /// Sends need the thread's preview questions settled (a pending question hides the composer).
    func settlingPendingQuestions() -> Wave7DControlledCoreClient {
        inner.settlingPendingQuestions()
        return self
    }

    func armPauseOnNextResolve() { lock.withLock { pauseNextResolve = true } }
    func armPauseOnNextAnswer() { lock.withLock { pauseNextAnswer = true } }
    func armPauseOnNextSend() { lock.withLock { pauseNextSend = true } }
    func armPauseOnNextLoad() { lock.withLock { pauseNextLoad = true } }

    func waitUntilLoadPaused() async {
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            let already = lock.withLock { () -> Bool in
                if isLoadPaused { return true }
                loadPausedWaiter = cont
                return false
            }
            if already { cont.resume() }
        }
    }

    func resumePausedLoad() {
        let cont = lock.withLock { () -> CheckedContinuation<Void, Never>? in
            if let g = loadGate {
                loadGate = nil
                isLoadPaused = false
                return g
            }
            resumeLoadEarly = true
            return nil
        }
        cont?.resume()
    }

    /// A call that never comes ends the wait with a failure instead of holding the whole run.
    func waitUntilPaused(line: UInt = #line) async {
        let limit = Task {
            try await Task.sleep(for: .seconds(30))  // discipline-allow: test-fixed-sleep the limit of a wait that has no other end
            let waiter = self.lock.withLock { () -> CheckedContinuation<Void, Never>? in
                defer { self.pausedWaiter = nil }
                return self.pausedWaiter
            }
            guard let waiter else { return }
            XCTFail("The call that was to be held never reached the client", line: line)
            waiter.resume()
        }
        defer { limit.cancel() }
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            let already = lock.withLock { () -> Bool in
                if isPaused { return true }
                pausedWaiter = cont
                return false
            }
            if already { cont.resume() }
        }
    }

    func resumePausedCall() {
        let cont = lock.withLock { () -> CheckedContinuation<Void, Never>? in
            if let g = gate {
                gate = nil
                isPaused = false
                return g
            }
            resumeEarly = true
            return nil
        }
        cont?.resume()
    }

    private func pauseAtGate() async {
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            let (immediate, waiter) = lock.withLock { () -> (Bool, CheckedContinuation<Void, Never>?) in
                let w = pausedWaiter
                pausedWaiter = nil
                if resumeEarly {
                    resumeEarly = false
                    isPaused = false
                    return (true, w)
                }
                isPaused = true
                gate = cont
                return (false, w)
            }
            waiter?.resume()
            if immediate { cont.resume() }
        }
    }

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { try await inner.loadWorkspaceSnapshot() }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await inner.selectMachine(id: id) }
    func reconnectMachine(id: String) async throws -> MachineSummary { try await inner.reconnectMachine(id: id) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await inner.removeMachine(id: id) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await inner.pairMachine(input: input) }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { try await inner.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID) }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await inner.searchThreads(query: query) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try await inner.setThreadPinned(threadID: threadID, isPinned: isPinned) }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try await inner.setThreadArchived(threadID: threadID, isArchived: isArchived) }

    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        let shouldPause = lock.withLock { () -> Bool in
            resolveDecisionCallCount += 1
            if pauseNextResolve {
                pauseNextResolve = false
                return true
            }
            return false
        }
        if shouldPause { await pauseAtGate() }
        try await inner.resolveDecision(decisionID: decisionID, action: action)
    }

    func answerDecision(decisionID: String, answer: String) async throws {
        let shouldPause = lock.withLock { () -> Bool in
            answerDecisionCallCount += 1
            if pauseNextAnswer {
                pauseNextAnswer = false
                return true
            }
            return false
        }
        if shouldPause { await pauseAtGate() }
        try await inner.answerDecision(decisionID: decisionID, answer: answer)
    }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        let (shouldPause, shouldFail) = lock.withLock { () -> (Bool, Bool) in
            loadThreadDetailCallCount += 1
            let p = pauseNextLoad
            if pauseNextLoad { pauseNextLoad = false }
            let f = failLoadThreadDetailAfterCount.map { loadThreadDetailCallCount > $0 } ?? false
            return (p, f)
        }
        if shouldPause {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                let (immediate, waiter) = lock.withLock { () -> (Bool, CheckedContinuation<Void, Never>?) in
                    let w = loadPausedWaiter
                    loadPausedWaiter = nil
                    if resumeLoadEarly {
                        resumeLoadEarly = false
                        isLoadPaused = false
                        return (true, w)
                    }
                    isLoadPaused = true
                    loadGate = cont
                    return (false, w)
                }
                waiter?.resume()
                if immediate { cont.resume() }
            }
        }
        if shouldFail {
            throw GoatCoreError.rpcFailure(message: "Transient post-mutation refresh failure")
        }
        let detail = try await inner.loadThreadDetail(threadID: threadID, machineID: machineID)
        guard shouldPause, let id = lock.withLock({ pausedLoadMessageID }) else { return detail }
        let only = ThreadMessageItem(
            id: id, role: .assistant, authorLabel: "", body: "Only in the paused load", timestampLabel: "Now", isStreaming: false
        )
        return ThreadDetailSnapshot(
            summary: detail.summary, messages: detail.messages + [only], activeModelLabel: detail.activeModelLabel,
            composerConfig: detail.composerConfig, availableModels: detail.availableModels, autocompleteItems: detail.autocompleteItems,
            outboxEntries: detail.outboxEntries, isStreamingActive: detail.isStreamingActive, isMachineOffline: detail.isMachineOffline
        )
    }

    func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        let shouldPause = lock.withLock { () -> Bool in
            if pauseNextSend {
                pauseNextSend = false
                return true
            }
            return false
        }
        if shouldPause { await pauseAtGate() }
        if let err = lock.withLock({ () -> GoatCoreError? in
            let e = failNextSendError
            failNextSendError = nil
            return e
        }) {
            throw err
        }
        let msg = try await inner.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration)
        if let fixed = lock.withLock({ fixedSentMessageID }) {
            return ThreadMessageItem(
                id: fixed,
                role: msg.role,
                authorLabel: msg.authorLabel,
                body: msg.body,
                timestampLabel: msg.timestampLabel,
                isStreaming: false
            )
        }
        return msg
    }

    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await inner.stopThreadRun(threadID: threadID) }
    func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode) async throws -> ComposerDispatchResult {
        ComposerDispatchResult(message: try await sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration), runState: .idle)
    }
    func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot { try await inner.resumeThread(threadID: threadID) }
    func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary { try await inner.startSideChat(threadID: threadID, prompt: prompt) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try await inner.updateComposerConfiguration(threadID: threadID, configuration: configuration) }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try await inner.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { try await inner.retryOutboxMessage(entryID: entryID) }
    func cancelOutboxMessage(entryID: String) async throws { try await inner.cancelOutboxMessage(entryID: entryID) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try await inner.loadLibrarySettings(identity: identity) }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try await inner.updateNotificationPrivacy(mode) }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try await inner.updateAppearancePreference(preference) }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try await inner.clearVolatileCache() }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try await inner.loadDiffSnapshot(threadID: threadID, scope: scope) }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try await inner.loadDiffFile(threadID: threadID, scope: scope, path: path) }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try await inner.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path) }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try await inner.loadDiffReviewComments(threadID: threadID, path: path) }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try await inner.loadFilesSnapshot(threadID: threadID, dirPath: dirPath) }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await inner.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded) }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try await inner.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine) }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await inner.searchFiles(threadID: threadID, query: query, limit: limit) }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try await inner.invalidateFilePath(threadID: threadID, path: path) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try await inner.loadTerminalSnapshot(threadID: threadID) }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await inner.selectTerminalSession(sessionID: sessionID) }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try await inner.createTerminalSession(threadID: threadID, cwd: cwd, title: title) }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try await inner.sendTerminalInput(sessionID: sessionID, input: input) }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try await inner.clearTerminalScrollback(sessionID: sessionID) }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try await inner.reconnectTerminalSession(sessionID: sessionID) }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await inner.closeTerminalSession(sessionID: sessionID) }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try await inner.loadPullRequests(filter: filter) }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try await inner.loadPullRequestDetail(prID: prID) }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try await inner.setPullRequestWatched(prID: prID, watched: watched) }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try await inner.performPullRequestAction(prID: prID, action: action) }
}

final class Wave7DThreadFeedQualityTests: XCTestCase {
    // MARK: - P0-1: Surface Decision Tree & PHIL-01

    func testP01SurfaceDecisionTreeMapsUserToBubbleAndAssistantSystemToolToFlatCanvas() {
        XCTAssertEqual(ThreadMessageSurfaceTier.tier(for: .user), .l2UserBubble)
        XCTAssertEqual(ThreadMessageSurfaceTier.tier(for: .assistant), .l1FlatCanvas)
        XCTAssertEqual(ThreadMessageSurfaceTier.tier(for: .system), .l1FlatCanvas)
        XCTAssertEqual(ThreadMessageSurfaceTier.tier(for: .tool), .l1FlatCanvas)
    }

    // MARK: - P0-2: Memoized Markdown, Incremental Streaming & Inline Markdown

    @MainActor
    func testP02MarkdownCacheHitsAndIncrementalStreamingAvoidsReparsingCompletedPrefix() {
        MarkdownBlockParser.resetCacheForTesting()

        let doc = "## Heading\n\nFirst paragraph.\n\nSecond paragraph."
        let first = MarkdownBlockParser.parseCached(doc)
        let afterFirst = MarkdownBlockParser.cacheStats()
        let second = MarkdownBlockParser.parseCached(doc)
        let afterSecond = MarkdownBlockParser.cacheStats()

        XCTAssertEqual(first, second)
        XCTAssertEqual(afterFirst.misses, 1)
        XCTAssertEqual(afterSecond.hits, afterFirst.hits + 1)
        XCTAssertEqual(afterSecond.misses, afterFirst.misses)

        // Incremental streaming store: appending 40 tokens to paragraph 3 never reparses paragraphs 1-2
        let tail = ThreadStreamingTailStore()
        tail.reset(messageID: "msg-stream", initialText: "## Title\n\nCompleted intro.\n\nActive")
        let statsBeforeTokens = MarkdownBlockParser.cacheStats()
        let initialCommittedPrefixIDs = Array(tail.renderedBlocks.prefix(2).map(\.id))

        for i in 0..<40 {
            tail.appendChunk(" token\(i)")
        }
        let statsAfterTokens = MarkdownBlockParser.cacheStats()
        let finalCommittedPrefixIDs = Array(tail.renderedBlocks.prefix(2).map(\.id))

        XCTAssertEqual(
            statsAfterTokens.misses,
            statsBeforeTokens.misses,
            "Streaming tokens inside trailing block must never trigger prefix cache misses"
        )
        XCTAssertEqual(
            initialCommittedPrefixIDs,
            finalCommittedPrefixIDs,
            "Completed prefix block IDs must remain invariant across streaming chunks (RENDER-STABILITY-01)"
        )
        XCTAssertEqual(tail.renderedBlocks.count, 3)
    }

    func testP02InlineMarkdownParsesBoldItalicCodeDoubleTildeLinksBareURLsThreadRefsAndNewlines() {
        let input = """
        **Bold** *italic* ***both*** `inline_code` ~~strike~~ ~50ms~ snake_case_var
        See [Swift](https://en.wikipedia.org/wiki/Swift_(programming_language)) and (https://example.com/docs).
        Also [Audit-N2](goat-thread://v1/thr_bc22) and bare goat-thread://v1/thr_999.
        Block [xss](javascript:alert(1)) safely.
        """
        let spans = InlineMarkdownParser.parse(input)

        XCTAssertTrue(spans.contains(.bold("Bold")))
        XCTAssertTrue(spans.contains(.italic("italic")))
        XCTAssertTrue(spans.contains(.boldItalic("both")))
        XCTAssertTrue(spans.contains(.inlineCode("inline_code")))
        XCTAssertTrue(spans.contains(.strikethrough("strike")))

        // singleTilde: false & intraword underscores preserved verbatim
        let plainCombined = spans.compactMap { span -> String? in
            if case .text(let t) = span { return t }
            return nil
        }.joined()
        XCTAssertTrue(plainCombined.contains("~50ms~"), "Single tilde must remain literal (singleTilde: false)")
        XCTAssertTrue(plainCombined.contains("snake_case_var"), "Intraword underscores must not italicize")
        XCTAssertTrue(plainCombined.contains("\n"), "Single line breaks must be preserved")

        // Balanced parens in markdown link URL
        XCTAssertTrue(
            spans.contains(.link(label: "Swift", urlString: "https://en.wikipedia.org/wiki/Swift_(programming_language)"))
        )

        // Bare URL inside parens strips trailing unbalanced ')' and '.' (zero orphan parens)
        XCTAssertTrue(
            spans.contains(.link(label: "https://example.com/docs", urlString: "https://example.com/docs"))
        )
        XCTAssertTrue(plainCombined.contains(")."), "Trailing paren + period must stay in plain ink")

        // Neutral monochrome thread references (INLINE-THREAD-REF-01)
        XCTAssertTrue(spans.contains(.threadReference(label: "Audit-N2", urlString: "goat-thread://v1/thr_bc22")))
        XCTAssertTrue(spans.contains(.threadReference(label: "thr_999", urlString: "goat-thread://v1/thr_999")))

        // Unsafe javascript: scheme must never produce a clickable link span
        let hasJSLink = spans.contains { span in
            if case .link(_, let url) = span { return url.lowercased().hasPrefix("javascript:") }
            return false
        }
        XCTAssertFalse(hasJSLink)

        // Verify AttributedString styling: web links are focus+underlined+clickable, thread refs are monochrome+non-underlined+clickable
        let attr = ThreadInlineMarkdownRenderer.attributedString(for: input, palette: .light)
        var foundWebLink = false
        var foundThreadRef = false
        for run in attr.runs {
            if let url = run.link {
                if url.scheme == "https" {
                    foundWebLink = true
                    XCTAssertEqual(run.underlineStyle, .single)
                    XCTAssertEqual(run.foregroundColor, GoatColorPalette.light.focus.color)
                } else if url.scheme == "goat-thread" {
                    foundThreadRef = true
                    XCTAssertNil(run.underlineStyle, "INLINE-THREAD-REF-01 chips must not be underlined blue links")
                    XCTAssertEqual(run.foregroundColor, GoatColorPalette.light.foreground.color)
                    XCTAssertEqual(run.backgroundColor, GoatColorPalette.light.groupedCard.color)
                }
            }
        }
        XCTAssertTrue(foundWebLink)
        XCTAssertTrue(foundThreadRef)
    }

    // MARK: - P0-4: Streaming state bugs

    @MainActor
    func testP04StreamingChunksIncrementUnreadOncePerMessageNotPerToken() async {
        let client = Wave7DControlledCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()

        vm.updateScrollPinnedToBottom(false)
        for i in 0..<25 {
            vm.appendStreamingChunk(" tok\(i)", for: "msg-3")
        }
        XCTAssertEqual(
            vm.scrollState.unreadWhileDetachedCount,
            1,
            "Detached unread counter must increment once per message, not once per token chunk"
        )

        // A second distinct streaming message while still detached increments to 2 (still once per message)
        for i in 0..<10 {
            vm.appendStreamingChunk(" next\(i)", for: "msg-4")
        }
        XCTAssertEqual(vm.scrollState.unreadWhileDetachedCount, 2)
    }

    @MainActor
    func testP04StartingStreamTailPreservesExistingNonEmptyMessageBody() async {
        let client = Wave7DControlledCoreClient(messagesByThreadID: [
            "thr-ios-scaffold": [
                ThreadMessageItem(
                    id: "msg-existing",
                    role: .assistant,
                    authorLabel: "GOAT",
                    body: "Initial prefix.",
                    timestampLabel: "12:00",
                    isStreaming: false
                ),
            ],
        ])
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()

        vm.appendStreamingChunk(" Appended tail.", for: "msg-existing")
        XCTAssertEqual(vm.streamingTailText, "Initial prefix. Appended tail.")
    }

    @MainActor
    func testP04FinalizeStreamingTailClearsIsStreamingEvenWhenEmptyOrCancelled() async {
        let client = Wave7DControlledCoreClient(messagesByThreadID: [
            "thr-ios-scaffold": [
                ThreadMessageItem(
                    id: "msg-empty-stream",
                    role: .assistant,
                    authorLabel: "GOAT",
                    body: "",
                    timestampLabel: "12:00",
                    isStreaming: true
                ),
            ],
        ])
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()

        XCTAssertEqual(vm.streamingTailMessageID, "msg-empty-stream")
        XCTAssertTrue(vm.isStreamingActive)

        vm.finalizeStreamingTail()
        XCTAssertNil(vm.streamingTailMessageID)
        XCTAssertFalse(vm.isStreamingActive)
        XCTAssertEqual(vm.messages.first?.isStreaming, false)
    }

    // MARK: - P0-5: Inline approval/ask silent refresh & double-submit guards

    @MainActor
    func testP05InlineApprovalRefreshFailurePreservesLoadedFeedAndGuardsDoubleSubmit() async {
        let client = Wave7DControlledCoreClient()
        let vm = ThreadDetailViewModel(
            threadID: "thr-keychain",
            machineID: "mac-studio",
            client: client,
            biometricAuthorizer: Wave7DBiometricAuthorizer(outcome: .authorized)
        )
        await vm.load()
        XCTAssertTrue(vm.isDetailLoaded)

        // Pause resolveDecision to test concurrent double-submit guard
        client.armPauseOnNextResolve()
        // Allow the initial load (1), fail the post-mutation refresh (2); thread approvals take no biometric step.
        client.failLoadThreadDetailAfterCount = 1

        let first = Task { @MainActor in
            await vm.resolveInlineApproval(decisionID: "dec-1", action: .approve)
        }
        await client.waitUntilPaused()
        XCTAssertTrue(vm.inFlightDecisionIDs.contains("dec-1"))
        // Second tap while first is in flight must be ignored
        await vm.resolveInlineApproval(decisionID: "dec-1", action: .approve)
        client.resumePausedCall()
        await first.value

        XCTAssertFalse(vm.inFlightDecisionIDs.contains("dec-1"))
        XCTAssertEqual(client.resolveDecisionCallCount, 1, "In-flight guard must block duplicate approval RPC")
        XCTAssertTrue(vm.isDetailLoaded, "Post-mutation refresh failure must NEVER wipe loaded feed to .failed")
        XCTAssertFalse(vm.messages.isEmpty)
        XCTAssertEqual(vm.messages.first?.inlineApproval?.resolutionLabel, "Approved")
    }

    @MainActor
    func testP05InlineAskRefreshFailurePreservesLoadedFeedAndGuardsDoubleSubmit() async {
        let client = Wave7DControlledCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()
        XCTAssertTrue(vm.isDetailLoaded)

        client.armPauseOnNextAnswer()
        // Allow initial load (1), fail post-mutation refresh (2)
        client.failLoadThreadDetailAfterCount = 1

        let first = Task { @MainActor in
            await vm.answerInlineAsk(decisionID: "dec-ask-2", answer: "Grouped by project")
        }
        await client.waitUntilPaused()
        XCTAssertTrue(vm.inFlightDecisionIDs.contains("dec-ask-2"))
        await vm.answerInlineAsk(decisionID: "dec-ask-2", answer: "Grouped by project")
        client.resumePausedCall()
        await first.value

        XCTAssertFalse(vm.inFlightDecisionIDs.contains("dec-ask-2"))
        XCTAssertEqual(client.answerDecisionCallCount, 1, "In-flight guard must block duplicate ask RPC")
        XCTAssertTrue(vm.isDetailLoaded, "Post-mutation refresh failure must NEVER wipe loaded feed")
        XCTAssertEqual(vm.messages.last?.askRequest?.answeredText, "Grouped by project")
    }

    // MARK: - P0-6: WCAG 2.2 AA Contrast & Diff Classification

    func testP06DiffClassificationProtectsFileHeadersAndDiffTokensMeetWCAG22AA() {
        XCTAssertEqual(ThreadDiffLineKind.classify("--- a/Sources/App.swift"), .fileHeader)
        XCTAssertEqual(ThreadDiffLineKind.classify("+++ b/Sources/App.swift"), .fileHeader)
        XCTAssertEqual(ThreadDiffLineKind.classify("diff --git a/a.swift b/a.swift"), .fileHeader)
        XCTAssertEqual(ThreadDiffLineKind.classify("index 1234..5678 100644"), .fileHeader)
        XCTAssertEqual(ThreadDiffLineKind.classify("@@ -10,4 +10,6 @@"), .hunkHeader)
        XCTAssertEqual(ThreadDiffLineKind.classify("+let added = true"), .addition)
        XCTAssertEqual(ThreadDiffLineKind.classify("-let removed = false"), .deletion)
        XCTAssertEqual(ThreadDiffLineKind.classify(" let unchanged = 1"), .context)

        for palette in [GoatColorPalette.light, GoatColorPalette.dark] {
            XCTAssertGreaterThanOrEqual(
                palette.diffAddForeground.contrastRatio(against: palette.diffAddSurface),
                4.5,
                "diffAddForeground on diffAddSurface must meet WCAG 2.2 AA (>= 4.5:1)"
            )
            XCTAssertGreaterThanOrEqual(
                palette.diffAddForeground.contrastRatio(against: palette.card),
                4.5,
                "diffAddForeground header stat on card must meet WCAG 2.2 AA (>= 4.5:1)"
            )
            XCTAssertGreaterThanOrEqual(
                palette.diffRemoveForeground.contrastRatio(against: palette.diffRemoveSurface),
                4.5,
                "diffRemoveForeground on diffRemoveSurface must meet WCAG 2.2 AA (>= 4.5:1)"
            )
            XCTAssertGreaterThanOrEqual(
                palette.diffRemoveForeground.contrastRatio(against: palette.card),
                4.5,
                "diffRemoveForeground header stat on card must meet WCAG 2.2 AA (>= 4.5:1)"
            )
            XCTAssertGreaterThanOrEqual(
                palette.diffHunkForeground.contrastRatio(against: palette.diffHunkSurface),
                4.5,
                "diffHunkForeground on diffHunkSurface must meet WCAG 2.2 AA (>= 4.5:1)"
            )
        }
    }

    // MARK: - P1-1: Monochrome Approval Resolution & Denied Tone

    func testP11DeniedApprovalClassifiesAsDangerAndApprovedClassifiesAsNeutral() {
        XCTAssertEqual(ThreadApprovalResolutionTone.classify(resolutionLabel: "Approved"), .neutralResolved)
        XCTAssertEqual(ThreadApprovalResolutionTone.classify(resolutionLabel: "Resolved"), .neutralResolved)
        XCTAssertEqual(ThreadApprovalResolutionTone.classify(resolutionLabel: "Denied"), .dangerDenied)
        XCTAssertEqual(ThreadApprovalResolutionTone.classify(resolutionLabel: "Rejected by user"), .dangerDenied)
        XCTAssertEqual(ThreadApprovalResolutionTone.classify(resolutionLabel: "Cancelled"), .dangerDenied)
    }

    // MARK: - P1-2: Complete Block Markdown (H4..H6, Nested Fences, Tables, Ordered Lists, Nested Bullets, HR)

    func testP12MarkdownSupportsH4ThroughH6AndNestedCodeFences() {
        let md = """
        #### Heading Four
        ###### Heading Six

        ````markdown
        Outer fence
        ```swift
        let inner = true
        ```
        Still inside outer fence
        ````
        """
        let blocks = MarkdownBlockParser.parse(md)
        XCTAssertEqual(blocks.count, 3)
        XCTAssertEqual(blocks[0], .heading(id: 0, level: 4, text: "Heading Four"))
        XCTAssertEqual(blocks[1], .heading(id: 1, level: 6, text: "Heading Six"))
        if case .codeBlock(_, let lang, let code) = blocks[2] {
            XCTAssertEqual(lang, "markdown")
            XCTAssertTrue(code.contains("```swift"))
            XCTAssertTrue(code.contains("Still inside outer fence"))
        } else {
            XCTFail("Expected single outer codeBlock, got \(blocks[2])")
        }
    }

    func testP12MarkdownSupportsTablesOrderedListsNestedBulletsHorizontalRulesAndTildeFences() {
        let md = """
        | Surface | Tier |
        | --- | :---: |
        | Assistant | L1-Flat |
        | User | L2-Bubble |

        ---

        1. First step
        2. Second step

        - Parent
          - Child
            - Grandchild

        ~~~sh
        echo "tilde fence"
        ~~~
        """
        let blocks = MarkdownBlockParser.parse(md)
        XCTAssertEqual(blocks.count, 5)
        XCTAssertEqual(
            blocks[0],
            .table(id: 0, headers: ["Surface", "Tier"], rows: [["Assistant", "L1-Flat"], ["User", "L2-Bubble"]])
        )
        XCTAssertEqual(blocks[1], .horizontalRule(id: 1))
        XCTAssertEqual(blocks[2], .orderedList(id: 2, startIndex: 1, items: ["First step", "Second step"]))
        XCTAssertEqual(
            blocks[3],
            .nestedBulletList(
                id: 3,
                items: [
                    MarkdownListItem(indentLevel: 0, text: "Parent"),
                    MarkdownListItem(indentLevel: 1, text: "Child"),
                    MarkdownListItem(indentLevel: 2, text: "Grandchild"),
                ]
            )
        )
        XCTAssertEqual(blocks[4], .codeBlock(id: 4, language: "sh", code: "echo \"tilde fence\""))
    }

    // MARK: - P1-4: Optimistic Send, Rollback, Dedupe & Off-Main Attachment Staging

    @MainActor
    func testP14OptimisticSendAppearsDuringLatencyAndDeduplicatesOnConfirmation() async {
        let client = Wave7DControlledCoreClient().settlingPendingQuestions()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()
        let initialCount = vm.messages.count

        client.armPauseOnNextSend()
        client.fixedSentMessageID = "msg-confirmed-7d"
        vm.draftText = "Optimistic hello"

        let sendTask = Task { @MainActor in
            await vm.sendDraft()
        }
        await client.waitUntilPaused()

        // During network latency, optimistic message MUST be visible in feed
        XCTAssertEqual(vm.messages.count, initialCount + 1, "Optimistic message must appear immediately during latency")
        XCTAssertEqual(vm.messages.last?.body, "Optimistic hello")
        XCTAssertEqual(vm.messages.last?.role, .user)

        client.resumePausedCall()
        _ = await sendTask.value

        // Confirmed message replaces optimistic message cleanly with zero duplicates
        XCTAssertEqual(vm.messages.count, initialCount + 1)
        XCTAssertEqual(vm.messages.last?.id, "msg-confirmed-7d")

        // Sending again returning same ID (simulating load/send race) must deduplicate
        vm.draftText = "Duplicate id race"
        await vm.sendDraft()
        let ids = vm.messages.map(\.id)
        XCTAssertEqual(Set(ids).count, ids.count, "Message IDs in feed must always remain unique")
    }

    @MainActor
    func testP14OptimisticSendRollsBackOnFailureAndAsyncAttachmentStagingCleansUp() async throws {
        let client = Wave7DControlledCoreClient().settlingPendingQuestions()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()
        let initialCount = vm.messages.count

        client.failNextSendError = .rpcFailure(message: "Temporary upstream 503")
        vm.draftText = "Should roll back cleanly"
        await vm.sendDraft()

        XCTAssertEqual(vm.messages.count, initialCount, "Failed optimistic message must be removed from feed")
        XCTAssertEqual(vm.draftText, "Should roll back cleanly", "Failed draft must be restored")
        XCTAssertNotNil(vm.sendErrorMessage)

        // Off-MainActor async attachment staging + cleanup on removeStagedAttachment
        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-w7d-\(UUID().uuidString)")
        let stageDir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-w7d-stage-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer {
            try? FileManager.default.removeItem(at: tempDir)
            try? FileManager.default.removeItem(at: stageDir)
        }
        let sampleURL = tempDir.appendingPathComponent("report.log")
        let payload = Data("wave-7d-off-main-copy\n".utf8)
        try payload.write(to: sampleURL)

        await vm.stageImportedFileURLsAsync([sampleURL], stagingDirectory: stageDir)
        XCTAssertFalse(vm.isStagingAttachments)
        XCTAssertEqual(vm.stagedAttachments.count, 1)
        let stagedItem = try XCTUnwrap(vm.stagedAttachments.first)
        let stagedFileURL = try XCTUnwrap(URL(string: stagedItem.localURI))
        XCTAssertEqual(try Data(contentsOf: stagedFileURL), payload)

        vm.removeStagedAttachment(id: stagedItem.id)
        XCTAssertTrue(vm.stagedAttachments.isEmpty)
        await vm.waitForPendingAttachmentCleanup()
        XCTAssertFalse(
            FileManager.default.fileExists(atPath: stagedFileURL.path),
            "Removing a staged attachment must clean up its app-owned staged file copy"
        )
    }

    // MARK: - P2-3: Slash autocomplete does not falsely trigger on paths

    @MainActor
    func testP23SlashAutocompleteDoesNotTriggerOnFilePaths() async {
        let client = Wave7DControlledCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()

        vm.draftText = "Inspect /Users/jun/file"
        XCTAssertNil(vm.activeAutocompleteToken, "Mid-sentence file paths must not trigger slash autocomplete")

        vm.draftText = "/Users/jun"
        XCTAssertNil(vm.activeAutocompleteToken, "Path with nested slash must not trigger slash autocomplete")

        vm.draftText = "/pl"
        XCTAssertEqual(vm.activeAutocompleteToken?.trigger, .slash)
        XCTAssertEqual(vm.activeAutocompleteToken?.query, "pl")
    }

    // MARK: - C-Gate R1 Regressions (P0 Table DoS, P1 Streaming/Staging/Lifecycle/URL/ThreadRef, P2 Polish)

    func testCGateP0WideSparseTableFallsBackToPlainTextInsteadOfCellAmplification() {
        // Reproduce the exact ~3 KB 512-col x 512-row sparse table amplification attack (262,144 cells)
        let header = "|" + (0..<512).map { "c\($0)" }.joined(separator: "|") + "|"
        let delimiter = "|" + Array(repeating: "-", count: 512).joined(separator: "|") + "|"
        let sparseRows = Array(repeating: "|x|", count: 512).joined(separator: "\n")
        let maliciousTable = "\(header)\n\(delimiter)\n\(sparseRows)"

        let start = Date()
        let blocks = MarkdownBlockParser.parse(maliciousTable)
        let elapsed = Date().timeIntervalSince(start)

        XCTAssertEqual(blocks.count, 1)
        if case .table = blocks[0] {
            XCTFail("Oversized sparse table must fall back to plain paragraph, never amplify into 262,144 cells")
        }
        if case .paragraph(_, let text) = blocks[0] {
            XCTAssertTrue(text.hasPrefix("|c0|c1|"))
        } else {
            XCTFail("Expected paragraph fallback, got \(blocks[0])")
        }
        XCTAssertLessThan(elapsed, 0.25, "Oversized table fallback must complete rapidly")
    }

    @MainActor
    func testCGateP1StreamingIncremental2000ChunksRemainsLinearAndFast() {
        let tail = ThreadStreamingTailStore()
        tail.reset(messageID: "msg-perf", initialText: "")

        let start = Date()
        for i in 0..<2_000 {
            if i > 0 && i % 50 == 0 {
                tail.appendChunk("\n\nParagraph \(i / 50): ")
            } else {
                tail.appendChunk(" word\(i)")
            }
            _ = tail.renderedBlocks
        }
        let elapsed = Date().timeIntervalSince(start)

        XCTAssertEqual(tail.renderedBlocks.count, 40)
        XCTAssertLessThan(elapsed, 0.35, "2,000 incremental streaming chunks must scale linearly, not O(N^2) (took \(elapsed)s)")

        // Also verify 2,000 chunks inside a single unclosed fenced code block stay O(N)
        let codeTail = ThreadStreamingTailStore()
        codeTail.reset(messageID: "msg-code-perf", initialText: "```swift\n")
        let codeStart = Date()
        for i in 0..<2_000 {
            codeTail.appendChunk("let v\(i) = \(i)\n")
            _ = codeTail.renderedBlocks
        }
        let codeElapsed = Date().timeIntervalSince(codeStart)
        XCTAssertEqual(codeTail.renderedBlocks.count, 1)
        XCTAssertLessThan(codeElapsed, 0.25, "2,000 streaming code-block chunks must stay O(N) (took \(codeElapsed)s)")
    }

    @MainActor
    func testCGateP1StreamingIDRolloverCommitsPriorUpsertsNewAndClearsWithoutID() async {
        let client = Wave7DControlledCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()
        XCTAssertEqual(vm.streamingTailMessageID, "msg-3")

        // Stream onto msg-3, then roll over directly to brand-new msg-4 without calling finalize
        vm.appendStreamingChunk(" tail-for-3", for: "msg-3")
        vm.appendStreamingChunk("hello-from-4", for: "msg-4")

        let msg3 = vm.messages.first(where: { $0.id == "msg-3" })
        let msg4 = vm.messages.first(where: { $0.id == "msg-4" })
        XCTAssertNotNil(msg3)
        XCTAssertTrue(msg3?.body.contains("tail-for-3") == true, "ID rollover must commit preceding tail")
        XCTAssertEqual(msg3?.isStreaming, false, "ID rollover must clear prior message's streaming flag")
        XCTAssertNotNil(msg4, "ID rollover must insert missing row for new streaming message ID")
        XCTAssertEqual(msg4?.isStreaming, true)
        XCTAssertEqual(vm.streamingTailMessageID, "msg-4")

        // Reset tail ID to nil manually to simulate cancelled/empty stream without active tail ID
        vm.streamingTail.reset(messageID: nil, initialText: "")
        vm.finalizeStreamingTail()
        XCTAssertFalse(vm.isStreamingActive, "finalizeStreamingTail must clear active state even when messageID is nil")
        XCTAssertTrue(vm.messages.allSatisfy { !$0.isStreaming })
    }

    @MainActor
    func testCGateP1ProductionStageImportedFileURLsRunsAsyncGatesSendAndUnlinksOnSendRetryCancel() async throws {
        let client = Wave7DControlledCoreClient().settlingPendingQuestions()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()

        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-cgate-stage-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let fileA = tempDir.appendingPathComponent("a.txt")
        let fileB = tempDir.appendingPathComponent("b.txt")
        let fileC = tempDir.appendingPathComponent("c.txt")
        try Data("alpha".utf8).write(to: fileA)
        try Data("beta".utf8).write(to: fileB)
        try Data("gamma".utf8).write(to: fileC)

        // 1. 1-arg production wrapper must immediately set isStagingAttachments = true & gate canSendDraft
        vm.draftText = "With attachment"
        vm.stageImportedFileURLs([fileA])
        XCTAssertTrue(vm.isStagingAttachments, "Production 1-arg stageImportedFileURLs must stage off-MainActor")
        XCTAssertFalse(vm.canSendDraft, "canSendDraft must be gated while attachment staging is in flight")
        await vm.waitForPendingAttachmentStaging()
        XCTAssertFalse(vm.isStagingAttachments)
        XCTAssertEqual(vm.stagedAttachments.count, 1)
        let stagedAURL = try XCTUnwrap(URL(string: vm.stagedAttachments[0].localURI))
        XCTAssertTrue(FileManager.default.fileExists(atPath: stagedAURL.path))

        // Send succeeds -> owned staged file A must be unlinked
        await vm.sendDraft()
        await vm.waitForPendingAttachmentCleanup()
        XCTAssertFalse(FileManager.default.fileExists(atPath: stagedAURL.path), "Staged file must be deleted after send succeeds")

        // 2. Offline outbox retry succeeds -> staged file B survives while queued, deleted on retry success
        let stageDir = tempDir.appendingPathComponent("custom-stage")
        await vm.stageImportedFileURLsAsync([fileB], stagingDirectory: stageDir)
        let stagedBURL = try XCTUnwrap(URL(string: vm.stagedAttachments[0].localURI))
        vm.draftText = "Queue then retry"
        await vm.queueCurrentDraftToOutbox()
        XCTAssertTrue(FileManager.default.fileExists(atPath: stagedBURL.path), "Staged file must survive while queued in outbox")
        let retryEntryID = try XCTUnwrap(vm.outboxEntries.last?.id)
        await vm.retryOutboxEntry(id: retryEntryID)
        await vm.waitForPendingAttachmentCleanup()
        XCTAssertFalse(FileManager.default.fileExists(atPath: stagedBURL.path), "Staged file must be deleted after outbox retry succeeds")

        // 3. Outbox cancel -> staged file C deleted
        await vm.stageImportedFileURLsAsync([fileC], stagingDirectory: stageDir)
        let stagedCURL = try XCTUnwrap(URL(string: vm.stagedAttachments[0].localURI))
        vm.draftText = "Queue then cancel"
        await vm.queueCurrentDraftToOutbox()
        let cancelEntryID = try XCTUnwrap(vm.outboxEntries.last?.id)
        await vm.cancelOutboxEntry(id: cancelEntryID)
        await vm.waitForPendingAttachmentCleanup()
        XCTAssertFalse(FileManager.default.fileExists(atPath: stagedCURL.path), "Staged file must be deleted when outbox entry is cancelled")
    }

    @MainActor
    func testCGateP1ConcurrentRefreshPreservesOptimisticSendAndRollbackLeavesZeroPhantomUnread() async {
        let client = Wave7DControlledCoreClient().settlingPendingQuestions()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()

        // Detach scroll before sending
        vm.updateScrollPinnedToBottom(false)
        XCTAssertEqual(vm.scrollState.unreadWhileDetachedCount, 0)

        // Start send and pause mid-flight; run concurrent refreshSilently() while send is pending
        client.armPauseOnNextSend()
        client.fixedSentMessageID = "msg-survives-refresh"
        vm.draftText = "Must survive refresh"
        let sendTask = Task { @MainActor in
            let sent = await vm.sendDraft()
            XCTAssertTrue(sent, "Not sent: \(vm.sendErrorMessage ?? "no reason") draft=\(vm.draftText) loaded=\(vm.isDetailLoaded) offline=\(vm.isMachineOffline)")
            return sent
        }
        await client.waitUntilPaused()

        await vm.refreshSilently()
        XCTAssertTrue(
            vm.messages.contains(where: { $0.body == "Must survive refresh" }),
            "Concurrent silent refresh must never wipe an in-flight optimistic message"
        )
        XCTAssertEqual(vm.scrollState.unreadWhileDetachedCount, 0, "User's own optimistic send must not inflate unread count")

        client.resumePausedCall()
        _ = await sendTask.value
        XCTAssertTrue(vm.messages.contains(where: { $0.id == "msg-survives-refresh" }))

        // Now fail a send while detached -> zero phantom unread count left behind
        client.failNextSendError = .rpcFailure(message: "502 Bad Gateway")
        vm.draftText = "Will fail while detached"
        await vm.sendDraft()
        XCTAssertEqual(vm.scrollState.unreadWhileDetachedCount, 0, "Failed optimistic send rollback must leave zero phantom unread count")
    }

    func testCGateP1BareURLStopsAtUnmatchedClosingParenBeforeKoreanSuffixAndExtractsThreadID() {
        let input = "참고 (https://example.org/a)입니다. 그리고 (https://en.wikipedia.org/wiki/Swift_(programming_language))입니다."
        let spans = InlineMarkdownParser.parse(input)

        XCTAssertTrue(
            spans.contains(.link(label: "https://example.org/a", urlString: "https://example.org/a")),
            "Bare URL inside parens must stop at unmatched ')' and never eat Korean suffix '입니다'"
        )
        XCTAssertTrue(
            spans.contains(.link(label: "https://en.wikipedia.org/wiki/Swift_(programming_language)", urlString: "https://en.wikipedia.org/wiki/Swift_(programming_language)")),
            "Balanced inner parens in Wikipedia URL must be preserved while stopping at outer closing ')'"
        )
        let plainText = spans.compactMap { if case .text(let t) = $0 { return t } else { return nil } }.joined()
        XCTAssertTrue(plainText.contains(")입니다."))

        // Thread ID extraction for internal goat-thread:// routing
        XCTAssertEqual(
            ThreadInlineMarkdownRenderer.extractThreadID(from: URL(string: "goat-thread://v1/thr_bc22")!),
            "thr_bc22"
        )
        XCTAssertEqual(
            ThreadInlineMarkdownRenderer.extractThreadID(from: URL(string: "goat-thread://thr_direct")!),
            "thr_direct"
        )
        XCTAssertNil(
            ThreadInlineMarkdownRenderer.extractThreadID(from: URL(string: "https://example.org/v1/thr_bc22")!)
        )
    }

    @MainActor
    func testCGateP2DecisionInFlightBridgeNestedOrderedListsEscapedPipesAndHunkDiffLines() async {
        // 1. Nested ordered list & escaped pipe \| in GFM table
        let md = """
        1. Outer one
          1. Inner one
          2. Inner two

        | Expr | Meaning |
        | --- | --- |
        | a \\| b | bitwise or |
        """
        let blocks = MarkdownBlockParser.parse(md)
        XCTAssertEqual(blocks.count, 2)
        XCTAssertEqual(
            blocks[0],
            .nestedOrderedList(
                id: 0,
                items: [
                    MarkdownOrderedListItem(indentLevel: 0, number: 1, text: "Outer one"),
                    MarkdownOrderedListItem(indentLevel: 1, number: 1, text: "Inner one"),
                    MarkdownOrderedListItem(indentLevel: 1, number: 2, text: "Inner two"),
                ]
            )
        )
        XCTAssertEqual(
            blocks[1],
            .table(id: 1, headers: ["Expr", "Meaning"], rows: [["a | b", "bitwise or"]])
        )

        // 2. Context-aware diff classification: +++counter / ---counter inside hunk are addition/deletion, not fileHeader
        let classified = ThreadDiffLineKind.classifyLines([
            "diff --git a/c.swift b/c.swift",
            "--- a/c.swift",
            "+++ b/c.swift",
            "@@ -1,2 +1,2 @@",
            "---counter",
            "+++counter",
        ])
        XCTAssertEqual(classified.map(\.kind), [.fileHeader, .fileHeader, .fileHeader, .hunkHeader, .deletion, .addition])

        // 3. Decision in-flight bridge reflects active decision during pause and clears in defer
        let client = Wave7DControlledCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()
        client.armPauseOnNextAnswer()
        let task = Task { @MainActor in
            await vm.answerInlineAsk(decisionID: "dec-ask-2", answer: "Choice A")
        }
        await client.waitUntilPaused()
        XCTAssertTrue(ThreadDecisionInFlightBridge.shared.isDecisionInFlight("dec-ask-2"))
        client.resumePausedCall()
        await task.value
        XCTAssertFalse(ThreadDecisionInFlightBridge.shared.isDecisionInFlight("dec-ask-2"))
    }

    // MARK: - C-Gate R2 Regressions (P1 explicit load race, split tokens, growing bullet perf, URL routing, P2 polish)

    @MainActor
    func testCGateR2P1SendConfirmDuringConcurrentExplicitLoadDoesNotStrandLoadingState() async {
        let client = Wave7DControlledCoreClient().settlingPendingQuestions()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()
        XCTAssertTrue(vm.isDetailLoaded)

        // Exact R2 repro: send starts -> explicit load starts -> send confirms -> explicit load finishes
        client.armPauseOnNextSend()
        client.fixedSentMessageID = "msg-r2-confirmed"
        vm.draftText = "Race message"
        let sendTask = Task { @MainActor in await vm.sendDraft() }
        await client.waitUntilPaused()

        client.pausedLoadMessageID = "msg-r2-loaded"
        client.armPauseOnNextLoad()
        let loadTask = Task { @MainActor in await vm.load() }
        await client.waitUntilLoadPaused()
        XCTAssertTrue(vm.isDetailLoaded, "A load over messages keeps them on screen")

        // Confirm send while explicit load is still suspended
        client.resumePausedCall()
        _ = await sendTask.value

        // Now let explicit load finish: MUST transition to .loaded with confirmed message visible (never stranded in .loading!)
        client.resumePausedLoad()
        await loadTask.value

        XCTAssertTrue(vm.isDetailLoaded, "Explicit load must NEVER remain stranded in .loading after send confirmation")
        XCTAssertFalse(vm.messages.isEmpty)
        XCTAssertTrue(vm.messages.contains(where: { $0.id == "msg-r2-confirmed" }))
        XCTAssertTrue(vm.messages.contains(where: { $0.id == "msg-r2-loaded" }), "The load's own result is not thrown away")
    }

    @MainActor
    func testCGateR2P1SplitStreamingTokensClassifyIdenticallyToCanonicalParser() {
        let cases: [(chunks: [String], description: String)] = [
            (["#", " Heading", " Title"], "split heading"),
            (["-", " Item", " ", "two"], "split bullet with space chunk"),
            (["1", ".", " First", " step"], "split ordered list"),
            (["`", "``swift\n", "let x = 1\n", "```"], "split code fence"),
            ([">", " Quoted", " line"], "split blockquote"),
        ]
        for testCase in cases {
            let tail = ThreadStreamingTailStore()
            tail.reset(messageID: "msg-split", initialText: "")
            for chunk in testCase.chunks {
                tail.appendChunk(chunk)
                _ = tail.renderedBlocks
            }
            let canonical = MarkdownBlockParser.parse(tail.text)
            XCTAssertEqual(
                tail.renderedBlocks,
                canonical,
                "Split chunks for \(testCase.description) must match canonical MarkdownBlockParser.parse"
            )
        }
    }

    @MainActor
    func testCGateR2P1GrowingSingleBullet1000ChunksAndInlineCacheStayLinear() {
        let tail = ThreadStreamingTailStore()
        tail.reset(messageID: "msg-bullet-perf", initialText: "- start")

        let start = Date()
        for i in 0..<1_000 {
            tail.appendChunk(" w\(i)")
            _ = tail.renderedBlocks
        }
        let elapsed = Date().timeIntervalSince(start)
        XCTAssertLessThan(elapsed, 0.15, "1,000 chunks on a growing bullet must stay O(N) (took \(elapsed)s)")
        XCTAssertEqual(tail.renderedBlocks.count, 1)
        if case .bulletList(_, let items) = tail.renderedBlocks[0] {
            XCTAssertTrue(items[0].hasPrefix("start w0 w1"))
            XCTAssertTrue(items[0].hasSuffix("w999"))
        } else {
            XCTFail("Expected bulletList, got \(tail.renderedBlocks[0])")
        }

        // InlineMarkdownParser cache hit proof
        InlineMarkdownParser.resetCacheForTesting()
        let rich = "Check **bold** and `code` with [docs](https://example.org)."
        let first = InlineMarkdownParser.parseCached(rich)
        let afterFirst = InlineMarkdownParser.cacheStats()
        let second = InlineMarkdownParser.parseCached(rich)
        let afterSecond = InlineMarkdownParser.cacheStats()
        XCTAssertEqual(first, second)
        XCTAssertEqual(afterSecond.hits, afterFirst.hits + 1)
        XCTAssertEqual(afterSecond.misses, afterFirst.misses)
    }

    func testCGateR2P1ThreadReferenceOpenURLNeverSwallowsUnwiredTaps() {
        let url = URL(string: "goat-thread://v1/thr_bc22")!

        // 1. With explicit handler -> handled internally
        var openedID: String?
        let handled = ThreadInlineMarkdownRenderer.resolveOpenURL(url) { tid in
            openedID = tid
        }
        XCTAssertEqual(handled, .handledInternally(threadID: "thr_bc22"))
        XCTAssertEqual(openedID, "thr_bc22")

        // 2. Without handler -> posts notification AND falls back to system URL (never silent no-op)
        final class NotificationCaptureBox: @unchecked Sendable {
            private let lock = NSLock()
            private var value: String?
            func set(_ v: String?) { lock.withLock { value = v } }
            func get() -> String? { lock.withLock { value } }
        }
        let capture = NotificationCaptureBox()
        let token = NotificationCenter.default.addObserver(
            forName: ThreadInlineMarkdownRenderer.didRequestOpenThreadReferenceNotification,
            object: nil,
            queue: nil
        ) { note in
            capture.set(note.userInfo?["threadID"] as? String)
        }
        defer { NotificationCenter.default.removeObserver(token) }

        let fallback = ThreadInlineMarkdownRenderer.resolveOpenURL(url, handler: nil)
        XCTAssertEqual(fallback, .fallbackToSystemURL(url))
        XCTAssertEqual(capture.get(), "thr_bc22")

        // 3. Unsafe scheme discarded
        XCTAssertEqual(
            ThreadInlineMarkdownRenderer.resolveOpenURL(URL(string: "javascript:alert(1)")!, handler: nil),
            .discarded
        )
    }

    @MainActor
    func testCGateR2P2ScopedInFlightBridgeMultiFileNonGitDiffAndReopenedOutboxCleanup() async throws {
        // 1. Scoped in-flight bridge prevents cross-host premature unlock
        let bridge = ThreadDecisionInFlightBridge.shared
        bridge.begin("dec-shared", scopeKey: "host-a::thr-1")
        bridge.begin("dec-shared", scopeKey: "host-b::thr-1")
        bridge.end("dec-shared", scopeKey: "host-b::thr-1")
        XCTAssertTrue(bridge.isDecisionInFlight("dec-shared", scopeKey: "host-a::thr-1"))
        XCTAssertFalse(bridge.isDecisionInFlight("dec-shared", scopeKey: "host-b::thr-1"))
        bridge.end("dec-shared", scopeKey: "host-a::thr-1")
        XCTAssertFalse(bridge.isDecisionInFlight("dec-shared"))

        // 2. Non-git multi-file unified diff classifies second file's --- / +++ as fileHeader
        let multiFile = ThreadDiffLineKind.classifyLines([
            "--- a/first.swift",
            "+++ b/first.swift",
            "@@ -1,1 +1,1 @@",
            "-old1",
            "+new1",
            "--- a/second.swift",
            "+++ b/second.swift",
            "@@ -1,2 +1,2 @@",
            "---counter",
            "+++counter",
        ])
        XCTAssertEqual(
            multiFile.map(\.kind),
            [.fileHeader, .fileHeader, .hunkHeader, .deletion, .addition, .fileHeader, .fileHeader, .hunkHeader, .deletion, .addition]
        )

        // 3. Reopened ViewModel cleans up regular files inside the exact canonical app staging root ONLY,
        //    and REFUSES to delete arbitrary files outside the real staging root even if named `t3-composer-attachments`.
        let exactAppStageDir = ThreadDetailViewModel.defaultAppStagingRootURL()
        try FileManager.default.createDirectory(at: exactAppStageDir, withIntermediateDirectories: true)
        let persistedStagedFile = exactAppStageDir.appendingPathComponent("w7d-reopen-\(UUID().uuidString).txt")
        try Data("reopened".utf8).write(to: persistedStagedFile)
        defer { try? FileManager.default.removeItem(at: persistedStagedFile) }

        let decoyStageDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("decoy-\(UUID().uuidString)")
            .appendingPathComponent("t3-composer-attachments", isDirectory: true)
        try FileManager.default.createDirectory(at: decoyStageDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: decoyStageDir.deletingLastPathComponent()) }
        let decoyFile = decoyStageDir.appendingPathComponent("do-not-delete.txt")
        try Data("protected".utf8).write(to: decoyFile)

        let client = Wave7DControlledCoreClient()
        let vm1 = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm1.load()
        vm1.addStagedAttachment(
            ComposerAttachmentItem(
                id: "att-persisted",
                fileName: persistedStagedFile.lastPathComponent,
                mimeType: "text/plain",
                sizeLabel: "8 B",
                localURI: persistedStagedFile.absoluteString
            )
        )
        vm1.addStagedAttachment(
            ComposerAttachmentItem(
                id: "att-decoy",
                fileName: "do-not-delete.txt",
                mimeType: "text/plain",
                sizeLabel: "9 B",
                localURI: decoyFile.absoluteString
            )
        )
        vm1.draftText = "Persist across VM lifecycle"
        await vm1.queueCurrentDraftToOutbox()

        // New VM instance (empty in-memory ownership map) loads persisted outbox & cancels it
        let vm2 = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm2.load()
        let entryID = try XCTUnwrap(vm2.outboxEntries.last?.id)
        await vm2.cancelOutboxEntry(id: entryID)
        await vm2.waitForPendingAttachmentCleanup()
        XCTAssertFalse(
            FileManager.default.fileExists(atPath: persistedStagedFile.path),
            "Reopened ViewModel must clean up regular files inside the exact canonical app staging root"
        )
        XCTAssertTrue(
            FileManager.default.fileExists(atPath: decoyFile.path),
            "Reopened ViewModel must NEVER delete files outside the exact canonical app staging root"
        )
    }

    @MainActor
    func testCGateR3P1RawActiveLineWhitespaceIndentRichStreaming1000ChunksAndInHunkHeaders() {
        // 1. ['- Item ', 'two'] must preserve space -> "Item two" (not "Itemtwo")
        let tail1 = ThreadStreamingTailStore()
        tail1.reset(messageID: "m1", initialText: "")
        tail1.appendChunk("- Item ")
        _ = tail1.renderedBlocks
        tail1.appendChunk("two")
        XCTAssertEqual(tail1.renderedBlocks, MarkdownBlockParser.parse("- Item two"))
        XCTAssertEqual(tail1.renderedBlocks, [.bulletList(id: 0, items: ["Item two"])])

        // 2. ['- foo\n  ', '- bar'] must produce nested bullet list (not "foo- bar")
        let tail2 = ThreadStreamingTailStore()
        tail2.reset(messageID: "m2", initialText: "")
        tail2.appendChunk("- foo\n  ")
        _ = tail2.renderedBlocks
        tail2.appendChunk("- bar")
        XCTAssertEqual(tail2.renderedBlocks, MarkdownBlockParser.parse("- foo\n  - bar"))
        XCTAssertEqual(
            tail2.renderedBlocks,
            [
                .nestedBulletList(
                    id: 0,
                    items: [
                        MarkdownListItem(indentLevel: 0, text: "foo"),
                        MarkdownListItem(indentLevel: 1, text: "bar"),
                    ]
                ),
            ]
        )

        // 3. Rich inline streaming: '**start**' + 1,000 word chunks (renderedBlocks + parseCached) stays linear (< 0.15s)
        InlineMarkdownParser.resetCacheForTesting()
        let richTail = ThreadStreamingTailStore()
        richTail.reset(messageID: "m3", initialText: "**start**")
        let start = Date()
        for i in 0..<1_000 {
            richTail.appendChunk(" w\(i)")
            let blocks = richTail.renderedBlocks
            if case .paragraph(_, let text) = blocks.last {
                _ = InlineMarkdownParser.parseCached(text)
            }
        }
        let elapsed = Date().timeIntervalSince(start)
        let stats = InlineMarkdownParser.cacheStats()
        XCTAssertLessThan(elapsed, 0.15, "Rich streaming 1,000 chunks must stay linear, not quadratic (took \(elapsed)s)")
        XCTAssertGreaterThanOrEqual(stats.hits, 990, "Incremental inline suffix extension should hit cache on plain streaming chunks")
        if case .paragraph(_, let finalText) = richTail.renderedBlocks.last {
            XCTAssertEqual(
                InlineMarkdownParser.parseCached(finalText),
                InlineMarkdownParser.parse(finalText),
                "Incremental inline spans must equal canonical full parse"
            )
        } else {
            XCTFail("Expected paragraph block")
        }

        // 4. In-hunk '--- before' / '+++ after' stay deletion/addition while post-hunk headers stay fileHeader
        let hunkDiff = ThreadDiffLineKind.classifyLines([
            "--- a/doc.md",
            "+++ b/doc.md",
            "@@ -1,1 +1,1 @@",
            "--- before",
            "+++ after",
            "--- a/next.md",
            "+++ b/next.md",
            "@@ -1,1 +1,1 @@",
            "-old",
            "+new",
        ])
        XCTAssertEqual(
            hunkDiff.map(\.kind),
            [.fileHeader, .fileHeader, .hunkHeader, .deletion, .addition, .fileHeader, .fileHeader, .hunkHeader, .deletion, .addition]
        )
    }

    @MainActor
    func testCGateR4P1InlineCacheURLNFDBlockquoteMultiLineNegativeHunkAndCRLFDiff() {
        // 1. Inline cache extension safety: URL tail, goat-thread:// prefix, and NFD -> NFC Korean
        InlineMarkdownParser.resetCacheForTesting()
        _ = InlineMarkdownParser.parseCached("https://example.")
        XCTAssertEqual(
            InlineMarkdownParser.parseCached("https://example.org"),
            [.link(label: "https://example.org", urlString: "https://example.org")]
        )

        _ = InlineMarkdownParser.parseCached("goat-thread://")
        XCTAssertEqual(
            InlineMarkdownParser.parseCached("goat-thread://v1/thrABC"),
            [.threadReference(label: "thrABC", urlString: "goat-thread://v1/thrABC")]
        )

        let nfdPrefix = "**A** " + "한".decomposedStringWithCanonicalMapping
        let nfcExtended = "**A** " + "한글입니다".precomposedStringWithCanonicalMapping
        _ = InlineMarkdownParser.parseCached(nfdPrefix)
        XCTAssertEqual(
            InlineMarkdownParser.parseCached(nfcExtended),
            InlineMarkdownParser.parse(nfcExtended),
            "NFD prefix followed by NFC string must never slice wrong UTF-8 offset or drop Korean chars"
        )

        // 2. Blockquote multi-line & trailing space preservation, plus marker-only bullet -> HR
        let bq1 = ThreadStreamingTailStore()
        bq1.reset(messageID: "bq1", initialText: "")
        bq1.appendChunk("> intro\n>")
        _ = bq1.renderedBlocks
        bq1.appendChunk(" second")
        XCTAssertEqual(bq1.renderedBlocks, MarkdownBlockParser.parse("> intro\n> second"))
        XCTAssertEqual(bq1.renderedBlocks, [.blockquote(id: 0, text: "intro\nsecond")])

        let bq2 = ThreadStreamingTailStore()
        bq2.reset(messageID: "bq2", initialText: "")
        bq2.appendChunk("> quote ")
        _ = bq2.renderedBlocks
        bq2.appendChunk("two")
        XCTAssertEqual(bq2.renderedBlocks, MarkdownBlockParser.parse("> quote two"))
        XCTAssertEqual(bq2.renderedBlocks, [.blockquote(id: 0, text: "quote two")])

        let hr = ThreadStreamingTailStore()
        hr.reset(messageID: "hr", initialText: "")
        hr.appendChunk("- ")
        _ = hr.renderedBlocks
        hr.appendChunk("- -")
        XCTAssertEqual(hr.renderedBlocks, MarkdownBlockParser.parse("- - -"))
        XCTAssertEqual(hr.renderedBlocks, [.horizontalRule(id: 0)])

        // 3. Negative / Int.min hunk counts must NEVER trap and CRLF unified diffs must preserve hunk counts
        let malformedHunk = ThreadDiffLineKind.classifyLines([
            "@@ -1,-9223372036854775808 +1,-1 @@",
            "-deleted",
            "+added",
        ])
        XCTAssertEqual(malformedHunk.map(\.kind), [.hunkHeader, .deletion, .addition])

        let crlfDiff = "--- a/doc.md\r\n+++ b/doc.md\r\n@@ -1,1 +1,1 @@\r\n--- before\r\n+++ after\r\n--- a/next.md\r\n+++ b/next.md\r\n@@ -1,1 +1,1 @@\r\n-old\r\n+new"
        let crlfClassified = ThreadDiffLineKind.classifyUnifiedDiff(crlfDiff)
        XCTAssertEqual(
            crlfClassified.map(\.kind),
            [.fileHeader, .fileHeader, .hunkHeader, .deletion, .addition, .fileHeader, .fileHeader, .hunkHeader, .deletion, .addition]
        )
    }

    func testInlineCardDisabledAndEnabledActionButtonsMeetAccessibleContrastInLightAndDark() {
        for palette in [GoatColorPalette.light, GoatColorPalette.dark] {
            for isDisabled in [false, true] {
                let primary = ThreadMessageCardView.primaryActionColors(palette: palette, isDisabled: isDisabled)
                XCTAssertGreaterThanOrEqual(
                    primary.foreground.contrastRatio(against: primary.background),
                    4.5,
                    "Primary inline action button (disabled=\(isDisabled)) must meet WCAG AA (>= 4.5:1) without opacity double-dimming"
                )
                let secondary = ThreadMessageCardView.secondaryActionColors(palette: palette, isDisabled: isDisabled)
                XCTAssertGreaterThanOrEqual(
                    secondary.foreground.contrastRatio(against: secondary.background),
                    4.5,
                    "Secondary inline action button (disabled=\(isDisabled)) must meet WCAG AA (>= 4.5:1) without opacity double-dimming"
                )
            }
        }
    }
}

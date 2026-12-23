import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

private final class Build19TestClient: GoatCoreClientForwarding, ThreadSessionActionsClient, ThreadForceStopClient, @unchecked Sendable {
    private let base = PreviewGoatCoreClient()
    private let lock = NSLock()

    var supportsThreadSessionActions: Bool = true
    var supportsThreadForceStop: Bool = true
    var forceStopResponse = ThreadForceStopResponse(status: "stopped")
    var forceStopError: (any Error)?
    var stopRunResult: ThreadDetailSnapshot?
    var stopRunError: (any Error)?
    var detailOverride: ThreadDetailSnapshot?

    private(set) var dispatchedTexts: [String] = []
    private(set) var forkCalls: [(threadID: String, runID: String?)] = []
    private(set) var clearCalls: [String] = []
    private(set) var forceStopCalls: [(threadID: String, runID: String?)] = []

    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        if let override = lock.withLock({ detailOverride }) {
            return override
        }
        return try await base.loadThreadDetail(threadID: threadID, machineID: machineID)
    }

    func dispatchMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?,
        dispatchMode: ComposerDispatchMode, clientRequestID: String
    ) async throws -> ComposerDispatchResult {
        lock.withLock { dispatchedTexts.append(text) }
        return ComposerDispatchResult(
            message: ThreadMessageItem(
                id: "sent-\(UUID().uuidString)",
                role: .user,
                authorLabel: "You",
                body: text,
                timestampLabel: "Now",
                isStreaming: false,
                createdAt: Date()
            ),
            runState: .running
        )
    }

    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot {
        if let err = lock.withLock({ stopRunError }) { throw err }
        if let snapshot = lock.withLock({ stopRunResult }) { return snapshot }
        return try await base.stopThreadRun(threadID: threadID)
    }

    func forkThread(threadID: String, runID: String?, title: String?) async throws -> ThreadSummary {
        lock.withLock { forkCalls.append((threadID, runID)) }
        return ThreadSummary(
            id: "forked-\(threadID)",
            title: title ?? "Forked",
            projectName: "goat",
            machineName: "mac-studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: "mac-studio",
            projectID: "proj-1",
            updatedAt: Date()
        )
    }

    func clearThreadSession(threadID: String) async throws -> ThreadDetailSnapshot {
        lock.withLock { clearCalls.append(threadID) }
        return try await loadThreadDetail(threadID: threadID, machineID: nil)
    }

    func editQueuedMessage(threadID: String, entryID: String, newText: String) async throws -> OutboxMessageEntry {
        OutboxMessageEntry(id: entryID, threadID: threadID, text: newText, createdAt: Date(), status: .queued)
    }

    func forceStopThread(threadID: String, runID: String?) async throws -> ThreadForceStopResponse {
        lock.withLock { forceStopCalls.append((threadID, runID)) }
        if let err = lock.withLock({ forceStopError }) { throw err }
        return lock.withLock { forceStopResponse }
    }
}

@MainActor
final class Build19SlashForceStopNoReplyTests: XCTestCase {
    // MARK: - P0-D1 Typed Slash Command Intercepts

    func testComposerSendInterceptMatchesRNGatesAndEdgeCases() {
        XCTAssertEqual(
            ComposerSendIntercept.resolve(.init(text: "  /STATUS  ", attachmentCount: 2, usageLimitsOffered: false, inThread: false, boardOffered: false)),
            .status
        )
        XCTAssertEqual(
            ComposerSendIntercept.resolve(.init(text: "/board", attachmentCount: 0, usageLimitsOffered: false, inThread: true, boardOffered: true)),
            .board
        )
        XCTAssertNil(
            ComposerSendIntercept.resolve(.init(text: "/board", attachmentCount: 1, usageLimitsOffered: false, inThread: true, boardOffered: true))
        )
        XCTAssertNil(
            ComposerSendIntercept.resolve(.init(text: "/board", attachmentCount: 0, usageLimitsOffered: false, inThread: true, boardOffered: false))
        )
        XCTAssertEqual(
            ComposerSendIntercept.resolve(.init(text: "/usage", attachmentCount: 0, usageLimitsOffered: true, inThread: true, boardOffered: false)),
            .usageLimits
        )
        XCTAssertEqual(
            ComposerSendIntercept.resolve(.init(text: " /USAGE-LIMITS ", attachmentCount: 0, usageLimitsOffered: true, inThread: true, boardOffered: false)),
            .usageLimits
        )
        XCTAssertNil(
            ComposerSendIntercept.resolve(.init(text: "/usage", attachmentCount: 1, usageLimitsOffered: true, inThread: true, boardOffered: false))
        )
        XCTAssertNil(
            ComposerSendIntercept.resolve(.init(text: "/usage", attachmentCount: 0, usageLimitsOffered: false, inThread: true, boardOffered: false))
        )
        // Attachments stay in draft for /fork (RN `composerSendIntercept.ts:19-20`).
        XCTAssertEqual(
            ComposerSendIntercept.resolve(.init(text: "/FORK", attachmentCount: 2, usageLimitsOffered: false, inThread: true, boardOffered: false)),
            .fork
        )
        XCTAssertNil(
            ComposerSendIntercept.resolve(.init(text: "/fork", attachmentCount: 0, usageLimitsOffered: false, inThread: false, boardOffered: false))
        )
        XCTAssertEqual(
            ComposerSendIntercept.resolve(.init(text: " /clear ", attachmentCount: 0, usageLimitsOffered: false, inThread: true, boardOffered: false)),
            .clear
        )
        XCTAssertNil(
            ComposerSendIntercept.resolve(.init(text: "/clear", attachmentCount: 1, usageLimitsOffered: false, inThread: true, boardOffered: false))
        )
        XCTAssertNil(
            ComposerSendIntercept.resolve(.init(text: "/fork extra text", attachmentCount: 0, usageLimitsOffered: true, inThread: true, boardOffered: true))
        )
    }

    private func makeSnapshot(
        threadID: String,
        machineID: String = "mac-studio",
        isRunning: Bool = false,
        runID: String? = nil
    ) -> ThreadDetailSnapshot {
        let summary = ThreadSummary(
            id: threadID,
            title: "Build 19 Thread",
            projectName: "goat",
            machineName: machineID,
            previewText: "",
            runState: isRunning ? .running : .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: machineID,
            projectID: "proj-1",
            updatedAt: Date()
        )
        let feed = runID.map {
            ThreadFeedSource(
                entries: [],
                latestRun: ThreadFeedRun(runID: $0, status: isRunning ? .running : .completed, startedAt: Date())
            )
        }
        return ThreadDetailSnapshot(
            summary: summary,
            messages: [],
            activeModelLabel: "Claude",
            availableModels: [],
            autocompleteItems: [],
            outboxEntries: [],
            isStreamingActive: isRunning,
            isMachineOffline: false,
            runState: isRunning ? .running : .idle,
            feed: feed
        )
    }

    func testSendDraftInterceptsLocalSlashCommandsWithoutDispatchingToLLM() async {
        let client = Build19TestClient()
        client.detailOverride = makeSnapshot(threadID: "thr-b19")
        let vm = ThreadDetailViewModel(threadID: "thr-b19", machineID: "mac-studio", client: client)
        await vm.load()
        XCTAssertTrue(vm.isDetailLoaded)

        var statusOpened = 0
        var boardOpened = 0
        var usageOpened = 0
        var usageShouldSucceed = true
        vm.configureSlashInterceptHandlers(
            ComposerSlashInterceptHandlers(
                boardOffered: true,
                usageLimitsOffered: true,
                onOpenStatus: { statusOpened += 1 },
                onOpenBoard: { boardOpened += 1 },
                onOpenUsageLimits: {
                    usageOpened += 1
                    return usageShouldSucceed
                }
            )
        )
        defer { vm.clearSlashInterceptHandlers() }

        // /status clears text, keeps attachments, never dispatches.
        let sampleAttachment = ComposerAttachmentItem(
            id: "att-1",
            fileName: "log.txt",
            mimeType: "text/plain",
            sizeLabel: "12 B",
            localURI: "file:///tmp/log.txt"
        )
        vm.stagedAttachments = [sampleAttachment]
        vm.draftText = "/status"
        let statusSent = await vm.sendDraft()
        XCTAssertFalse(statusSent)
        XCTAssertEqual(statusOpened, 1)
        XCTAssertEqual(vm.draftText, "")
        XCTAssertEqual(vm.stagedAttachments, [sampleAttachment])

        // /fork clears text, keeps attachments, calls forkThread, never dispatches.
        vm.draftText = " /fork "
        let forkSent = await vm.sendDraft()
        XCTAssertFalse(forkSent)
        XCTAssertEqual(client.forkCalls.count, 1)
        XCTAssertEqual(vm.openedForkedThread?.id, "forked-thr-b19")
        XCTAssertEqual(vm.draftText, "")
        XCTAssertEqual(vm.stagedAttachments, [sampleAttachment])

        // Clear attachments for attachment-gated commands.
        vm.stagedAttachments = []

        // /board opens board, clears draft.
        vm.draftText = "/board"
        let boardSent = await vm.sendDraft()
        XCTAssertFalse(boardSent)
        XCTAssertEqual(boardOpened, 1)
        XCTAssertEqual(vm.draftText, "")

        // /usage opens usage, clears draft when opener returns true.
        vm.draftText = "/usage"
        let usageSent = await vm.sendDraft()
        XCTAssertFalse(usageSent)
        XCTAssertEqual(usageOpened, 1)
        XCTAssertEqual(vm.draftText, "")

        // /usage-limits keeps draft if opener returns false, still never dispatches.
        usageShouldSucceed = false
        vm.draftText = "/usage-limits"
        let usageLimitsSent = await vm.sendDraft()
        XCTAssertFalse(usageLimitsSent)
        XCTAssertEqual(usageOpened, 2)
        XCTAssertEqual(vm.draftText, "/usage-limits")

        // /clear calls clearThreadSession, clears draft.
        vm.draftText = "/clear"
        let clearSent = await vm.sendDraft()
        XCTAssertFalse(clearSent)
        XCTAssertEqual(client.clearCalls, ["thr-b19"])
        XCTAssertEqual(vm.draftText, "")

        // None of the intercepted commands reached dispatchMessage.
        XCTAssertTrue(client.dispatchedTexts.isEmpty)

        // Normal user text still dispatches normally.
        vm.draftText = "Ship build 19"
        let normalSent = await vm.sendDraft()
        XCTAssertTrue(normalSent)
        XCTAssertEqual(client.dispatchedTexts, ["Ship build 19"])
    }

    func testRemoteThreadClearInterceptDoesNotLeakSlashTextToLLM() async {
        let client = Build19TestClient()
        let remoteID = "goat2-remote:peer-node:thr-remote"
        client.detailOverride = makeSnapshot(threadID: remoteID)
        let vm = ThreadDetailViewModel(threadID: remoteID, machineID: "mac-studio", client: client)
        await vm.load()
        XCTAssertTrue(vm.isDetailLoaded)
        vm.draftText = "/clear"
        let sent = await vm.sendDraft()
        XCTAssertFalse(sent)
        XCTAssertTrue(client.dispatchedTexts.isEmpty)
        XCTAssertTrue(client.clearCalls.isEmpty)
        XCTAssertEqual(vm.sessionActionAlert?.title, "Could not clear the session")
    }

    // MARK: - P1-D1 Force Stop Wiring

    func testUnresponsiveStopExposesForceStopAndDispatchesForceStopRPC() async throws {
        let client = Build19TestClient()
        let runningSummary = ThreadSummary(
            id: "thr-stuck",
            title: "Stuck thread",
            projectName: "goat",
            machineName: "mac-studio",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: "mac-studio",
            projectID: "proj-1",
            updatedAt: Date()
        )
        let runningFeed = ThreadFeedSource(
            entries: [],
            latestRun: ThreadFeedRun(runID: "run-stuck-7", status: .running, startedAt: Date())
        )
        let runningSnapshot = ThreadDetailSnapshot(
            summary: runningSummary,
            messages: [],
            activeModelLabel: "Claude",
            availableModels: [],
            autocompleteItems: [],
            outboxEntries: [],
            isStreamingActive: true,
            isMachineOffline: false,
            runState: .running,
            feed: runningFeed
        )
        let idleSnapshot = ThreadDetailSnapshot(
            summary: runningSummary,
            messages: [],
            activeModelLabel: "Claude",
            availableModels: [],
            autocompleteItems: [],
            outboxEntries: [],
            isStreamingActive: false,
            isMachineOffline: false,
            runState: .idle
        )
        client.detailOverride = runningSnapshot
        client.stopRunResult = runningSnapshot

        let vm = ThreadDetailViewModel(threadID: "thr-stuck", machineID: "mac-studio", client: client)
        let previousDelay = ThreadRunStopCoordinator.shared.unresponsiveDelay
        ThreadRunStopCoordinator.shared.unresponsiveDelay = .seconds(60)
        defer {
            ThreadRunStopCoordinator.shared.unresponsiveDelay = previousDelay
            ThreadRunStopCoordinator.shared.clear(for: vm)
        }

        await vm.load()
        XCTAssertTrue(vm.canForceStopThread)
        XCTAssertEqual(vm.activeRunIDForStop, "run-stuck-7")

        await vm.stopActiveRun()
        // Immediately after stop returns while run is still active, status starts as `.stopping`.
        let stoppingStatus = FloatingWorkingStatus.runStopStatus(for: vm)
        XCTAssertEqual(stoppingStatus?.kind, .stop)
        XCTAssertEqual(stoppingStatus?.label, "Stopping…")
        XCTAssertEqual(stoppingStatus?.action, FloatingWorkingStatus.Action.none)

        // Verify zero-delay escalation promotes the stuck stop to `.unresponsive` without fixed sleeps.
        ThreadRunStopCoordinator.shared.unresponsiveDelay = .zero
        ThreadRunStopCoordinator.shared.beginStop(for: vm, runID: "run-stuck-7")
        for _ in 0..<100 {
            if FloatingWorkingStatus.runStopStatus(for: vm)?.action == .forceStop { break }
            await Task.yield()
        }
        let unresponsiveStatus = FloatingWorkingStatus.runStopStatus(for: vm)
        XCTAssertEqual(unresponsiveStatus?.kind, .stop)
        XCTAssertEqual(unresponsiveStatus?.label, "Not responding to Stop")
        XCTAssertEqual(unresponsiveStatus?.action, .forceStop)
        XCTAssertEqual(unresponsiveStatus?.actionLabel, "Force stop")
        XCTAssertEqual(unresponsiveStatus?.actionAccessibilityLabel, "Force stop the agent")

        // Force stop dispatches `forceStopThread` with the stuck runID and reloads idle detail.
        client.detailOverride = idleSnapshot
        let succeeded = await vm.forceStopActiveRun()
        XCTAssertTrue(succeeded)
        XCTAssertEqual(client.forceStopCalls.count, 1)
        XCTAssertEqual(client.forceStopCalls.first?.threadID, "thr-stuck")
        XCTAssertEqual(client.forceStopCalls.first?.runID, "run-stuck-7")
        XCTAssertNil(FloatingWorkingStatus.runStopStatus(for: vm))
    }

    func testForceStopFailureAlertAndSharedOutcomeAlerts() async {
        let client = Build19TestClient()
        let vm = ThreadDetailViewModel(threadID: "thr-force-err", machineID: "mac-studio", client: client)
        await vm.load()

        client.forceStopError = GoatCoreError.rpcFailure(message: "host busy")
        ThreadRunStopCoordinator.shared.markUnresponsive(for: vm, runID: "run-9")
        defer { ThreadRunStopCoordinator.shared.clear(for: vm) }

        let failedForceStop = await vm.forceStopActiveRun()
        XCTAssertFalse(failedForceStop)
        XCTAssertEqual(vm.sessionActionAlert?.title, "Could not force stop the agent")
        XCTAssertEqual(vm.sessionActionAlert?.message, "host busy")
        XCTAssertFalse(vm.isForceStoppingRun)

        let sharedAlert = ThreadDetailViewModel.forceStopOutcomeAlert(
            for: ThreadForceStopResponse(status: "stopped", outcome: "shared", sharedWithThreadIDs: ["t-a", "t-b"])
        )
        XCTAssertEqual(sharedAlert?.title, "Turn stopped; the agent process kept running")
        XCTAssertTrue(sharedAlert?.message.contains("2 working threads") == true)

        let releasingAlert = ThreadDetailViewModel.forceStopOutcomeAlert(
            for: ThreadForceStopResponse(status: "pending", outcome: "releasing")
        )
        XCTAssertEqual(releasingAlert?.title, "Turn stopped; the agent is still shutting down")
    }

    func testRemoteThreadHidesForceStopAction() async {
        let client = Build19TestClient()
        let remoteID = "goat2-remote:peer-mac:thr-9"
        let vm = ThreadDetailViewModel(threadID: remoteID, machineID: "mac-studio", client: client)
        await vm.load()
        XCTAssertFalse(vm.canForceStopThread)

        ThreadRunStopCoordinator.shared.markUnresponsive(for: vm, runID: "run-remote")
        defer { ThreadRunStopCoordinator.shared.clear(for: vm) }

        // Force stop action must stay `.none` for remote threads even when unresponsive.
        var input = FloatingWorkingStatusInput()
        input.ready = true
        input.runStop = .unresponsive
        input.canForceStop = vm.canForceStopThread
        input.forceStopSupported = true
        let status = FloatingWorkingStatus.resolve(input)
        XCTAssertEqual(status?.action, FloatingWorkingStatus.Action.none)
        XCTAssertNil(status?.actionLabel)
    }

    // MARK: - P0-C1 & P1-C1 StandingInstructions & SessionClearedDivider

    func testStandingInstructionsFNV1aHashAndSplitParity() throws {
        let instructions = "Use sol for subagents.\nOne topic per PR."
        let body = "Please fix the failing tests."
        let prepended = StandingInstructionsParser.prepend(instructions, to: body)
        let block = try XCTUnwrap(prepended.block)
        XCTAssertEqual(block.version.count, 8)
        XCTAssertEqual(block.text, instructions)

        let split = StandingInstructionsParser.split(prepended.text)
        XCTAssertEqual(split.block, block)
        XCTAssertEqual(split.text, body)

        // Instructions containing a literal closing tag inside the body must still split at the version-verified end.
        let nested = "Mention </standing_instructions> safely.\n</standing_instructions>\nKeep going."
        let nestedEncoded = StandingInstructionsParser.prepend(nested, to: "Actual task")
        let nestedSplit = StandingInstructionsParser.split(nestedEncoded.text)
        XCTAssertEqual(nestedSplit.block?.text, nested)
        XCTAssertEqual(nestedSplit.text, "Actual task")

        // Instructions-only message (empty trailing body).
        let onlyEncoded = StandingInstructionsParser.prepend("Always verify", to: "")
        let onlySplit = StandingInstructionsParser.split(onlyEncoded.text)
        XCTAssertEqual(onlySplit.block?.text, "Always verify")
        XCTAssertEqual(onlySplit.text, "")

        // Tampered version hash is rejected cleanly (original text preserved).
        let tampered = "<standing_instructions version=\"00000000\">\n\(instructions)\n</standing_instructions>\n\n\(body)"
        let tamperedSplit = StandingInstructionsParser.split(tampered)
        XCTAssertNil(tamperedSplit.block)
        XCTAssertEqual(tamperedSplit.text, tampered)

        // Hangul + emoji UTF-16 hashing is deterministic.
        let koText = "항상 테스트 실행 🚀"
        let koEncoded = StandingInstructionsParser.prepend(koText, to: "작업 시작")
        let koSplit = StandingInstructionsParser.split(koEncoded.text)
        XCTAssertEqual(koSplit.block?.text, koText)
        XCTAssertEqual(koSplit.text, "작업 시작")
    }

    func testSessionClearedDividerClassificationAndLocalization() {
        XCTAssertTrue(SessionClearedDividerLogic.isSessionClearedEntryID("session_cleared:user_clear:42"))
        XCTAssertTrue(SessionClearedDividerLogic.isSessionClearedEntryID("session_cleared:bot_session_reset:9"))
        XCTAssertFalse(SessionClearedDividerLogic.isSessionClearedEntryID("msg-42"))

        XCTAssertFalse(SessionClearedDividerLogic.isBotSessionReset("session_cleared:user_clear:42"))
        XCTAssertTrue(SessionClearedDividerLogic.isBotSessionReset("session_cleared:bot_session_reset:9"))

        XCTAssertEqual(
            SessionClearedDividerLogic.label(for: "session_cleared:user_clear:42", locale: Locale(identifier: "en_US")),
            "Context cleared"
        )
        XCTAssertEqual(
            SessionClearedDividerLogic.label(for: "session_cleared:bot_session_reset:9", locale: Locale(identifier: "en_US")),
            "Bot session reset"
        )
        XCTAssertEqual(
            SessionClearedDividerLogic.label(for: "session_cleared:user_clear:42", locale: Locale(identifier: "ko_KR")),
            "컨텍스트 초기화됨"
        )
        XCTAssertEqual(
            SessionClearedDividerLogic.label(for: "session_cleared:bot_session_reset:9", locale: Locale(identifier: "ko_KR")),
            "봇 세션 초기화됨"
        )
    }

    // MARK: - P0-C1 Bot Chat NO_REPLY & Protocol-Tag Suppression

    func testBotProjectionPlaceholderSuppressesAllNoReplySilentAndProtocolVariants() {
        let suppressedCases = [
            "NO_REPLY",
            "  no_reply  ",
            "`NO_REPLY`",
            "NO_REPLY.",
            "*NO_REPLY*",
            "```\nNO_REPLY\n```",
            "```text\nNO_REPLY\n```",
            "~~~markdown\nNO_REPLY.\n~~~",
            "[SILENT]",
            "[SILENT] heartbeat ok, nothing to report",
            "`[SILENT]`",
            "(응답 없음)",
            "No response.",
            "NOTHING_TO_DO",
            "NO_REPLY\n<USER_REQUEST>\n[GOAT: internal wake]\n</USER_REQUEST>",
            "NO_REPLY\nuser\n<USER_REQUEST>\nhello\n</USER_REQUEST>\n<ADDITIONAL_METADATA>now</ADDITIONAL_METADATA>",
            "```\nNO_REPLY\n```\nuser\n<USER_REQUEST>internal</USER_REQUEST>",
            "[SILENT] done\n<ADDITIONAL_METADATA>ts</ADDITIONAL_METADATA>",
            "user\n<USER_REQUEST>\n[GOAT: hidden]\n</USER_REQUEST>",
            "<remote_reports><report>x</report></remote_reports>",
        ]
        for sample in suppressedCases {
            XCTAssertTrue(
                GoatBotPageProjection.isPlaceholder(sample),
                "Expected Bot projection to suppress: \(sample.debugDescription)"
            )
        }

        let allowedCases = [
            "Deploy succeeded on mac-studio.",
            "```swift\nlet x = 1\n```",
            "The `<USER_REQUEST>` tag wraps user input.",
            "NO_REPLY\nHere is the actual status report for the user.",
            "```\nNO_REPLY\n```\nHere is the actual status report.",
        ]
        for sample in allowedCases {
            XCTAssertFalse(
                GoatBotPageProjection.isPlaceholder(sample),
                "Expected Bot projection to keep real prose: \(sample.debugDescription)"
            )
        }
    }

    func testBotPageProjectionDropsLeakedNoReplyAndStripsProtocolTagsFromMixedReplies() throws {
        let lines: [[String: Any]] = [
            [
                "seq": 1,
                "type": "item.completed",
                "runId": "r1",
                "at": "2026-12-22T01:00:00Z",
                "item": ["id": "u1", "type": "user_message", "text": "Check build status", "createdBy": "user"],
            ],
            [
                "seq": 2,
                "type": "item.completed",
                "runId": "r1",
                "at": "2026-12-22T01:00:01Z",
                "item": ["id": "a1", "type": "assistant_message", "text": "```\nNO_REPLY\n```"],
            ],
            [
                "seq": 3,
                "type": "item.completed",
                "runId": "r1",
                "at": "2026-12-22T01:00:02Z",
                "item": ["id": "a2", "type": "assistant_message", "text": "[SILENT] polling background task"],
            ],
            [
                "seq": 4,
                "type": "user.notified",
                "runId": "r1",
                "kind": "result",
                "source": "session",
                "at": "2026-12-22T01:00:03Z",
                "text": "(응답 없음)",
            ],
            [
                "seq": 5,
                "type": "item.completed",
                "runId": "r1",
                "at": "2026-12-22T01:00:04Z",
                "item": [
                    "id": "a3",
                    "type": "assistant_message",
                    "text": "NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT: internal]\n</USER_REQUEST>",
                ],
            ],
            [
                "seq": 6,
                "type": "item.completed",
                "runId": "r1",
                "at": "2026-12-22T01:00:05Z",
                "item": [
                    "id": "a4",
                    "type": "assistant_message",
                    "text": "Build 19 is green.\n\nuser\n<USER_REQUEST>\n[GOAT: leaked block]\n</USER_REQUEST>",
                ],
            ],
        ]
        let pageData = try JSONSerialization.data(withJSONObject: ["lines": lines])
        let pageJSON = String(data: pageData, encoding: .utf8)

        let snapshot = GoatBotPageProjection.project(
            pageJSON: pageJSON,
            activeMarkdownOverride: nil,
            botID: "bot-main",
            chatID: "chat-1",
            canOperate: true
        )

        let botRows = snapshot.rows.filter { $0.kind == .bot }
        XCTAssertEqual(botRows.count, 1)
        XCTAssertEqual(botRows.first?.text, "Build 19 is green.")
    }

    // MARK: - C-Gate R1 Regression Tests (P1-1, P1-2, P1-3, P1-4)

    func testSlashInterceptRegistryHasNoRetainCycleWhenViewModelDeallocates() {
        weak var weakVM: ThreadDetailViewModel?
        do {
            let client = Build19TestClient()
            let vm = ThreadDetailViewModel(threadID: "thr-leak-check", machineID: "mac-studio", client: client)
            weakVM = vm
            vm.configureSlashInterceptHandlers(
                ComposerSlashInterceptHandlers(
                    boardOffered: true,
                    usageLimitsOffered: true,
                    onOpenStatus: {},
                    onOpenBoard: {},
                    onOpenUsageLimits: { true }
                )
            )
        }
        XCTAssertNil(weakVM, "ThreadSlashInterceptRegistry must not strongly retain ThreadDetailViewModel")
    }

    func testStaleUnresponsiveStopNeverLeaksOntoNewRunAndPinnedRunIDTargetsOriginalRun() async {
        let client = Build19TestClient()
        let run1Snap = makeSnapshot(threadID: "thr-multi-run", isRunning: true, runID: "run-1")
        let run2Snap = makeSnapshot(threadID: "thr-multi-run", isRunning: true, runID: "run-2")
        client.detailOverride = run1Snap
        client.stopRunResult = run1Snap

        let vm = ThreadDetailViewModel(threadID: "thr-multi-run", machineID: "mac-studio", client: client)
        defer { ThreadRunStopCoordinator.shared.clear(for: vm) }

        await vm.load()
        ThreadRunStopCoordinator.shared.markUnresponsive(for: vm, runID: "run-1")
        XCTAssertEqual(FloatingWorkingStatus.runStopStatus(for: vm)?.action, .forceStop)

        // When Run 2 starts via a live snapshot advance (without calling clear), Run 1's stop must not bleed onto Run 2.
        client.detailOverride = run2Snap
        await vm.load()
        XCTAssertNil(FloatingWorkingStatus.runStopStatus(for: vm))

        // Starting a new turn via `sendDraft` also clears any prior unresponsive record.
        ThreadRunStopCoordinator.shared.markUnresponsive(for: vm, runID: "run-2")
        XCTAssertEqual(FloatingWorkingStatus.runStopStatus(for: vm)?.action, .forceStop)
        vm.draftText = "Next turn"
        let sent = await vm.sendDraft()
        XCTAssertTrue(sent)
        XCTAssertNil(FloatingWorkingStatus.runStopStatus(for: vm))

        // Passing an explicit pinned runID targets the original stuck run, never the active newer run.
        let ok = await vm.forceStopActiveRun(runID: "run-1")
        XCTAssertTrue(ok)
        XCTAssertEqual(client.forceStopCalls.last?.runID, "run-1")
    }

    func testBotStreamingNoReplyPrefixesStayHiddenWithoutPrematureReadReceipt() throws {
        let lines: [[String: Any]] = [
            [
                "seq": 1,
                "type": "run.started",
                "runId": "r-stream",
                "at": "2026-12-22T01:10:00Z",
            ],
            [
                "seq": 2,
                "type": "input.accepted",
                "inputId": "u-stream",
                "at": "2026-12-22T01:10:00Z",
                "text": "Ping",
                "createdBy": "user",
                "startsRun": true,
            ],
        ]
        let pageData = try JSONSerialization.data(withJSONObject: ["lines": lines])
        let pageJSON = String(data: pageData, encoding: .utf8)

        for prefix in ["NO_REP", "[SIL", "```\nNO_RE", "NO_REPLY\n<USER_REQ", "(응답"] {
            let snapshot = GoatBotPageProjection.project(
                pageJSON: pageJSON,
                activeMarkdownOverride: prefix,
                botID: "bot-main",
                chatID: "chat-1",
                canOperate: true
            )
            XCTAssertTrue(snapshot.rows.filter { $0.kind == .bot }.isEmpty, "Streaming prefix leaked: \(prefix)")
            let userRow = try XCTUnwrap(snapshot.rows.first(where: { $0.kind == .user }))
            XCTAssertEqual(userRow.delivery, .sent, "Suppressed streaming prefix must not mark user message .read: \(prefix)")
        }

        // Legitimate non-plaintext code fence prefix must NOT be held back.
        let codeSnapshot = GoatBotPageProjection.project(
            pageJSON: pageJSON,
            activeMarkdownOverride: "```swift\nlet x",
            botID: "bot-main",
            chatID: "chat-1",
            canOperate: true
        )
        XCTAssertEqual(codeSnapshot.rows.filter { $0.kind == .bot }.count, 1)
    }

    func testUserNotifiedMirrorDeduplicatesAgainstAssistantMessageWithLeakedProtocolBlock() throws {
        let lines: [[String: Any]] = [
            [
                "seq": 1,
                "type": "run.started",
                "runId": "r-dedup",
                "at": "2026-12-22T01:20:00Z",
            ],
            [
                "seq": 2,
                "type": "item.completed",
                "runId": "r-dedup",
                "at": "2026-12-22T01:20:01Z",
                "item": [
                    "id": "a-dedup",
                    "type": "assistant_message",
                    "text": "Build 19 is green.\n\nuser\n<USER_REQUEST>\n[GOAT: leaked block]\n</USER_REQUEST>",
                ],
            ],
            [
                "seq": 3,
                "type": "user.notified",
                "runId": "r-dedup",
                "kind": "result",
                "source": "session",
                "at": "2026-12-22T01:20:02Z",
                "text": "Build 19 is green.",
            ],
            [
                "seq": 4,
                "type": "run.finished",
                "runId": "r-dedup",
                "at": "2026-12-22T01:20:03Z",
            ],
        ]
        let pageData = try JSONSerialization.data(withJSONObject: ["lines": lines])
        let pageJSON = String(data: pageData, encoding: .utf8)

        let snapshot = GoatBotPageProjection.project(
            pageJSON: pageJSON,
            activeMarkdownOverride: nil,
            botID: "bot-main",
            chatID: "chat-1",
            canOperate: true
        )
        let botRows = snapshot.rows.filter { $0.kind == .bot }
        XCTAssertEqual(botRows.count, 1, "Leaked protocol block must not break user.notified mirror dedup")
        XCTAssertEqual(botRows.first?.text, "Build 19 is green.")
    }
}

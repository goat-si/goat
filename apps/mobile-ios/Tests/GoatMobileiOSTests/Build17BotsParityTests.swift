import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 17 Wave-2 Lane A (iOS Bots P0 RN-Parity) verification suite:
/// 1. P0 `S1-02`: "New" unread divider, top unread pill, bottom new-below pill, and `visit` mark-read.
/// 2. P0 `S1-03`: Real bot chat structured question cards (single-select, multi-select, "Something else", submit/dismiss).
/// 3. P0 `S1-04`: Empty-draft waveform launches `LiveVoiceV2Overlay` instead of plain dictation.
final class Build17BotsParityTests: XCTestCase {
    private static var botsChatRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // mobile-ios
            .appendingPathComponent("Sources/Features/Bots/Chat", isDirectory: true)
    }

    // MARK: - Test Service Double

    private actor Build17ParityBotService: GoatBotFullServicing {
        var bots: [GoatBotFullBot]
        var snapshots: [String: GoatBotChatSnapshot]
        var olderSnapshots: [String: GoatBotChatSnapshot] = [:]
        private(set) var markReadCalls: [(botID: String, chatID: String, visitedAt: Date?)] = []
        private(set) var answeredQuestions: [(botID: String, chatID: String, requestID: String, answers: [String: ThreadUserInputAnswer])] = []
        private(set) var dismissedQuestions: [(botID: String, chatID: String, requestID: String)] = []
        private(set) var sentMessages: [String] = []
        var answerError: (any Error)?
        var dismissError: (any Error)?
        private var continuations: [String: AsyncThrowingStream<GoatBotStreamEvent, any Error>.Continuation] = [:]

        init(bots: [GoatBotFullBot], snapshots: [String: GoatBotChatSnapshot]) {
            self.bots = bots
            self.snapshots = snapshots
        }

        func setSnapshot(_ snapshot: GoatBotChatSnapshot) { snapshots[snapshot.chatID] = snapshot }
        func setOlderSnapshot(_ snapshot: GoatBotChatSnapshot, for chatID: String) { olderSnapshots[chatID] = snapshot }
        func setAnswerError(_ error: (any Error)?) { answerError = error }
        func setDismissError(_ error: (any Error)?) { dismissError = error }
        func yield(_ event: GoatBotStreamEvent, chatID: String) { continuations[chatID]?.yield(event) }

        func listBots() async throws -> [GoatBotFullBot] { bots }

        func loadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot {
            snapshots[chatID] ?? GoatBotChatSnapshot(botID: botID, chatID: chatID, rows: [])
        }

        func loadOlderChat(botID: String, chatID: String, before: UInt64) async throws -> GoatBotChatSnapshot {
            olderSnapshots[chatID] ?? GoatBotChatSnapshot(botID: botID, chatID: chatID, rows: [])
        }

        nonisolated func chatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
            let (stream, continuation) = AsyncThrowingStream<GoatBotStreamEvent, any Error>.makeStream()
            Task { await self.register(chatID: chatID, continuation: continuation) }
            return stream
        }

        private func register(chatID: String, continuation: AsyncThrowingStream<GoatBotStreamEvent, any Error>.Continuation) {
            continuations[chatID] = continuation
        }

        func send(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String) async throws {
            sentMessages.append(text)
        }

        func stopTurn(botID: String, chatID: String) async throws {}
        func resetSession(botID: String, chatID: String) async throws {}
        func resetBotMemory(botID: String) async throws {}
        func respondToApproval(botID: String, chatID: String, requestID: String, decision: GoatBotApprovalDecision) async throws {}
        func openChat(botID: String) async throws -> GoatBotChat { GoatBotChat(id: "chat-2", title: "New chat") }
        func closeChat(botID: String, chatID: String) async throws {}
        func dismissBriefing(botID: String, briefingID: String) async throws {}
        func snoozeBriefingItem(botID: String, briefingID: String, causeKey: String, duration: GoatBotSnoozeDuration) async throws {}
        func muteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws {}
        func loadHome(botID: String) async throws -> GoatBotHomeSnapshot {
            GoatBotHomeSnapshot(botID: botID, machineLabel: "Mac", routines: [], channels: .ready([]))
        }
        func setRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine {
            throw GoatBotServiceError.failed("unused")
        }
        func runRoutineNow(botID: String, routineID: String) async throws {}
        func upsertCheckIn(botID: String, botThreadID: String, timeOfDay: String, weekdays: [Int]) async throws {}
        func deleteRoutine(botID: String, routineID: String) async throws {}

        func answerQuestion(botID: String, chatID: String, requestID: String, answers: [String: ThreadUserInputAnswer]) async throws {
            if let answerError { throw answerError }
            answeredQuestions.append((botID, chatID, requestID, answers))
        }

        func dismissQuestion(botID: String, chatID: String, requestID: String) async throws {
            if let dismissError { throw dismissError }
            dismissedQuestions.append((botID, chatID, requestID))
        }

        func markChatRead(botID: String, chatID: String, visitedAt: Date?) async throws {
            markReadCalls.append((botID, chatID, visitedAt))
        }
    }

    private func makeBot(
        id: String = "env-mac::bot-main",
        name: String = "GOAT Bot",
        machineID: String? = "env-mac",
        isConnected: Bool = true,
        chatID: String = "thread-main"
    ) -> GoatBotFullBot {
        GoatBotFullBot(
            id: id,
            name: name,
            machineName: "Mac Studio",
            machineID: machineID,
            isConnected: isConnected,
            chats: [GoatBotChat(id: chatID, title: name)],
            chatTabsSupported: true,
            isMain: true
        )
    }

    // MARK: - 1. P0 S1-02: Unread "New" Divider, Pills & Visit Mark-Read

    func testS102_UnreadMarkAndFeedDividerPlacement() throws {
        let base = Date(timeIntervalSince1970: 1_760_000_000)
        let rows: [GoatBotChatRow] = [
            GoatBotChatRow(id: "u1", kind: .user, text: "Run checks", createdAt: base),
            GoatBotChatRow(id: "b1", kind: .bot, text: "Already read reply", createdAt: base.addingTimeInterval(30)),
            GoatBotChatRow(id: "u2", kind: .user, text: "Follow up", createdAt: base.addingTimeInterval(90)),
            GoatBotChatRow(id: "b2", kind: .bot, text: "First unread reply", createdAt: base.addingTimeInterval(120)),
            GoatBotChatRow(id: "b3", kind: .bot, text: "Second unread reply", createdAt: base.addingTimeInterval(150)),
        ]

        let mark = try XCTUnwrap(goatBotUnreadMark(
            rows: rows,
            readUpTo: base.addingTimeInterval(60),
            newestAtOpen: base.addingTimeInterval(150)
        ))
        XCTAssertEqual(mark.firstID, "b2")
        XCTAssertEqual(mark.count, 2)
        XCTAssertEqual(mark.ids, ["b2", "b3"])

        // Feed places the `"New"` divider right before `b2` with stable ID `"unread-divider"`.
        var cal = Calendar(identifier: .gregorian)
        cal.timeZone = TimeZone(secondsFromGMT: 0)!
        let feed = goatBotChatListItems(rows, calendar: cal, unreadFirstRowID: mark.firstID, unreadCount: mark.count)
        let dividerIndex = try XCTUnwrap(feed.firstIndex(where: { $0.id == GoatBotFeedRules.unreadDividerID }))
        guard case .unreadDivider(let divID, let count) = feed[dividerIndex] else {
            return XCTFail("Expected .unreadDivider item")
        }
        XCTAssertEqual(divID, "unread-divider")
        XCTAssertEqual(count, 2)
        guard case .row(let nextRow, _) = feed[dividerIndex + 1] else {
            return XCTFail("Expected first unread bot row immediately after divider")
        }
        XCTAssertEqual(nextRow.id, "b2")

        // Away intervals mark replies arriving while inactive even without an opening boundary.
        let awayMark = try XCTUnwrap(goatBotUnreadMark(
            rows: rows,
            readUpTo: nil,
            newestAtOpen: nil,
            away: [GoatBotAwayInterval(after: base.addingTimeInterval(120), upTo: base.addingTimeInterval(150))]
        ))
        XCTAssertEqual(awayMark.firstID, "b3")
        XCTAssertEqual(awayMark.count, 1)
    }

    @MainActor
    func testS102_VisitSnapshotPersistsMarkReadKeepsDividerAndClearsOnSend() async throws {
        let base = Date(timeIntervalSince1970: 1_760_000_000)
        let rows: [GoatBotChatRow] = [
            GoatBotChatRow(id: "u1", kind: .user, text: "Hi", createdAt: base),
            GoatBotChatRow(id: "b1", kind: .bot, text: "Old reply", createdAt: base.addingTimeInterval(20)),
            GoatBotChatRow(id: "b2", kind: .bot, text: "Unread 1", createdAt: base.addingTimeInterval(100)),
            GoatBotChatRow(id: "b3", kind: .bot, text: "Unread 2", createdAt: base.addingTimeInterval(140)),
        ]
        let bot = makeBot()
        let snapshot = GoatBotChatSnapshot(
            botID: bot.id,
            chatID: "thread-main",
            rows: rows,
            lastVisitedAt: base.addingTimeInterval(40),
            hasUnreadAtOpen: true
        )
        let service = Build17ParityBotService(bots: [bot], snapshots: ["thread-main": snapshot])
        let localStore = GoatBotLocalReadStore()
        let vm = GoatBotFullViewModel(service: service, now: { base.addingTimeInterval(200) }, localReadStore: localStore)

        // Start while screen is NOT yet seen: no mark_read RPC should fire before screen is actively seen.
        await vm.start()
        try await waitUntil { vm.loadPhase == .loaded }
        let callsBeforeFocus = await service.markReadCalls.count
        XCTAssertEqual(callsBeforeFocus, 0, "Must not persist visit before screen is focused and reading")

        // Screen becomes focused and actively reading -> captures visit snapshot BEFORE persisting visit!
        vm.setScreenVisibility(focused: true, reading: true)
        XCTAssertEqual(vm.unreadDividerRowID, "b2")
        XCTAssertEqual(vm.unreadCount, 2)
        XCTAssertTrue(vm.chatListItems.contains(where: { $0.id == GoatBotFeedRules.unreadDividerID }))

        try await waitUntil { await service.markReadCalls.count == 1 }
        let recordedCalls = await service.markReadCalls
        XCTAssertEqual(recordedCalls.first?.chatID, "thread-main")
        XCTAssertEqual(recordedCalls.first?.visitedAt, base.addingTimeInterval(140))

        // Persisting visit must NOT erase the "New" divider during this same visit!
        XCTAssertEqual(vm.unreadDividerRowID, "b2")
        XCTAssertEqual(vm.unreadCount, 2)

        // When divider is offscreen above viewport at bottom -> top unread pill surfaces!
        vm.markUnreadDividerHidden(isAtBottom: true)
        XCTAssertEqual(vm.topUnreadPillCount, 2)
        vm.jumpToUnreadDivider()
        XCTAssertNil(vm.topUnreadPillCount, "Jumping settles the top pill while keeping the divider")
        XCTAssertEqual(vm.unreadDividerRowID, "b2")

        // Sending a user message clears the "New" divider for everything marked so far.
        vm.composerText = "Thanks!"
        vm.send()
        XCTAssertNil(vm.unreadDividerRowID)
        XCTAssertFalse(vm.chatListItems.contains(where: { $0.id == GoatBotFeedRules.unreadDividerID }))

        // Stepping inactive (reading: false) and receiving a new bot reply marks it unread upon return!
        vm.setScreenVisibility(focused: true, reading: false)
        let inactiveReply = GoatBotChatRow(id: "b4", kind: .bot, text: "Arrived while inactive", createdAt: base.addingTimeInterval(260))
        await service.yield(.insertRow(inactiveReply), chatID: "thread-main")
        try await waitUntil { vm.rows.contains(where: { $0.id == "b4" }) }
        let callsWhileInactive = await service.markReadCalls.count
        XCTAssertEqual(callsWhileInactive, 1, "Must not call markChatRead while screen is inactive")
        XCTAssertEqual(vm.unreadDividerRowID, "b4")
        XCTAssertEqual(vm.unreadCount, 1)

        // Returning active persists the new visit while keeping the away unread divider visible.
        vm.setScreenVisibility(focused: true, reading: true)
        try await waitUntil { await service.markReadCalls.count == 2 }
        XCTAssertEqual(vm.unreadDividerRowID, "b4")
    }

    @MainActor
    func testS102_NewBelowPillTracksScrolledUpRepliesIgnoresOlderHistoryAndClearsOnJump() async throws {
        let base = Date(timeIntervalSince1970: 1_760_000_000)
        let initialRows: [GoatBotChatRow] = [
            GoatBotChatRow(id: "u1", kind: .user, text: "Earlier", createdAt: base),
            GoatBotChatRow(id: "b1", kind: .bot, text: "Reply 1", createdAt: base.addingTimeInterval(10)),
        ]
        let bot = makeBot()
        let snapshot = GoatBotChatSnapshot(
            botID: bot.id,
            chatID: "thread-main",
            rows: initialRows,
            hasMoreHistory: true,
            oldestSeq: 10
        )
        let service = Build17ParityBotService(bots: [bot], snapshots: ["thread-main": snapshot])
        await service.setOlderSnapshot(
            GoatBotChatSnapshot(
                botID: bot.id,
                chatID: "thread-main",
                rows: [
                    GoatBotChatRow(id: "b0", kind: .bot, text: "Older history bot reply", createdAt: base.addingTimeInterval(-300)),
                ],
                hasMoreHistory: false,
                oldestSeq: 1
            ),
            for: "thread-main"
        )

        let vm = GoatBotFullViewModel(service: service, localReadStore: GoatBotLocalReadStore())
        vm.setScreenVisibility(focused: true, reading: true)
        await vm.start()
        try await waitUntil { vm.loadPhase == .loaded }
        XCTAssertEqual(vm.newBelowCount, 0)

        // Scroll up away from the bottom.
        vm.handleFeedScrollPosition(atEnd: false)

        // Prepending older history must NEVER increment new-below count!
        await vm.loadOlderHistory()
        XCTAssertEqual(vm.newBelowCount, 0, "Older history prepended above must not count as new below")

        // New streaming bot reply arrives below -> counts once even across delta appends.
        let reply2 = GoatBotChatRow(id: "b2", kind: .bot, text: "Part 1", createdAt: base.addingTimeInterval(30), isStreaming: true)
        await service.yield(.insertRow(reply2), chatID: "thread-main")
        try await waitUntil { vm.rows.contains(where: { $0.id == "b2" }) }
        XCTAssertEqual(vm.newBelowCount, 1)

        await service.yield(.appendText(rowID: "b2", offset: 6, text: " + Part 2"), chatID: "thread-main")
        await service.yield(.finishRow(rowID: "b2"), chatID: "thread-main")
        try await waitUntil { vm.rows.first(where: { $0.id == "b2" })?.isStreaming == false }
        XCTAssertEqual(vm.newBelowCount, 1, "Streaming updates on the same row must count only once")

        // Second bot reply arrives below -> count becomes 2.
        let reply3 = GoatBotChatRow(id: "b3", kind: .bot, text: "Done!", createdAt: base.addingTimeInterval(40))
        await service.yield(.insertRow(reply3), chatID: "thread-main")
        try await waitUntil { vm.rows.contains(where: { $0.id == "b3" }) }
        XCTAssertEqual(vm.newBelowCount, 2)

        // Tapping jump-to-newest clears the pill immediately.
        vm.jumpToNewest()
        XCTAssertEqual(vm.newBelowCount, 0)
    }

    // MARK: - 2. P0 S1-03: Real Bot Chat Question Cards

    func testS103_PageProjectionProjectsStructuredQuestionsAndInlineOptions() throws {
        let page: [String: Any] = [
            "hasMore": false,
            "lines": [
                [
                    "seq": 1,
                    "type": "checkpoint",
                    "at": "2026-12-21T10:00:00Z",
                    "fold": [
                        "openRequests": [
                            [
                                "requestId": "req-q1",
                                "kind": "question",
                                "summary": "Pick target",
                                "dismissible": true,
                            ],
                            [
                                "requestId": "req-dec1",
                                "kind": "decision",
                                "title": "Deploy to production?",
                                "options": [
                                    ["id": "ship", "label": "Ship now", "description": "Promote current build"],
                                    ["id": "hold", "label": "Hold"],
                                ],
                                "allowCustomAnswer": true,
                            ],
                            [
                                "requestId": "req-app1",
                                "kind": "approval",
                                "summary": "Run git status",
                            ],
                        ],
                    ],
                ],
                [
                    "seq": 2,
                    "type": "request.opened",
                    "at": "2026-12-21T10:00:05Z",
                    "requestId": "req-q1",
                    "kind": "question",
                    "dismissible": true,
                    "item": [
                        "questions": [
                            [
                                "id": "q-env",
                                "header": "Environment",
                                "question": "Which target should I build?",
                                "multiSelect": false,
                                "allowCustomAnswer": true,
                                "options": [
                                    ["label": "Staging", "value": "staging", "description": "Internal QA"],
                                    ["label": "Production", "value": "prod"],
                                ],
                            ],
                            [
                                "id": "q-checks",
                                "header": "Checks",
                                "question": "Which verification suites?",
                                "multiSelect": true,
                                "allowCustomAnswer": true,
                                "options": [
                                    ["label": "Unit tests", "value": "unit"],
                                    ["label": "UI snapshot", "value": "snapshot"],
                                ],
                            ],
                        ],
                    ],
                ],
                [
                    "seq": 3,
                    "type": "request.opened",
                    "at": "2026-12-21T10:00:06Z",
                    "requestId": "req-q-resolved",
                    "kind": "question",
                    "question": "Already answered?",
                    "options": ["Yes", "No"],
                ],
                [
                    "seq": 4,
                    "type": "request.resolved",
                    "at": "2026-12-21T10:00:07Z",
                    "requestId": "req-q-resolved",
                ],
                [
                    "seq": 5,
                    "type": "user.notified",
                    "at": "2026-12-21T10:00:10Z",
                    "kind": "result",
                    "text": "Should I open a draft PR?",
                    "options": ["Yes, draft PR", "Keep local"],
                ],
            ],
        ]
        let data = try JSONSerialization.data(withJSONObject: page)
        let json = try XCTUnwrap(String(data: data, encoding: .utf8))

        let snap = GoatBotPageProjection.project(
            pageJSON: json,
            activeMarkdownOverride: nil,
            botID: "env-mac::bot-main",
            chatID: "thread-main",
            canOperate: true
        )

        // Approvals and questions stay cleanly separated.
        XCTAssertEqual(snap.approvals.map(\.requestID), ["req-app1"])
        XCTAssertEqual(snap.questions.map(\.requestID), ["req-q1", "req-dec1"])

        // Rich `request.opened` payload upgraded the sparse checkpoint entry for `req-q1`.
        let q1 = try XCTUnwrap(snap.questions.first(where: { $0.requestID == "req-q1" }))
        XCTAssertEqual(q1.kind, .question)
        XCTAssertTrue(q1.dismissible)
        XCTAssertEqual(q1.questions.count, 2)
        XCTAssertEqual(q1.questions[0].id, "q-env")
        XCTAssertFalse(q1.questions[0].multiSelect)
        XCTAssertTrue(q1.questions[0].allowCustomAnswer)
        XCTAssertEqual(q1.questions[0].options.map(\.submitValue), ["staging", "prod"])
        XCTAssertEqual(q1.questions[1].id, "q-checks")
        XCTAssertTrue(q1.questions[1].multiSelect)
        XCTAssertEqual(q1.questions[1].options.map(\.submitValue), ["unit", "snapshot"])

        // Durable decision also projected cleanly.
        let dec1 = try XCTUnwrap(snap.questions.first(where: { $0.requestID == "req-dec1" }))
        XCTAssertEqual(dec1.kind, .decision)
        XCTAssertEqual(dec1.questions.first?.id, "goat2:decision")
        XCTAssertEqual(dec1.questions.first?.options.map(\.submitValue), ["ship", "hold"])

        // Inline options projected on bot message row.
        let inlineRow = try XCTUnwrap(snap.rows.last)
        XCTAssertEqual(inlineRow.options, ["Yes, draft PR", "Keep local"])
    }

    @MainActor
    func testS103_InteractiveQuestionSelectionCustomSomethingElseSubmitAndDismiss() async throws {
        let qRequest = GoatBotQuestionRequest(
            requestID: "req-q1",
            kind: .question,
            questions: [
                ThreadUserInputQuestion(
                    id: "q-single",
                    header: "Mode",
                    question: "Pick one mode",
                    options: [
                        ThreadUserInputOption(label: "Fast", value: "fast"),
                        ThreadUserInputOption(label: "Thorough", value: "thorough"),
                    ],
                    multiSelect: false,
                    allowCustomAnswer: true,
                    required: true
                ),
                ThreadUserInputQuestion(
                    id: "q-multi",
                    header: "Platforms",
                    question: "Which platforms?",
                    options: [
                        ThreadUserInputOption(label: "iOS", value: "ios"),
                        ThreadUserInputOption(label: "Android", value: "android"),
                    ],
                    multiSelect: true,
                    allowCustomAnswer: true,
                    required: true
                ),
            ],
            dismissible: true,
            canRespond: true,
            canOperate: true
        )
        let qDismiss = GoatBotQuestionRequest(
            requestID: "req-q2",
            kind: .question,
            questions: [
                ThreadUserInputQuestion(
                    id: "q-opt",
                    header: "",
                    question: "Optional note?",
                    options: [ThreadUserInputOption(label: "Skip", value: "skip")],
                    multiSelect: false,
                    allowCustomAnswer: true,
                    required: true
                ),
            ],
            dismissible: true,
            canRespond: true,
            canOperate: true
        )

        let bot = makeBot()
        let snapshot = GoatBotChatSnapshot(
            botID: bot.id,
            chatID: "thread-main",
            rows: [GoatBotChatRow(id: "b1", kind: .bot, text: "Need your input", createdAt: Date(), options: ["Option A", "Option B"])],
            questions: [qRequest, qDismiss]
        )
        let service = Build17ParityBotService(bots: [bot], snapshots: ["thread-main": snapshot])
        let vm = GoatBotFullViewModel(service: service, localReadStore: GoatBotLocalReadStore())
        await vm.start()
        try await waitUntil { vm.loadPhase == .loaded }

        // Cannot submit until all required questions are answered.
        XCTAssertFalse(vm.canSubmitQuestion(qRequest))

        // Single-select + multi-select.
        vm.toggleQuestionOption(requestID: "req-q1", questionID: "q-single", optionValue: "fast")
        vm.toggleQuestionOption(requestID: "req-q1", questionID: "q-multi", optionValue: "ios")
        vm.toggleQuestionOption(requestID: "req-q1", questionID: "q-multi", optionValue: "android")
        XCTAssertTrue(vm.canSubmitQuestion(qRequest))
        XCTAssertEqual(vm.resolvedQuestionAnswers(for: qRequest), [
            "q-single": .text("fast"),
            "q-multi": .choices(["ios", "android"]),
        ])

        // Typing "Something else" custom text overrides option selection for `q-single`.
        vm.setQuestionCustomAnswer(requestID: "req-q1", questionID: "q-single", text: "Custom hybrid mode")
        XCTAssertEqual(vm.resolvedQuestionAnswers(for: qRequest), [
            "q-single": .text("Custom hybrid mode"),
            "q-multi": .choices(["ios", "android"]),
        ])

        // Submit sends structured answers and clears the card.
        await vm.submitQuestion(qRequest)
        let submitted = await service.answeredQuestions
        XCTAssertEqual(submitted.count, 1)
        XCTAssertEqual(submitted.first?.requestID, "req-q1")
        XCTAssertEqual(submitted.first?.answers["q-single"], .text("Custom hybrid mode"))
        XCTAssertEqual(submitted.first?.answers["q-multi"], .choices(["ios", "android"]))
        XCTAssertFalse(vm.questions.contains(where: { $0.requestID == "req-q1" }))

        // Dismiss removes `req-q2` and calls `dismissQuestion`.
        await vm.dismissQuestion(qDismiss)
        let dismissed = await service.dismissedQuestions
        XCTAssertEqual(dismissed.count, 1)
        XCTAssertEqual(dismissed.first?.requestID, "req-q2")
        XCTAssertTrue(vm.questions.isEmpty)

        // Inline question option pick + "Something else" composer focus request.
        let initialFocusRev = vm.composerFocusRequestRevision
        vm.requestComposerFocusForCustomAnswer()
        XCTAssertEqual(vm.composerFocusRequestRevision, initialFocusRev + 1)

        vm.pickInlineQuestionOption("Option A")
        try await waitUntil { await service.sentMessages.contains("Option A") }
    }

    // MARK: - 3. P0 S1-04: Empty-Draft Waveform Launches LiveVoiceV2Overlay

    func testS104_EmptyDraftWaveformLaunchesLiveVoiceNotDictation() throws {
        let composerSource = try String(
            contentsOf: Self.botsChatRoot.appendingPathComponent("GoatBotComposerViews.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(
            composerSource.contains("if !staticLayout { startDictation() }"),
            "Empty-draft waveform button must launch LiveVoiceV2Overlay, not plain startDictation()"
        )
        XCTAssertTrue(
            composerSource.contains("viewModel.presentLiveVoice()"),
            "Empty-draft waveform button must call viewModel.presentLiveVoice()"
        )
    }

    @MainActor
    func testS104_TrailingActionResolverAndLiveVoiceTargetPresentation() async throws {
        let bot = makeBot(id: "env-mac::bot-main", name: "GOAT Bot", machineID: "env-mac", isConnected: true, chatID: "env-mac::thread-main")
        let snapshot = GoatBotChatSnapshot(botID: bot.id, chatID: "env-mac::thread-main", rows: [])
        let service = Build17ParityBotService(bots: [bot], snapshots: ["env-mac::thread-main": snapshot])
        let vm = GoatBotFullViewModel(service: service, localReadStore: GoatBotLocalReadStore())

        var presentedTargets: [LiveVoiceV2Target] = []
        vm.onPresentLiveVoice = { presentedTargets.append($0) }

        await vm.start()
        try await waitUntil { vm.loadPhase == .loaded }

        // Target strips host scope prefix so `LiveVoiceV2TargetRefBuilder` accepts it cleanly.
        let target = try XCTUnwrap(vm.liveVoiceTarget)
        XCTAssertEqual(target.environmentID, "env-mac")
        XCTAssertEqual(target.botID, "bot-main")
        XCTAssertEqual(target.threadID, "thread-main")
        XCTAssertEqual(target.targetRef, "bot:bot-main:thread:thread-main")

        // Empty draft + idle -> waveform launches LiveVoiceV2.
        let idleDictation = ComposerDictationButtons.resolve(state: .idle, isAvailable: true)
        let emptyAction = GoatBotComposerTrailingAction.resolve(
            showsStop: false,
            staticLayout: false,
            dictationButtons: idleDictation,
            hasDraft: false,
            chatCanSend: true,
            canSubmit: false,
            liveVoiceTarget: target,
            dictationPhase: .idle
        )
        XCTAssertEqual(emptyAction, .liveVoice(target, enabled: true))

        // Presenting Live Voice sets overlay presentation state and triggers hook.
        XCTAssertTrue(vm.presentLiveVoice())
        XCTAssertEqual(presentedTargets, [target])
        XCTAssertEqual(vm.liveVoicePresentation?.target, target)
        XCTAssertTrue(vm.isLiveVoicePresented)
        vm.dismissLiveVoice()
        XCTAssertFalse(vm.isLiveVoicePresented)

        // Non-empty draft switches trailing action to Send and blocks presentLiveVoice().
        vm.composerText = "Hello"
        XCTAssertFalse(vm.presentLiveVoice())
        let draftAction = GoatBotComposerTrailingAction.resolve(
            showsStop: false,
            staticLayout: false,
            dictationButtons: idleDictation,
            hasDraft: true,
            chatCanSend: true,
            canSubmit: true,
            liveVoiceTarget: target,
            dictationPhase: .idle
        )
        XCTAssertEqual(draftAction, .send(enabled: true))

        // Active turn with empty draft still yields Stop.
        let stopAction = GoatBotComposerTrailingAction.resolve(
            showsStop: true,
            staticLayout: false,
            dictationButtons: idleDictation,
            hasDraft: false,
            chatCanSend: true,
            canSubmit: false,
            liveVoiceTarget: target,
            dictationPhase: .idle
        )
        XCTAssertEqual(stopAction, .stop)

        // Active dictation recording yields Stop-and-Send (dictation mic path preserved).
        let recordingButtons = ComposerDictationButtons.resolve(
            state: VoiceInputState(phase: .recording),
            isAvailable: true
        )
        let recordingAction = GoatBotComposerTrailingAction.resolve(
            showsStop: false,
            staticLayout: false,
            dictationButtons: recordingButtons,
            hasDraft: false,
            chatCanSend: true,
            canSubmit: false,
            liveVoiceTarget: target,
            dictationPhase: .recording
        )
        XCTAssertEqual(recordingAction, .stopAndSendDictation)

        // SwiftUI view smoke instantiation across Light & Dark palettes.
        for palette in [GoatColorPalette.light, GoatColorPalette.dark] {
            _ = GoatBotUnreadDividerView(count: 2).environment(\.goatPalette, palette)
            _ = GoatBotUnreadPillView(count: 2, onJump: {}, onDismiss: {}).environment(\.goatPalette, palette)
            _ = GoatBotNewBelowPillView(count: 1, onPress: {}).environment(\.goatPalette, palette)
            _ = GoatBotLiveVoiceOverlayHost(
                presentation: GoatBotLiveVoicePresentation(target: target, computerName: "Mac Studio"),
                client: nil,
                onDismiss: {}
            ).environment(\.goatPalette, palette)
        }
    }

    // MARK: - 4. R1 C-Gate Regression Proofs (P0-1, P0-2, P0-3, P1-1)

    @MainActor
    func testR1Fixes_MobileBotForwardingDecisionCustomTextAndViewportGeometry() throws {
        // P0-1: `MobileBotForwarding` forwards `goatBotMarkRead`, `goatBotAnswerQuestion`, `goatBotDismissQuestion`.
        let paritySource = try String(
            contentsOf: Self.botsChatRoot.deletingLastPathComponent().appendingPathComponent("LiveGoatCoreClient+BotParity.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(paritySource.contains("extension MobileBotForwarding"))
        XCTAssertTrue(paritySource.contains("mobileLiveClient(self).goatBotMarkRead"))
        XCTAssertTrue(paritySource.contains("mobileLiveClient(self).goatBotAnswerQuestion"))
        XCTAssertTrue(paritySource.contains("mobileLiveClient(self).goatBotDismissQuestion"))

        // P0-2: Durable decision offered option -> `goat2:decision`; typed custom text -> `goat2:decision:text` (`outcome: "answered"`, `text` only).
        let decisionReq = GoatBotQuestionRequest(
            requestID: "req-dec",
            kind: .decision,
            questions: [
                ThreadUserInputQuestion(
                    id: "goat2:decision",
                    header: "Release",
                    question: "Deploy now?",
                    options: [
                        ThreadUserInputOption(label: "Ship now", value: "ship"),
                        ThreadUserInputOption(label: "Hold", value: "hold"),
                    ],
                    multiSelect: false,
                    allowCustomAnswer: true,
                    required: true
                ),
            ]
        )
        let optionWire = GoatBotFullViewModel.encodeWireQuestionAnswers(
            request: decisionReq,
            answers: ["goat2:decision": .text("ship")]
        )
        XCTAssertEqual(optionWire, ["goat2:decision": .text("ship")])

        let customWire = GoatBotFullViewModel.encodeWireQuestionAnswers(
            request: decisionReq,
            answers: ["goat2:decision": .text("Wait until CI is green")]
        )
        XCTAssertEqual(customWire, ["goat2:decision:text": .text("Wait until CI is green")])
        XCTAssertTrue(paritySource.contains("\"goat2:decision:text\""))
        XCTAssertTrue(paritySource.contains("payload[\"outcome\"] = \"answered\""))

        // P0-3: Viewport geometry surfaces top unread pill both when divider is unmaterialized in lazy `older`
        // AND when materialized above viewport in eager `trailing` window, settling only upon real intersection.
        let unmaterialized = GoatBotUnreadViewportState.evaluate(
            dividerFrame: nil,
            viewportHeight: 600,
            hasDivider: true,
            isAtBottom: true,
            contentFits: false
        )
        XCTAssertFalse(unmaterialized.visible)
        XCTAssertTrue(unmaterialized.aboveViewport)

        let materializedAbove = GoatBotUnreadViewportState.evaluate(
            dividerFrame: CGRect(x: 0, y: -80, width: 358, height: 32),
            viewportHeight: 600,
            hasDivider: true,
            isAtBottom: true,
            contentFits: false
        )
        XCTAssertFalse(materializedAbove.visible)
        XCTAssertTrue(materializedAbove.aboveViewport)

        let intersecting = GoatBotUnreadViewportState.evaluate(
            dividerFrame: CGRect(x: 0, y: 40, width: 358, height: 32),
            viewportHeight: 600,
            hasDivider: true,
            isAtBottom: false,
            contentFits: false
        )
        XCTAssertTrue(intersecting.visible)
        XCTAssertFalse(intersecting.aboveViewport)

        // P1-1: `GoatBotChatView` guards `scenePhase` and `isCoveredBySheet` with `isViewAppeared`.
        let chatViewSource = try String(
            contentsOf: Self.botsChatRoot.appendingPathComponent("GoatBotChatView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(chatViewSource.contains("guard !staticLayout, isViewAppeared else { return }"))
    }

    // MARK: - 5. Coordinator Addendum: 4 Bot Folding Behaviors (1:1 RN Parity)

    @MainActor
    func testFolding1_BotChatCollapsibleStepsMarkAndBoundedOpenStore() throws {
        // Real steps from HostFrame::Page project into `beforeRow[rowID]` and `trailing`, never mocked.
        let page: [String: Any] = [
            "hasMore": false,
            "lines": [
                ["seq": 1, "type": "run.started", "runId": "run-1", "at": "2026-12-21T10:00:00Z"],
                [
                    "seq": 2, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T10:00:02Z",
                    "item": [
                        "id": "step-read", "type": "command_execution", "status": "completed",
                        "command": "cat README.md",
                        "commandActions": [["type": "read", "path": "docs/README.md"]],
                    ],
                ],
                [
                    "seq": 3, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T10:00:03Z",
                    "item": [
                        "id": "step-fail", "type": "command_execution", "status": "failed",
                        "command": "swift test", "exitCode": 1,
                    ],
                ],
                [
                    "seq": 4, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T10:00:04Z",
                    "item": [
                        "id": "step-report", "type": "dynamic_tool", "toolName": "goat_thread_report_result",
                        "status": "completed",
                    ],
                ],
                [
                    "seq": 5, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T10:00:05Z",
                    "item": ["id": "reason-old", "type": "reasoning", "deferredWork": ["count": 3]],
                ],
                [
                    "seq": 6, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T10:00:08Z",
                    "item": ["id": "bot-1", "type": "assistant_message", "text": "Finished running checks."],
                ],
                [
                    "seq": 7, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T10:00:10Z",
                    "item": [
                        "id": "chip-remote", "type": "notification",
                        "ledgerTask": ["worker": ["host": "mac-mini", "environmentId": "env-mini"]],
                    ],
                ],
                [
                    "seq": 8, "type": "item.completed", "runId": "run-1", "at": "2026-12-21T10:00:12Z",
                    "item": ["id": "bot-2", "type": "assistant_message", "text": "Remote task done."],
                ],
                [
                    "seq": 9, "type": "item.started", "runId": "run-1", "at": "2026-12-21T10:00:15Z",
                    "item": ["id": "step-live", "type": "web_search", "query": "SwiftUI scrollTargetLayout"],
                ],
            ],
        ]
        let data = try JSONSerialization.data(withJSONObject: page)
        let json = try XCTUnwrap(String(data: data, encoding: .utf8))
        let snap = GoatBotPageProjection.project(
            pageJSON: json,
            activeMarkdownOverride: nil,
            botID: "env-mac::bot-main",
            chatID: "thread-main",
            canOperate: true
        )

        // First bot reply carries 2 real steps (report tool filtered out!) + `earlier: true` + `failedCount: 1`.
        guard case .steps(let line1)? = snap.activityPlacement.beforeRow["bot-1"] else {
            return XCTFail("Expected .steps mark before bot-1")
        }
        XCTAssertEqual(line1.steps.map(\.id), ["step-read", "step-fail"])
        XCTAssertEqual(line1.failedCount, 1)
        XCTAssertTrue(line1.earlier)
        XCTAssertTrue(line1.summary.contains("plus earlier work"))

        // Second bot reply carries `.elsewhere(host: "mac-mini")`.
        XCTAssertEqual(snap.activityPlacement.beforeRow["bot-2"], .elsewhere(host: "mac-mini"))
        XCTAssertEqual(
            GoatBotActivityStepSummary.elsewhereCaption(host: "mac-mini", locale: Locale(identifier: "en")),
            "Steps ran on mac-mini"
        )
        XCTAssertEqual(
            GoatBotActivityStepSummary.elsewhereCaption(host: nil, locale: Locale(identifier: "en")),
            "Steps ran on another server"
        )

        // Trailing live step sits at the bottom while running.
        guard case .steps(let trailing)? = snap.activityPlacement.trailing else {
            return XCTFail("Expected trailing live .steps mark")
        }
        XCTAssertTrue(trailing.live)
        XCTAssertEqual(trailing.steps.map(\.state), [.running])

        // Bounded open-state store: default collapsed, caps at 50 keys per conversation and 5 conversations.
        var store = GoatBotActivityMarksStore()
        XCTAssertFalse(store.isOpen(key: line1.key, in: "conv-1"))
        for idx in 0..<55 {
            store.toggle(key: "k-\(idx)", in: "conv-1")
        }
        XCTAssertEqual(store.openCount(in: "conv-1"), GoatBotActivityMarksStore.maxOpenKeysPerConversation)
        XCTAssertFalse(store.isOpen(key: "k-0", in: "conv-1"))
        XCTAssertTrue(store.isOpen(key: "k-54", in: "conv-1"))

        for convIdx in 2...7 {
            store.toggle(key: "k-a", in: "conv-\(convIdx)")
        }
        XCTAssertEqual(store.trackedConversationCount, GoatBotActivityMarksStore.maxConversations)
        XCTAssertFalse(store.isOpen(key: "k-54", in: "conv-1"), "Oldest conversation must be evicted past 5")

        // Collapsible bubble rule matches RN `GoatBotCollapsibleBubble.tsx`.
        XCTAssertFalse(GoatBotBubbleCollapseRules.shouldCollapse(text: String(repeating: "a", count: 500), isStreaming: false))
        XCTAssertTrue(GoatBotBubbleCollapseRules.shouldCollapse(text: String(repeating: "a", count: 501), isStreaming: false))
        XCTAssertFalse(GoatBotBubbleCollapseRules.shouldCollapse(text: String(repeating: "a", count: 600), isStreaming: true))
        XCTAssertTrue(GoatBotBubbleCollapseRules.shouldCollapse(text: Array(repeating: "line", count: 13).joined(separator: "\n"), isStreaming: false))

        // View smoke instantiation.
        _ = GoatBotStepsMarkView(mark: .steps(line1), isOpen: true, onToggle: { _ in })
        _ = GoatBotStepsMarkView(mark: .elsewhere(host: nil), isOpen: false, onToggle: { _ in })
    }

    @MainActor
    func testFolding2_BotTaskCardLongSummaryFoldRulesAndLocalization() {
        XCTAssertFalse(GoatBotTaskSummaryFold.isLong("Short summary"))
        XCTAssertFalse(GoatBotTaskSummaryFold.isLong(String(repeating: "x", count: 160)))
        XCTAssertTrue(GoatBotTaskSummaryFold.isLong(String(repeating: "x", count: 161)))
        XCTAssertFalse(GoatBotTaskSummaryFold.isLong("l1\nl2\nl3\nl4"))
        XCTAssertTrue(GoatBotTaskSummaryFold.isLong("l1\nl2\nl3\nl4\nl5"))

        XCTAssertEqual(GoatBotHomeL10n.showMore(locale: Locale(identifier: "en")), "Show more")
        XCTAssertEqual(GoatBotHomeL10n.showLess(locale: Locale(identifier: "en")), "Show less")
        XCTAssertEqual(GoatBotHomeL10n.showMore(locale: Locale(identifier: "ko")), "더 보기")
        XCTAssertEqual(GoatBotHomeL10n.showLess(locale: Locale(identifier: "ko")), "접기")

        _ = GoatBotTaskSummaryView(workKey: "task-1", summary: String(repeating: "word ", count: 50))
    }

    @MainActor
    func testFolding3_BotHomeWorkFinishedSnoozedAndExpandableDetailsFold() {
        func makeThread(id: String, title: String, status: ThreadListStatus, preview: String = "") -> ThreadSummary {
            ThreadSummary(
                id: id,
                title: title,
                projectName: "goat",
                machineName: "Mac",
                previewText: preview,
                runState: status.runState,
                unreadCount: 0,
                isPinned: false,
                isArchived: false,
                isOwnedAgent: false,
                machineID: "env-mac",
                status: status,
                projectID: "proj-1"
            )
        }

        let childThread = makeThread(id: "child-1", title: "Run unit tests", status: .ready)
        let items: [GoatBotHomeWorkItem] = [
            GoatBotHomeWorkItem(
                thread: makeThread(id: "run-1", title: "Active PR fix", status: .working, preview: String(repeating: "detail ", count: 30)),
                childThreads: [childThread],
                activityEntries: [GoatBotHomeWorkItem.ActivityEntry(id: "act-1", text: "Started worker", actorLabel: "Bot")]
            ),
            GoatBotHomeWorkItem(thread: makeThread(id: "wait-1", title: "Needs input", status: .input)),
            GoatBotHomeWorkItem(thread: makeThread(id: "fin-1", title: "Finished 1", status: .ready)),
            GoatBotHomeWorkItem(thread: makeThread(id: "fin-2", title: "Finished 2", status: .ready)),
            GoatBotHomeWorkItem(thread: makeThread(id: "fin-3", title: "Finished 3", status: .ready)),
            GoatBotHomeWorkItem(thread: makeThread(id: "fin-4", title: "Finished 4", status: .ready)),
            GoatBotHomeWorkItem(thread: makeThread(id: "snz-1", title: "Snoozed 1", status: .ready), isSnoozed: true),
            GoatBotHomeWorkItem(thread: makeThread(id: "snz-2", title: "Snoozed 2", status: .ready), isSnoozed: true),
        ]

        let bot = makeBot()
        let service = Build17ParityBotService(bots: [bot], snapshots: ["thread-main": GoatBotChatSnapshot(botID: bot.id, chatID: "thread-main", rows: [])])
        let vm = GoatBotFullViewModel(service: service, localReadStore: GoatBotLocalReadStore())
        vm.setHomeWorkItems(items)

        let partition = vm.homeWorkPartition
        XCTAssertEqual(partition.running.map(\.id), ["run-1"])
        XCTAssertEqual(partition.waiting.map(\.id), ["wait-1"])
        XCTAssertEqual(partition.finished.map(\.id), ["fin-1", "fin-2", "fin-3", "fin-4"])
        XCTAssertEqual(partition.snoozed.map(\.id), ["snz-1", "snz-2"])

        // Finished rows collapse past 2 by default.
        XCTAssertFalse(vm.showAllFinishedWork)
        XCTAssertTrue(partition.hasCollapsedFinished)
        XCTAssertEqual(partition.visibleFinished(showAllFinished: vm.showAllFinishedWork).map(\.id), ["fin-1", "fin-2"])
        XCTAssertFalse(vm.isWorkRowCollapsed("fin-2"))
        XCTAssertTrue(vm.isWorkRowCollapsed("fin-3"))

        vm.toggleFinishedWork()
        XCTAssertTrue(vm.showAllFinishedWork)
        XCTAssertFalse(vm.isWorkRowCollapsed("fin-3"))
        XCTAssertEqual(partition.visibleFinished(showAllFinished: vm.showAllFinishedWork).count, 4)

        // Per-task "Show work" / "Hide work" + collapsible "Activity" section.
        XCTAssertFalse(vm.isWorkDetailsExpanded("run-1"))
        vm.toggleWorkDetails("run-1")
        XCTAssertTrue(vm.isWorkDetailsExpanded("run-1"))
        XCTAssertFalse(vm.isWorkActivityExpanded("run-1"))
        vm.toggleWorkActivity("run-1")
        XCTAssertTrue(vm.isWorkActivityExpanded("run-1"))
        vm.toggleWorkDetails("run-1")
        XCTAssertFalse(vm.isWorkDetailsExpanded("run-1"))

        // Snoozed section defaults collapsed and toggles cleanly.
        XCTAssertFalse(vm.showSnoozedWork)
        vm.toggleSnoozedWork()
        XCTAssertTrue(vm.showSnoozedWork)

        _ = GoatBotHomeWorkSectionView(viewModel: vm)
    }

    @MainActor
    func testFolding4_BotsRosterHiddenBotsFoldDefaultClosedAndToggle() {
        let suiteName = "Build17HiddenBotsTest.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let bots: [BotRosterItem] = [
            BotRosterItem(id: "bot-main", name: "GOAT Bot", roleSummary: "Main", machineID: "env-1", activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: "t-main"),
            BotRosterItem(id: "bot-scout", name: "Scout", roleSummary: "Research", machineID: "env-1", activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: "t-scout"),
            BotRosterItem(id: "bot-ops", name: "Ops", roleSummary: "Deploy", machineID: "env-1", activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: "t-ops"),
        ]

        let vm = BotsViewModel(
            pinStore: UserDefaultsBotPinStore(defaults: defaults),
            hiddenStore: UserDefaultsBotHiddenStore(defaults: defaults),
            rosterCache: BotRosterDiskCache(defaults: defaults),
            computerID: "env-1"
        )
        XCTAssertFalse(vm.hiddenOpen, "Hidden bots section must default collapsed")

        // Main bot cannot be hidden.
        vm.hide(botID: "bot-main", in: bots)
        XCTAssertTrue(vm.sections(for: bots).hidden.isEmpty)

        // Member bot hides cleanly into `sections.hidden` and leaves pinned/unpinned.
        vm.hide(botID: "bot-scout", in: bots)
        let afterHide = vm.sections(for: bots)
        XCTAssertEqual(afterHide.hidden.map(\.id), ["bot-scout"])
        XCTAssertFalse(afterHide.pinned.contains(where: { $0.id == "bot-scout" }))
        XCTAssertFalse(afterHide.unpinned.contains(where: { $0.id == "bot-scout" }))

        // Toggle expands/collapses hidden bots in place.
        vm.toggleHiddenBots()
        XCTAssertTrue(vm.hiddenOpen)
        vm.toggleHiddenBots()
        XCTAssertFalse(vm.hiddenOpen)

        // Unhide restores member bot to visible roster.
        vm.unhide(botID: "bot-scout")
        XCTAssertTrue(vm.sections(for: bots).hidden.isEmpty)

        XCTAssertEqual(GoatBotHomeL10n.hiddenBotsTitle(count: 2, locale: Locale(identifier: "en")), "Hidden bots (2)")
        XCTAssertEqual(GoatBotHomeL10n.hiddenBotsTitle(count: 2, locale: Locale(identifier: "ko")), "숨긴 봇 (2)")
    }

    // MARK: - 6. R2 Review & Perf Note Runtime Regression Guards

    @MainActor
    func testR2_RuntimeForwardingAnchorJumpQuestionDedupViewportAndWorkReset() async throws {
        // R2 P2-4 (P0-1 runtime proof): Existential `any GoatBotClientCalls` dispatch on
        // `CutoverGatedGoatCoreClient` must route through `MobileBotForwarding` -> `mobileLiveClient(self)`
        // -> `ensureCutoverAllowed`, never silently no-oping `goatBotMarkRead` or hitting default
        // `coreBindingNotAttached(operation: "goatBotAnswerQuestion")`.
        func makeCutoverGate(unlocked: Bool) -> BootstrapCutoverGate {
            let protectedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: unlocked))
            let reader = LegacyExpoSecureStoreReader(
                accessGroup: "test.b17.bots.\(UUID().uuidString)",
                backend: InMemoryKeychainBackend(),
                protectedDataGate: protectedData
            )
            return BootstrapCutoverGate(
                migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData)
            )
        }

        let lockedClient: any GoatBotClientCalls = CutoverGatedGoatCoreClient(
            underlying: PreviewGoatCoreClient(),
            cutoverGate: makeCutoverGate(unlocked: false)
        )
        do {
            try await lockedClient.goatBotMarkRead(botID: "env-1::bot-main", chatID: "t-1", visitedAt: Date())
            XCTFail("Locked cutover gate must block goatBotMarkRead via MobileBotForwarding (not silent no-op)")
        } catch let error as GoatCoreError {
            XCTAssertTrue(error.localizedDescription.contains("Unlock your iPhone"), "Unexpected error: \(error)")
        }
        do {
            try await lockedClient.goatBotAnswerQuestion(
                botID: "env-1::bot-main",
                chatID: "t-1",
                requestID: "req-1",
                answers: ["q1": .text("A")]
            )
            XCTFail("Locked cutover gate must block goatBotAnswerQuestion via MobileBotForwarding")
        } catch let error as GoatCoreError {
            XCTAssertTrue(error.localizedDescription.contains("Unlock your iPhone"), "Unexpected error: \(error)")
        }
        do {
            try await lockedClient.goatBotDismissQuestion(botID: "env-1::bot-main", chatID: "t-1", requestID: "req-1")
            XCTFail("Locked cutover gate must block goatBotDismissQuestion via MobileBotForwarding")
        } catch let error as GoatCoreError {
            XCTAssertTrue(error.localizedDescription.contains("Unlock your iPhone"), "Unexpected error: \(error)")
        }

        let unlockedGate = makeCutoverGate(unlocked: true)
        _ = await unlockedGate.awaitMigration(waitForUnlock: false)
        let unlockedClient: any GoatBotClientCalls = CutoverGatedGoatCoreClient(
            underlying: PreviewGoatCoreClient(),
            cutoverGate: unlockedGate
        )
        do {
            try await unlockedClient.goatBotMarkRead(botID: "env-1::bot-main", chatID: "t-1", visitedAt: Date())
            XCTFail("Unlocked preview client must reach mobileLiveClient(self), not silent default no-op")
        } catch let error as GoatCoreError {
            XCTAssertTrue(error.localizedDescription.contains("live mobile services"), "Unexpected error: \(error)")
        }

        // R2 P1-1: Jumping to unread divider releases bottom-following so geometry updates don't snap back.
        var anchor = GoatBotFeedAnchorState()
        XCTAssertTrue(anchor.isFollowingBottom)
        anchor.releaseBottomFollowForJump()
        XCTAssertFalse(anchor.isFollowingBottom)
        let jumpedUpGeometry = GoatBotFeedScrollGeometry(
            roundedContentHeight: 2400,
            roundedViewportHeight: 600,
            nearBottom: false,
            contentFits: false,
            topFadeBucket: 2
        )
        let oldBottomGeometry = GoatBotFeedScrollGeometry(
            roundedContentHeight: 2400,
            roundedViewportHeight: 600,
            nearBottom: true,
            contentFits: false,
            topFadeBucket: 2
        )
        XCTAssertFalse(
            anchor.handleGeometryChange(old: oldBottomGeometry, new: jumpedUpGeometry),
            "Programmatic jump up must NOT trigger bottom re-anchoring"
        )
        XCTAssertFalse(anchor.isFollowingBottom)

        // R2 P2-1: Unmaterialized divider above viewport stays marked aboveViewport even after scrolling slightly up.
        let scrolledUpBeforeMaterialize = GoatBotUnreadViewportState.evaluate(
            dividerFrame: nil,
            viewportHeight: 600,
            hasDivider: true,
            isAtBottom: false,
            contentFits: false
        )
        XCTAssertFalse(scrolledUpBeforeMaterialize.visible)
        XCTAssertTrue(scrolledUpBeforeMaterialize.aboveViewport)

        // R2 P2-4 (R1 P1-2 runtime proof): Stale snapshot after submit/dismiss does NOT resurrect question card.
        let botA = makeBot(id: "env-mac::bot-a", chatID: "thread-a")
        let botB = makeBot(id: "env-mac::bot-b", chatID: "thread-b")
        let question = GoatBotQuestionRequest(
            requestID: "req-stale",
            kind: .question,
            questions: [
                ThreadUserInputQuestion(
                    id: "q1",
                    header: "Target",
                    question: "Which lane?",
                    options: [ThreadUserInputOption(label: "iOS", value: "ios")],
                    multiSelect: false,
                    allowCustomAnswer: false,
                    required: true
                ),
            ]
        )
        let staleSnapshot = GoatBotChatSnapshot(
            botID: botA.id,
            chatID: "thread-a",
            rows: [GoatBotChatRow(id: "b1", kind: .bot, text: "Pick one", createdAt: Date())],
            questions: [question]
        )
        let service = Build17ParityBotService(
            bots: [botA, botB],
            snapshots: [
                "thread-a": staleSnapshot,
                "thread-b": GoatBotChatSnapshot(botID: botB.id, chatID: "thread-b", rows: []),
            ]
        )
        let vm = GoatBotFullViewModel(service: service, localReadStore: GoatBotLocalReadStore())
        await vm.start()
        try await waitUntil { vm.loadPhase == .loaded }

        // R2 P2-2: Empty-draft Live Voice stays enabled after cancelled / permissionDenied / error dictation.
        let voiceTarget = try XCTUnwrap(vm.liveVoiceTarget)
        let sendCapableDictation = ComposerDictationButtons.resolve(state: .idle, isAvailable: true)
        for nonBusyPhase in [VoiceInputPhase.idle, .cancelled, .permissionDenied, .error] {
            let resolved = GoatBotComposerTrailingAction.resolve(
                showsStop: false,
                staticLayout: false,
                dictationButtons: sendCapableDictation,
                hasDraft: false,
                chatCanSend: true,
                canSubmit: false,
                liveVoiceTarget: voiceTarget,
                dictationPhase: nonBusyPhase
            )
            XCTAssertEqual(
                resolved,
                .liveVoice(voiceTarget, enabled: true),
                "Expected liveVoice enabled for phase \(nonBusyPhase)"
            )
        }
        for busyPhase in [VoiceInputPhase.preparing, .recording, .transcribing] {
            let resolved = GoatBotComposerTrailingAction.resolve(
                showsStop: false,
                staticLayout: false,
                dictationButtons: sendCapableDictation,
                hasDraft: false,
                chatCanSend: true,
                canSubmit: false,
                liveVoiceTarget: voiceTarget,
                dictationPhase: busyPhase
            )
            XCTAssertEqual(
                resolved,
                .liveVoice(voiceTarget, enabled: false),
                "Expected liveVoice disabled during \(busyPhase)"
            )
        }

        XCTAssertEqual(vm.questions.map(\.requestID), ["req-stale"])
        vm.toggleQuestionOption(requestID: "req-stale", questionID: "q1", optionValue: "ios")
        await vm.submitQuestion(question)
        XCTAssertTrue(vm.questions.isEmpty, "Submitting question must optimistically remove it")

        // Refreshing with a stale snapshot that still carries `req-stale` must NOT resurrect it.
        await vm.refreshCurrentChat()
        XCTAssertTrue(vm.questions.isEmpty, "Stale snapshot must not resurrect locally resolved question")

        // R2 P2-3: Switching bots resets Bot Home work fold state.
        vm.toggleFinishedWork()
        vm.toggleSnoozedWork()
        vm.toggleWorkDetails("work-1")
        vm.toggleWorkActivity("work-1")
        XCTAssertTrue(vm.showAllFinishedWork)
        XCTAssertTrue(vm.showSnoozedWork)
        XCTAssertTrue(vm.isWorkDetailsExpanded("work-1"))
        XCTAssertTrue(vm.isWorkActivityExpanded("work-1"))

        vm.open(botID: botB.id)
        XCTAssertFalse(vm.showAllFinishedWork)
        XCTAssertFalse(vm.showSnoozedWork)
        XCTAssertFalse(vm.isWorkDetailsExpanded("work-1"))
        XCTAssertFalse(vm.isWorkActivityExpanded("work-1"))

        // Coordinator Perf Note + R2 P1-2: no unused `.scrollTargetLayout()` in GoatBotChatView,
        // and BotsComponents wires `onHide` via confirmationDialog without `.contextMenu`.
        let chatViewSource = try String(
            contentsOf: Self.botsChatRoot.appendingPathComponent("GoatBotChatView.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(chatViewSource.contains(".scrollTargetLayout()"))
        let botsComponentsSource = try String(
            contentsOf: Self.botsChatRoot.deletingLastPathComponent().appendingPathComponent("Tab/BotsComponents.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(botsComponentsSource.contains("onHide(entry)"))
        XCTAssertFalse(botsComponentsSource.contains(".contextMenu"))
    }

    // MARK: - Helpers

    @MainActor
    private func waitUntil(
        timeoutSeconds: TimeInterval = 2.0,
        condition: @escaping () async -> Bool
    ) async throws {
        let deadline = Date().addingTimeInterval(timeoutSeconds)
        while Date() < deadline {
            if await condition() { return }
            try await Task.sleep(nanoseconds: 10_000_000) // discipline-allow: test-fixed-sleep bounded in-process condition poll helper
        }
        XCTFail("Timed out waiting for condition")
    }
}

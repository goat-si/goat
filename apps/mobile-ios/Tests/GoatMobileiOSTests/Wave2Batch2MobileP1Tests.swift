import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

@MainActor
final class Wave2Batch2MobileP1Tests: XCTestCase {

    // MARK: - P1 #7: GoatBotOutbox transient drops & timeout queue protection

    private func makeRecord(key: String, text: String, env: String = "env-mac", chat: String = "chat-1") -> GoatBotOutboxRecord {
        GoatBotOutboxRecord(
            clientKey: key,
            text: text,
            createdAt: Date().ISO8601Format(),
            bot: .init(environmentId: env, threadId: chat),
            serviceBotID: "goat"
        )
    }

    private func waitUntil(_ condition: @MainActor () async -> Bool, maxTicks: Int = 200) async {
        for _ in 0..<maxTicks {
            if await condition() { return }
            await Task.yield()
        }
    }

    private func settleOutboxDrain() async {
        for _ in 0..<40 {
            await Task.yield()
        }
    }

    func testGoatBotOutboxDoesNotFailTransientDropAndPreservesFifoOrder() async throws {
        let outbox = GoatBotOutbox()
        let calls = Build23BotCalls(answers: false)
        let service = ClientGoatBotFullService(calls: calls)

        var outcomes: [(String, GoatBotOutbox.Outcome)] = []
        let obs = outbox.observe { key, outcome in outcomes.append((key, outcome)) }
        defer { _ = obs }

        try outbox.submit(makeRecord(key: "local-1", text: "First"), attachments: [])
        try outbox.submit(makeRecord(key: "local-2", text: "Second"), attachments: [])

        outbox.pump(environmentID: "env-mac", chatID: "chat-1", service: service)
        await calls.waitForSends(1)
        await calls.answer(throwing: .environmentOffline(environmentID: "env-mac"))
        await waitUntil {
            outbox.entries(environmentID: "env-mac", chatID: "chat-1").map(\.state) == [.waiting, .waiting]
        }
        await settleOutboxDrain()

        // Transient offline drop must NOT fail local-1, must NOT touch local-2, and must keep FIFO order.
        let entriesAfterDrop = outbox.entries(environmentID: "env-mac", chatID: "chat-1")
        XCTAssertEqual(entriesAfterDrop.map(\.record.clientKey), ["local-1", "local-2"])
        XCTAssertEqual(entriesAfterDrop.map(\.state), [.waiting, .waiting])
        XCTAssertFalse(outcomes.contains { if case .failed = $0.1 { return true }; return false })
        let attemptsAfterDrop = await calls.sends.map(\.key)
        XCTAssertEqual(attemptsAfterDrop, ["local-1"])

        XCTAssertTrue(try outbox.retry(clientKey: "local-1", environmentID: "env-mac"), "Retry keeps the place of a message that still waits")

        // When connection recovers and pump runs again, local-1 delivers BEFORE local-2.
        let recoveryCalls = Build23BotCalls(answers: true)
        outbox.pump(environmentID: "env-mac", chatID: "chat-1", service: ClientGoatBotFullService(calls: recoveryCalls))
        await waitUntil { outbox.entries(environmentID: "env-mac", chatID: "chat-1").isEmpty }
        let deliveredTexts = await recoveryCalls.sends.map(\.text)
        XCTAssertEqual(deliveredTexts, ["First", "Second"])
    }

    func testAChatShowsWhichMessagesWaitAndWhichFailed() async throws {
        let service = ScriptedGoatBotService(), offline = GoatCoreError.environmentOffline(environmentID: "env-mac")
        let vm = await GoatBotFullTestHarness.loaded(service)
        vm.apply(.turnRunning(false))
        func local(_ text: String) -> GoatBotChatRow? { vm.rows.last { $0.text == text && $0.id.hasPrefix("local-") } }
        func send(_ text: String) {
            vm.composerText = text
            vm.send()
        }
        func show(_ rows: [GoatBotChatRow]) { vm.apply(.snapshot(GoatBotChatSnapshot(botID: "bot-goat", chatID: "chat-main", rows: rows))) }
        await service.setError("send", offline)
        send("first")
        await eventually("the message waits") { local("first")?.delivery == .waitingForConnection }
        let first = try XCTUnwrap(local("first"))

        // A message that waits in another chat sends nothing here.
        var reports: [GoatBotOutbox.Outcome] = []
        let observation = vm.outbox.observe { key, outcome in if key == first.id { reports.append(outcome) } }
        let environmentID = vm.outboxEnvironmentID
        try vm.outbox.submit(makeRecord(key: "local-other", text: "other", env: environmentID, chat: "chat-other"), attachments: [])
        vm.outbox.pump(environmentID: environmentID, chatID: "chat-other", service: service)
        await service.arrived("send", times: 2)
        await eventually("the other message waits") { vm.outbox.entries(environmentID: environmentID, chatID: "chat-other").map(\.state) == [.waiting] }
        await service.setError("send", nil)
        withExtendedLifetime(observation) { XCTAssertEqual(reports, []) }
        vm.retry(rowID: first.id)
        await eventually("the retry is sent") { local("first")?.delivery == .sent }

        // The same words from another phone take the row's place before the connection drops.
        await service.hold("send")
        send("again")
        await service.arrived("send", times: 4)
        show([GoatBotChatRow(id: "srv-again", kind: .user, text: "again", createdAt: GoatBotFullFixtures.referenceDate)])
        XCTAssertNil(local("again"))
        await service.setError("send", offline)
        await service.release("send")
        await eventually("the waiting message comes back") { local("again")?.delivery == .waitingForConnection }
        vm.discard(rowID: try XCTUnwrap(local("again")).id)

        // Nobody knows whether a message that timed out arrived, so it fails and stays for Retry. The one behind it waits.
        await service.hold("send")
        send("late")
        await service.arrived("send", times: 5)
        send("behind")
        await service.setError("send", GoatCoreError.rpcFailure(message: "timed out"))
        await service.release("send")
        await eventually("the message fails") { local("late")?.delivery == .failed(rejection: nil, reason: .connection) }
        XCTAssertEqual(local("behind")?.delivery, .waitingForConnection)
        show([])
        XCTAssertNotNil(local("late"), "a failed row survives a snapshot")
    }

    func testGoatBotOutboxDoesNotBurnQueueOnTimeout() async throws {
        let outbox = GoatBotOutbox()
        let calls = Build23BotCalls(answers: false)
        let service = ClientGoatBotFullService(calls: calls)

        try outbox.submit(makeRecord(key: "local-t1", text: "Timed out msg"), attachments: [])
        try outbox.submit(makeRecord(key: "local-t2", text: "Queued behind"), attachments: [])

        outbox.pump(environmentID: "env-mac", chatID: "chat-1", service: service)
        await calls.waitForSends(1)
        await calls.answer(throwing: .rpcFailure(message: "Request timed out"))
        await waitUntil {
            outbox.entries(environmentID: "env-mac", chatID: "chat-1").first?.state == .failed
        }
        await settleOutboxDrain()

        // First message stays .failed (ambiguous delivery), second MUST remain .waiting untouched (queue not burned).
        let entries = outbox.entries(environmentID: "env-mac", chatID: "chat-1")
        XCTAssertEqual(entries.map(\.record.clientKey), ["local-t1", "local-t2"])
        XCTAssertEqual(entries.map(\.state), [.failed, .waiting])
        let attempts = await calls.sends.map(\.key)
        XCTAssertEqual(attempts, ["local-t1"])
    }

    // MARK: - P1 #10: Voice dictation non-blocking parallel prewarm

    private actor SlowVoiceClient: GoatCoreVoiceTranscribing {
        var prewarmStarted = false
        private var prewarmContinuation: CheckedContinuation<Void, Never>?

        nonisolated func availableVoiceTranscriptionTargets() -> [VoiceRemoteEnvironmentTarget] {
            [VoiceRemoteEnvironmentTarget(id: "env-mac", label: "Mac Studio", speechAvailable: true)]
        }

        func prewarmVoiceTranscription(environmentID: String) async {
            prewarmStarted = true
            await withCheckedContinuation { continuation in
                prewarmContinuation = continuation
            }
        }

        func releasePrewarm() {
            prewarmContinuation?.resume()
            prewarmContinuation = nil
        }

        func transcribeVoiceWAV(environmentID: String, wavData: Data, sampleRateHz: Int, durationMs: Double, locale: String) async throws -> String {
            "hello"
        }
    }

    private actor InstantVoiceRecorder: VoiceAudioRecording {
        var startedCount = 0
        func prepareToRecord() async throws {}
        func startRecording(maxDurationSeconds: Int) async throws { startedCount += 1 }
        func startRecording(sessionID: UUID, maxDurationSeconds: Int) async throws { startedCount += 1 }
        func stopRecording() async throws -> URL? { nil }
        func cancelRecording() async {}
        func sampleDecibels() async -> Double? { -20.0 }
        func releaseAudioSession() async {}
    }

    private struct GrantedPermission: VoicePermissionAuthorizing {
        func requestMicrophonePermission() async -> VoicePermissionStatus { .granted }
    }

    func testVoiceInputStartsRecordingWithoutBlockingOnSlowPrewarm() async throws {
        let slowClient = SlowVoiceClient()
        let recorder = InstantVoiceRecorder()
        let transcriber = RemoteEnvironmentVoiceTranscriber(
            environmentID: "env-mac",
            label: "Mac Studio",
            locale: "en-US",
            client: slowClient
        )
        let vm = VoiceInputViewModel(
            permissionAuthorizer: GrantedPermission(),
            recorder: recorder,
            transcriber: transcriber,
            meterIntervalNanoseconds: 0,
            microphoneBlocker: { _ in nil }
        )

        let startTask = Task { await vm.start() }
        await waitUntil { vm.state.phase == .recording }

        XCTAssertEqual(vm.state.phase, .recording, "Mic must start immediately without waiting 10s on /api/voice/prewarm")
        let started = await recorder.startedCount
        XCTAssertEqual(started, 1)

        await waitUntil { await slowClient.prewarmStarted }
        let prewarmFired = await slowClient.prewarmStarted
        XCTAssertTrue(prewarmFired, "Prewarm must fire in parallel")

        await vm.cancel()
        await slowClient.releasePrewarm()
        await startTask.value
    }

    // MARK: - P1 #7: iOS answerDecision offline queueing

    func testAnswerDecisionQueuesOfflineInOutbox() async throws {
        let host = try await Build27InboxHost()
        let model = InboxViewModel()
        host.server.lines = [Build27InboxHost.opened(1, "q-off-1", "question", "Which branch?", ["item": ["type": "user_input_request", "questions": [
            ["id": "branch", "header": "Branch", "question": "Which branch?", "options": [["label": "main"], ["label": "dev"]]],
        ]]])]
        let listed = try await host.list(Build27InboxHost.summary("question", "Which branch?"))
        await model.loadRequest(listed, client: host.client)
        let card = model.presented(listed, client: host.client)
        let refID = InboxAnswerRef(card, requestID: "q-off-1", loadedRequestID: "q-off-1").decisionID

        // Simulate hub offline / disconnected socket
        let sockID = host.bridge.openedSockets.first { $0.nodeID == Build27InboxHost.hubNode }?.socketID ?? "sock-\(Build27InboxHost.hubEnv)"
        host.bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Build27InboxHost.hubEnv, socketID: sockID, state: "disconnected", detail: nil)],
            hasMore: false
        ))
        await host.client.waitForDrainIdle()

        try await host.client.answerDecision(decisionID: refID, answers: ["branch": .text("dev")])
        let queued = try host.bridge.listOutbox(environmentID: Build27InboxHost.hubEnv, scopeID: Build27InboxHost.thread)
        XCTAssertTrue(
            queued.contains { $0.kind == .offlineApproval && $0.payloadJSON.contains("\"q-off-1\"") && $0.payloadJSON.contains("\"dev\"") },
            "answerDecision(answers:) must enqueue offlineApproval entry when disconnected"
        )
        XCTAssertTrue(
            queued.contains { InboxOutboxEntryID.requestID(in: $0.entryID) == "q-off-1" },
            "InboxOutboxEntryID must parse answer- entry IDs back to the request ID"
        )

        // String overload must also enqueue offlineApproval when disconnected.
        try await host.client.answerDecision(decisionID: refID, answer: "main")
        let queuedAfterString = try host.bridge.listOutbox(environmentID: Build27InboxHost.hubEnv, scopeID: Build27InboxHost.thread)
        XCTAssertTrue(
            queuedAfterString.contains { $0.kind == .offlineApproval && $0.payloadJSON.contains("\"q-off-1\"") && $0.payloadJSON.contains("\"main\"") },
            "answerDecision(answer:) string overload must also enqueue offlineApproval entry when disconnected"
        )
    }

    func testGoatBotOutboxDoesNotFailBackpressureAndPumpsBeyondBotsTab() async throws {
        let outbox = GoatBotOutbox()
        let calls = Build23BotCalls(answers: false)
        let service = ClientGoatBotFullService(calls: calls)
        try outbox.submit(makeRecord(key: "local-bp-1", text: "Backpressure test"), attachments: [])

        outbox.pump(environmentID: "env-mac", chatID: "chat-1", service: service)
        await calls.waitForSends(1)
        await calls.answer(throwing: .transportBackpressure)
        await waitUntil {
            outbox.entries(environmentID: "env-mac", chatID: "chat-1").map(\.state) == [.waiting]
        }
        await settleOutboxDrain()

        let entries = outbox.entries(environmentID: "env-mac", chatID: "chat-1")
        XCTAssertEqual(entries.map(\.state), [.waiting], "transportBackpressure must re-queue to .waiting instead of failing")

        // Verify GoatAppRootView wires GoatBotOutbox.shared.pumpOnline outside BotsTabView.
        let rootURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/App/GoatAppRootView.swift")
        let rootSrc = try String(contentsOf: rootURL, encoding: .utf8)
        XCTAssertTrue(rootSrc.contains("GoatBotOutbox.shared.pumpOnline(workspace: workspaceViewModel)"))
    }
}

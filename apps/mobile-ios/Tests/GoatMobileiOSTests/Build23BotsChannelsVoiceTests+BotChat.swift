import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Build 23, lane 2: how a bot chat sends, keeps, steers and stops.
extension Build23BotsChannelsVoiceTests {

    // MARK: - Unsent messages (TS-06)

    func testAMessageWrittenOfflineSurvivesARestartAndGoesOutOnce() async throws {
        let folder = temporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let picked = folder.appendingPathExtension("txt")
        try Data("hi".utf8).write(to: picked)

        let first = makeBotModel(isConnected: false, outbox: GoatBotOutbox(folder: folder))
        first.composerText = "Deploy when you are back"
        first.attachments = [ComposerAttachmentItem(id: "a", fileName: "log.txt", mimeType: "text/plain", sizeLabel: "2 B", localURI: picked.absoluteString)]
        XCTAssertTrue(first.canSubmit, "The computer being away does not lock the box")
        first.send()
        XCTAssertEqual(first.composerText, "")
        XCTAssertEqual(first.rows.map(\.delivery), [.waitingForConnection])
        XCTAssertEqual(first.queuedRows.count, 1)
        try FileManager.default.removeItem(at: picked)

        // The app is closed and opened again, still offline.
        let service = Build23BotCalls()
        let second = makeBotModel(service, isConnected: false, outbox: GoatBotOutbox(folder: folder))
        second.restoreOutboxRows()
        XCTAssertEqual(second.rows.map(\.text), ["Deploy when you are back"])
        XCTAssertEqual(second.rows.map(\.delivery), [.waitingForConnection])
        var away = GoatBotParityState()
        away.isHomeOffline = true
        second.applyParity(away)
        var sends = await service.sends
        XCTAssertTrue(sends.isEmpty)

        second.applyParity(GoatBotParityState())
        await service.waitForSends(1)
        sends = await service.sends
        XCTAssertEqual(sends.map(\.text), ["Deploy when you are back"])
        XCTAssertEqual(sends.first?.files, ["hi"], "The outbox kept its own copy of the file")
        await settle { second.rows.first?.delivery == .sent }
        XCTAssertEqual(second.rows.map(\.delivery), [.sent])
        XCTAssertTrue(GoatBotOutbox(folder: folder).entries(environmentID: "env-mac", chatID: "chat").isEmpty)
    }

    func testAnAttemptTheAppDidNotSurviveIsNeverSentAgainByItself() async throws {
        let folder = temporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let stuck = Build23BotCalls(answers: false)
        let first = makeBotModel(stuck, outbox: GoatBotOutbox(folder: folder))
        first.enqueueMessage("Pay the invoice", attachments: [])
        await stuck.waitForSends(1)

        let service = Build23BotCalls()
        let second = makeBotModel(service, outbox: GoatBotOutbox(folder: folder))
        second.restoreOutboxRows()
        XCTAssertEqual(second.rows.map(\.delivery), [.failed(rejection: nil, reason: .unknownDelivery)])
        second.pumpOutbox()
        await settle { false }
        var sends = await service.sends
        XCTAssertTrue(sends.isEmpty)

        second.retry(rowID: try XCTUnwrap(second.rows.first?.id))
        await service.waitForSends(1)
        sends = await service.sends
        let original = await stuck.sends
        XCTAssertEqual(sends.map(\.key), original.map(\.key), "Retry keeps the key, so the computer can tell it is the same message")
        await stuck.answer()
    }

    /// The same words from another device hide the row while it is on its way. They prove nothing about this message.
    func testAMessageIsNotLostWhenTheSameWordsCameFromElsewhere() async throws {
        let outbox = GoatBotOutbox()
        let service = Build23BotCalls(answers: false)
        let model = makeBotModel(service, outbox: outbox)
        model.enqueueMessage("Ship it", attachments: [])
        await service.waitForSends(1)
        let key = try XCTUnwrap(model.rows.first?.id)
        model.apply(snapshot: GoatBotChatSnapshot(botID: "goat", chatID: "chat", rows: [
            GoatBotChatRow(id: "input-1", kind: .user, text: "Ship it", createdAt: Date(), delivery: .sent),
        ]))
        XCTAssertEqual(model.rows.map(\.id), ["input-1"])
        await service.answer(throwing: .rpcFailure(message: "timed out"))
        await settle { model.rows.count == 2 }
        XCTAssertEqual(model.rows.map(\.id), ["input-1", key], "It comes back at once, with Retry")
        XCTAssertEqual(outbox.entries(environmentID: "env-mac", chatID: "chat").map(\.state), [.failed])
        model.retry(rowID: key)
        await service.waitForSends(2)
        await settle { outbox.entries(environmentID: "env-mac", chatID: "chat").isEmpty }
        let keys = await service.sends.map(\.key)
        XCTAssertEqual(keys, [key, key], "The same id, so the computer can tell a repeat")
    }

    func testAMessageToAnotherBotRemembersItsBot() throws {
        let folder = temporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let first = makeBotModel(isConnected: false, outbox: GoatBotOutbox(folder: folder))
        first.enqueueMessage("ping", attachments: [], to: GoatBotComposerTarget(botID: "ops", name: "Ops"))
        let key = try XCTUnwrap(first.rows.first?.id)
        GoatBotPendingSendTargetBridge.shared.remove(clientKey: key)

        let second = makeBotModel(isConnected: false, outbox: GoatBotOutbox(folder: folder))
        second.restoreOutboxRows()
        XCTAssertEqual(GoatBotPendingSendTargetBridge.shared.peek(clientKey: key)?.botID, "ops")
        second.discardTriggerAware(rowID: key)
        XCTAssertTrue(second.rows.isEmpty)
        XCTAssertTrue(GoatBotOutbox(folder: folder).entries(environmentID: "env-mac", chatID: "chat").isEmpty)
    }

    func testARemovedComputerLeavesNoUnsentMessages() throws {
        let folder = temporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "build23-\(UUID().uuidString)"))
        func kept(_ outbox: GoatBotOutbox) -> Int { outbox.entries(environmentID: "env-mac", chatID: "chat").count }
        let first = GoatBotOutbox(folder: folder, defaults: defaults)
        first.keepOnly(paired: ["env-mac", "env-b"])
        makeBotModel(isConnected: false, outbox: first).enqueueMessage("private", attachments: [])
        first.keepOnly(paired: ["env-mac"])
        XCTAssertEqual(kept(first), 1, "Another computer went")

        // The next start: a list that has not loaded is no removal, one without the computer is.
        let second = GoatBotOutbox(folder: folder, defaults: defaults)
        second.keepOnly(paired: [])
        XCTAssertEqual(kept(second), 1)
        second.keepOnly(paired: ["env-b"])
        XCTAssertEqual(kept(second), 0)
        XCTAssertEqual(kept(GoatBotOutbox(folder: folder)), 0)

        makeBotModel(isConnected: false, outbox: second).enqueueMessage("again", attachments: [])
        XCTAssertEqual(kept(second), 1, "A computer that is paired again takes messages")
    }

    func testKeptMessagesGoOutWithoutTheirChatOnceTheBotIsReachable() async {
        let outbox = GoatBotOutbox()
        makeBotModel(isConnected: false, outbox: outbox).enqueueMessage("later", attachments: [])
        let calls = Build23BotCalls(isReachable: false)
        let service = ClientGoatBotFullService(calls: calls)
        outbox.pumpAll(environmentIDs: ["env-mac"], service: service)
        await settle { false }
        var sends = await calls.sends
        XCTAssertTrue(sends.isEmpty)
        XCTAssertEqual(outbox.entries(environmentID: "env-mac", chatID: "chat").map(\.state), [.waiting])
        await calls.becomeReachable()
        outbox.pumpAll(environmentIDs: ["env-mac"], service: service)
        await calls.waitForSends(1)
        sends = await calls.sends
        XCTAssertEqual(sends.map(\.text), ["later"])
    }

    /// The core reads these events with serde (BotOutboxEvent, outbox.rs).
    func testOutboxEventsUseTheCoresNames() throws {
        let record = GoatBotOutboxRecord(
            clientKey: "k", text: "t", createdAt: "2026-12-22T00:00:00Z", bot: .init(environmentId: "e", threadId: "c"), serviceBotID: "e::goat"
        )
        func json(_ event: GoatBotOutboxEvent) throws -> [String: Any] {
            try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(event)) as? [String: Any])
        }
        let submit = try json(.submit(record))
        XCTAssertEqual(submit["kind"] as? String, "submit")
        let stored = try XCTUnwrap(submit["record"] as? [String: Any])
        XCTAssertEqual(stored["bot"] as? [String: String], ["environmentId": "e", "threadId": "c"])
        XCTAssertEqual(stored["status"] as? String, "waiting")
        XCTAssertEqual(try json(.beginNext(threadID: "c")) as? [String: String], ["kind": "begin_next", "threadId": "c"])
        XCTAssertEqual(try json(.accepted(clientKey: "k")) as? [String: String], ["kind": "accepted", "clientKey": "k", "requestKey": "k"])
    }

    #if canImport(GoatClientCore)
    /// The same rules in the Rust store the app uses, over two launches.
    func testTheCoreKeepsUnsentMessagesAndTakesOverTheFiles() throws {
        let folder = temporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        func record(_ key: String) -> GoatBotOutboxRecord {
            GoatBotOutboxRecord(
                clientKey: key, text: key, attachments: [.init(id: "a", name: "log.txt", mimeType: "text/plain", sizeLabel: "2 B", path: "files/a")],
                createdAt: "2026-12-22T00:00:00Z", bot: .init(environmentId: "e", threadId: "c"), serviceBotID: "e::goat", mode: "steer",
                addressedBot: .init(botID: "ops", name: "Ops")
            )
        }
        func launch() throws -> RustGoatBotOutboxBackend {
            let shell = try CacheShellHandle(shellStorePath: folder.appendingPathComponent("shell-store.sqlite").path, config: defaultCacheShellConfig())
            return RustGoatBotOutboxBackend(shellCache: shell, files: GoatBotOutboxFileBackend(folder: folder))
        }
        _ = try GoatBotOutboxFileBackend(folder: folder).apply(.submit(record("from-files")), environmentID: "e")

        var core = try launch()
        XCTAssertEqual(try core.view(environmentID: "e").entries.map(\.record), [record("from-files")], "Every field survives the core")
        XCTAssertTrue(try GoatBotOutboxFileBackend(folder: folder).view(environmentID: "e").entries.isEmpty)
        _ = try core.apply(.submit(record("second")), environmentID: "e")
        XCTAssertEqual(try core.apply(.beginNext(threadID: "c"), environmentID: "e").send?.clientKey, "from-files")

        core = try launch()
        XCTAssertEqual(try core.view(environmentID: "e").entries.map(\.state), [.failed, .waiting], "The one on its way is not sent again")
        XCTAssertEqual(try core.apply(.beginNext(threadID: "c"), environmentID: "e").send?.clientKey, "second")
        _ = try core.apply(.failed(clientKey: "second", failure: GoatBotFailureReason.connection.stored), environmentID: "e")
        XCTAssertEqual(try core.view(environmentID: "e").entries.last?.failure, "connection")
        _ = try core.apply(.rejected(clientKey: "from-files", reason: "payload_too_large"), environmentID: "e")
        XCTAssertEqual(try core.view(environmentID: "e").entries.first?.record.rejectionReason, "payload_too_large")
        _ = try core.apply(.discard(clientKey: "from-files"), environmentID: "e")
        _ = try core.apply(.retry(clientKey: "second"), environmentID: "e")
        _ = try core.apply(.beginNext(threadID: "c"), environmentID: "e")
        _ = try core.apply(.accepted(clientKey: "second"), environmentID: "e")
        XCTAssertTrue(try core.apply(.acknowledge(keys: ["second"]), environmentID: "e").entries.isEmpty)
        XCTAssertTrue(try launch().view(environmentID: "e").entries.isEmpty)
    }
    #endif

    // MARK: - Queued tray and Stop (TS-04, TS-07)

    func testAStopNobodyAnswersCanBeSentAgain() async {
        let service = Build23BotCalls()
        let model = makeBotModel(service)
        model.parity.stopGrace = .zero
        model.turnRunning = true
        await model.stop()
        await settle { model.stopState == .notResponding }
        XCTAssertEqual(model.stopState, .notResponding)
        model.parity.stopGrace = .seconds(600)
        await model.stop()
        XCTAssertEqual(model.stopState, .stopping)
        await model.stop()
        let stops = await service.stops
        XCTAssertEqual(stops, 2, "A Stop on its way is not sent twice")
        model.turnRunning = false
        XCTAssertEqual(model.stopState, .idle)
    }
}

/// A bot computer that remembers what reached it.
actor Build23BotCalls: GoatBotClientCalls {
    struct Send { let text: String; let key: String; let mode: String?; let files: [String] }

    private(set) var sends: [Send] = []
    private(set) var steered: [String] = []
    private(set) var stops = 0
    private var isReachable: Bool
    private var answers: Bool
    private var held: [CheckedContinuation<Void, any Error>] = []
    private var waiting: [(Int, CheckedContinuation<Void, Never>)] = []

    init(answers: Bool = true, isReachable: Bool = true) {
        self.answers = answers
        self.isReachable = isReachable
    }

    func waitForSends(_ count: Int) async {
        if sends.count < count { await withCheckedContinuation { waiting.append((count, $0)) } }
    }

    func answer(throwing failure: GoatCoreError? = nil) {
        answers = true
        held.forEach { waiter in
            if let failure { waiter.resume(throwing: failure) } else { waiter.resume() }
        }
        held = []
    }

    func becomeReachable() { isReachable = true }

    func goatBotSend(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?) async throws {
        let files = attachments.compactMap { URL(string: $0.localURI).flatMap { try? String(contentsOf: $0, encoding: .utf8) } }
        sends.append(Send(text: text, key: clientKey, mode: mode, files: files))
        waiting.removeAll { count, waiter in
            if count <= sends.count { waiter.resume() }
            return count <= sends.count
        }
        if !answers { try await withCheckedThrowingContinuation { held.append($0) } }
    }
    func goatBotCanReach(botID: String, chatID: String) async -> Bool { isReachable }
    func goatBotSteerQueued(botID: String, chatID: String, inputID: String) async throws { steered.append(inputID) }
    func goatBotStopTurn(botID: String, chatID: String) async throws { stops += 1 }
}

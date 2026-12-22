import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Build 23, lane 2: how a bot chat sends, keeps, steers and stops.
extension Build23BotsChannelsVoiceTests {
    // MARK: - Steer or queue (TS-03)

    func testAMessageDuringATurnFollowsTheSettingAndTheLongPress() async {
        let service = Build23BotCalls()
        let model = makeBotModel(service)
        model.followUpPreference = { .steer }
        XCTAssertNil(model.followUp, "Nothing to choose while the bot is idle")
        model.enqueueMessage("one", attachments: [])
        model.turnRunning = true
        XCTAssertEqual(model.followUp, .steer)
        model.enqueueMessage("two", attachments: [])
        model.enqueueMessage("three", attachments: [], followUp: .queue)
        model.followUpPreference = { .queue }
        XCTAssertEqual(model.followUp, .queue)
        model.enqueueMessage("four", attachments: [])
        await service.waitForSends(4)
        let sends = await service.sends
        XCTAssertEqual(sends.map(\.text), ["one", "two", "three", "four"], "In the order they were written")
        XCTAssertEqual(sends.map(\.mode), ["followup", "steer", "followup", "followup"])

        var gathering = GoatBotParityState()
        gathering.collectsFollowUps = true
        model.applyParity(gathering)
        XCTAssertNil(model.followUp)
        XCTAssertEqual(model.sendMode(.steer), "collect")
    }

    func testTheWirePayloadCarriesTheMode() {
        let payload = LiveGoatCoreClient.buildGoatBotSendPayload(
            chatID: "chat", text: "go", remoteMachine: nil, expectedPoolOwner: nil, uploadedAttachments: [], botTarget: nil, mode: "steer"
        )
        XCTAssertEqual(payload["mode"] as? String, "steer")
    }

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

    func testAQueuedMessageCanJoinTheRunningTurn() async {
        let service = Build23BotCalls()
        let model = makeBotModel(service)
        model.replaceRows([GoatBotChatRow(id: "inp-1", kind: .user, text: "also this", createdAt: .now, delivery: .queued)])
        XCTAssertEqual(model.queuedRows.map(\.id), ["inp-1"])
        XCTAssertFalse(model.canSteerNow(rowID: "inp-1"), "There is no turn to join")
        model.turnRunning = true
        XCTAssertTrue(model.canSteerNow(rowID: "inp-1"))
        await model.steerNow(rowID: "inp-1")
        let steered = await service.steered
        XCTAssertEqual(steered, ["inp-1"])
        XCTAssertTrue(model.queuedRows.isEmpty)
    }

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

    func testAStopFromAnotherDeviceComesFromTheCard() {
        let store = LiveBotTurnCardStore()
        func card(_ stop: [String: Any]?) -> [String: Any] {
            var card: [String: Any] = ["threadId": "chat", "activeRunId": "r1"]
            card["runStop"] = stop
            return ["card": card]
        }
        func read(_ frame: [String: Any]) -> GoatBotStopState {
            _ = store.handle("card_changed", root: frame, environmentID: "env-mac")
            return store.turn(environmentID: "env-mac", threadID: "chat").stop
        }
        XCTAssertEqual(read(card(["runId": "r1", "background": false])), .stopping)
        XCTAssertEqual(read(card(["runId": "r1", "background": false, "unresponsiveAt": "2026-12-22T00:00:00Z"])), .notResponding)
        XCTAssertEqual(read(card(["runId": "r0", "background": false])), .idle, "That run is over")
        XCTAssertFalse(store.handle("card_changed", root: card(nil), environmentID: "env-mac"), "Nothing new, nothing to reload")

        let model = makeBotModel()
        model.turnRunning = true
        var state = GoatBotParityState()
        state.runStop = .stopping
        model.applyParity(state)
        XCTAssertEqual(model.stopState, .stopping)
    }

    // MARK: - The automatic Hub (B4)

    func testAnAutomaticHubIsReadFromTheHostStatus() {
        let broker = LiveBotWorkBroker()
        let brain: [String: Any] = ["machine": "node-a"]
        broker.handleHostStatus(["poolBrain": brain], environmentID: "env-mac")
        let chosen = broker.poolBrain(environmentID: "env-mac")
        XCTAssertEqual(chosen?.isAutomaticHub, false)
        broker.handleHostStatus(["poolBrain": brain, "poolOwner": ["nodeId": "node-a"]], environmentID: "env-mac")
        let automatic = broker.poolBrain(environmentID: "env-mac")
        XCTAssertEqual(automatic?.isAutomaticHub, true)

        let model = makeBotModel()
        func height(_ brain: GoatBotPoolBrain?) -> Int {
            guard let brain else { return 0 }
            return ImageRenderer(content: GoatBotPoolPrimaryCardView(viewModel: model, brain: brain).frame(width: 390)).cgImage?.height ?? 0
        }
        XCTAssertGreaterThan(height(automatic), 0)
        XCTAssertGreaterThanOrEqual(height(chosen) - height(automatic), 44, "The host refuses a choice here, so the row that opens it is gone")
    }

    // MARK: - Stalls (I11)

    func testAStallGoesAwayWithItsWorkerOrItsRun() async {
        let work = Build23Work()
        let controller = BotWorkController(client: work, environmentID: "env-mac", botID: "goat")
        await controller.follow()
        await controller.loadNotices(botID: "env-mac::goat", chatID: "chat")
        XCTAssertEqual(controller.currentStalls.map(\.threadID), ["w1"])
        await work.setWorker(BotWorkerState(isArchived: false, activeRunID: "run-2"))
        await controller.refreshWorkers()
        XCTAssertTrue(controller.currentStalls.isEmpty, "The worker has moved on to another run")
        await work.setWorker(BotWorkerState(isArchived: false, activeRunID: "run-1"))
        await controller.refreshWorkers()
        XCTAssertEqual(controller.currentStalls.count, 1)
        await work.setWorker(BotWorkerState(isArchived: true, activeRunID: nil))
        await controller.refreshWorkers()
        XCTAssertTrue(controller.currentStalls.isEmpty, "An archived worker needs nothing")
    }

    // MARK: - Show more (live QA 5)

    func testShowMoreKeepsTheReadersPlace() {
        func geometry(_ offset: CGFloat, _ height: CGFloat) -> GoatBotFeedScrollGeometry {
            .measure(offsetY: offset, containerHeight: 600, contentHeight: height, insetBottom: 0)
        }
        for keepsPlace in [true, false] {
            var anchor = GoatBotFeedAnchorState()
            let folded = geometry(400, 1_000), open = geometry(400, 2_000)
            XCTAssertFalse(anchor.handleGeometryChange(old: folded, new: folded))
            XCTAssertTrue(anchor.isFollowingBottom)
            let toggle = anchor.beginDisclosureToggle(keepsPlace: keepsPlace)
            XCTAssertFalse(anchor.handleGeometryChange(old: folded, new: open))
            XCTAssertEqual(anchor.finishDisclosureToggle(generation: toggle, contentFits: false), !keepsPlace)
            // The bot goes on writing below.
            XCTAssertEqual(anchor.handleGeometryChange(old: open, new: geometry(400, 2_100)), !keepsPlace)
            // Back at the end the chat follows again.
            _ = anchor.handleGeometryChange(old: geometry(400, 2_100), new: geometry(1_500, 2_100))
            XCTAssertTrue(anchor.isFollowingBottom)
        }
    }

    func testSendingFromAnOpenedReplyGoesBackToTheEnd() {
        var anchor = GoatBotFeedAnchorState()
        let toggle = anchor.beginDisclosureToggle(keepsPlace: true)
        anchor.followEnd()
        XCTAssertTrue(anchor.isFollowingBottom)
        XCTAssertFalse(anchor.isDisclosureSettling)
        XCTAssertFalse(anchor.finishDisclosureToggle(generation: toggle, contentFits: false), "The fold no longer has a say")

        let model = makeBotModel(isConnected: false)
        model.enqueueMessage("hi", attachments: [])
        var row = model.rows[0]
        XCTAssertTrue(GoatBotChatView.isJustSent(row))
        row.delivery = .failed(rejection: nil, reason: .unknownDelivery)
        XCTAssertFalse(GoatBotChatView.isJustSent(row), "A failed message that returns does not move the reader")
    }

    // MARK: - The moving face (live QA 6)

    func testAFaceBlinksAndLooksAround() throws {
        for state in [BotFaceMotionState.idle, .reading, .working, .waiting] {
            for seed in ["goat", "main", "researcher"] {
                let motion = BotFaceMotion.motion(for: state, seed: seed)
                XCTAssertLessThan(try XCTUnwrap(motion.eyes.map(\.scaleY).min()), 0.2, "\(state) blinks")
                XCTAssertTrue(motion.eyes.contains { $0.x != 0 }, "\(state) looks around")
                XCTAssertEqual(motion.eyes.map(\.at), motion.eyes.map(\.at).sorted())
                XCTAssertEqual([motion.eyes.first?.at, motion.eyes.last?.at, motion.body.first?.at, motion.body.last?.at], [0, 1, 0, 1])
                XCTAssertEqual(motion.eyeAnimation(side: 1, isSpherical: true, size: 40).duration, motion.cycle)
            }
        }
        // hashSeed in botFaceMotion.ts.
        XCTAssertEqual(BotFaceMotion.hash(""), 2_166_136_261)
        XCTAssertEqual(BotFaceMotion.hash("a"), 3_826_002_220)
        let left = BotFaceMotion.project(x: 0.85, side: -1), right = BotFaceMotion.project(x: 0.85, side: 1)
        XCTAssertEqual(left.scaleX, 1.11, accuracy: 0.01, "The near eye widens")
        XCTAssertEqual(right.scaleX, 0.715, accuracy: 0.01, "The far eye narrows")
    }

    func testOneFaceMovesAndOnlyWhereItIsSeen() {
        let arbiter = BotFaceMotionArbiter(), row = UUID(), working = UUID(), header = UUID()
        arbiter.claim(.init(state: .idle, place: .header), for: header)
        XCTAssertEqual(arbiter.owner, header)
        arbiter.claim(.init(state: .working, place: .list, since: Date(timeIntervalSince1970: 10)), for: row)
        XCTAssertEqual(arbiter.owner, row, "Work beats rest")
        arbiter.claim(.init(state: .working, place: .list, since: Date(timeIntervalSince1970: 20)), for: working)
        XCTAssertEqual(arbiter.owner, working, "The newest work moves")
        arbiter.claim(nil, for: working)
        arbiter.claim(nil, for: row)
        XCTAssertEqual(arbiter.owner, header)
        arbiter.claim(nil, for: header)
        XCTAssertNil(arbiter.owner)

        let request = BotFaceMotionRequest(state: .working, place: .header)
        func claim(tab: Bool = true, scene: Bool = true, calm: Bool = false, away: Bool = false) -> BotFaceMotionRequest? {
            BotDrawnFace.claim(request, tabActive: tab, sceneActive: scene, reduceMotion: calm, isScrolledAway: away)
        }
        XCTAssertEqual(claim(), request)
        XCTAssertNil(claim(tab: false))
        XCTAssertNil(claim(scene: false))
        XCTAssertNil(claim(calm: true))
        XCTAssertNil(claim(away: true))
    }

    func testTheFaceSaysWhatTheBotDoes() {
        let model = makeBotModel()
        XCTAssertEqual(model.faceMotion?.state, .idle)
        model.turnRunning = true
        model.liveStatus = .thinking
        XCTAssertEqual(model.faceMotion?.state, .reading)
        model.liveStatus = .working
        XCTAssertEqual(model.faceMotion?.state, .working)
        model.approvals = [GoatBotApproval(requestID: "r", threadTitle: "T", requestKind: .command, appName: nil, detail: "make", reason: nil)]
        XCTAssertEqual(model.faceMotion?.state, .waiting)
        XCTAssertNil(makeBotModel(isConnected: false).faceMotion, "A computer that is away has a still face")
    }

    // MARK: - Cold start (defect F)

    /// The roster arrives right after the first, still empty list and before the chat starts to wait for it.
    func testARosterThatArrivesWhileTheFirstListIsReadIsNotMissed() async {
        let model = GoatBotFullViewModel(service: ClientGoatBotFullService(calls: Build23LateRoster()))
        model.deferHomeLoad = true
        model.syncRetryTimeoutNanoseconds = 600_000_000_000
        await model.start()
        await settle { model.bot != nil }
        XCTAssertEqual(model.bot?.id, "env-mac::goat")
        XCTAssertFalse(model.awaitingSync)
        model.cancelAllTasks()
    }
}

/// One stalled worker, w1 on run-1.
private actor Build23Work: GoatBotWorkClientProtocol {
    private static let since = "2026-12-22T00:00:00Z"
    private var worker: BotWorkerState?

    func setWorker(_ next: BotWorkerState) { worker = next }

    func botWorkers(environmentID: String?, threadIDs: Set<String>) async -> [String: BotWorkerState] {
        worker.map { ["w1": $0] } ?? [:]
    }
    func listBotWork(environmentID: String?, botID: String) async throws -> [BotWorkRowRecord] { [] }
    nonisolated func botWorkUpdates(environmentID: String?, botID: String) -> AsyncStream<BotWorkLiveState> {
        AsyncStream { stream in
            stream.yield(BotWorkLiveState(rows: [BotWorkRowRecord(workKey: "k", threadID: "w1", title: "Worker", state: .noProgress, since: Self.since)], stallAlerts: true, stallStop: true))
            stream.finish()
        }
    }
    func loadBotChatSignals(botID: String, chatID: String) async throws -> GoatBotChatSignals {
        var signals = GoatBotChatSignals()
        signals.stallNotices = [BotWorkStallNotice(threadID: "w1", runID: "run-1", lastActivityAt: Self.since, title: "Worker")]
        return signals
    }
    func waitOnStalledBotWork(environmentID: String?, workerThreadID: String, runID: String, lastActivityAt: String) async throws -> BotStallActionOutcome { .applied }
    func stopStalledBotWork(environmentID: String?, workerThreadID: String, runID: String, lastActivityAt: String) async throws -> BotStallActionOutcome { .applied }
    func sendChatApproval(environmentID: String?, threadID: String, text: String, binding: ChatApprovalTargetBindingRecord) async throws {}
}

/// Lists no bot the first time, and tells of its bot while the chat asks whether the computer is still syncing.
private final class Build23LateRoster: GoatBotClientCalls, @unchecked Sendable {
    private let lock = NSLock()
    private var isKnown = false

    func goatBotList() async throws -> [GoatBotFullBot] {
        guard lock.withLock({ isKnown }) else { return [] }
        return [GoatBotFullBot(
            id: "env-mac::goat", name: "GOAT", machineName: "Mac", machineID: "env-mac", isConnected: true,
            chats: [GoatBotChat(id: "chat", title: "GOAT")], isMain: true
        )]
    }

    func goatBotIsSyncing(machineID: String?) -> Bool {
        lock.withLock { isKnown = true }
        NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        return true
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

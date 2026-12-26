import XCTest
@testable import GoatMobileiOSCore

/// Build 24 lane L5: machine removal, terminals behind a hub, terminal query replies, push machine ids, refused offline
/// approvals, and names in place of raw ids.
@MainActor
final class Build24HubPushRemovalTests: XCTestCase {
    private static let env = "env-b24-studio"
    private static let node = "abcdefghijklmnopqrstuvwxyz"
    private static let other = "env-b24-mini"
    private static let otherNode = "bbcdefghijklmnopqrstuvwxyz"
    private static let peer = "peer-lidge"

    // MARK: - Set-up

    override func tearDown() async throws {
        for env in [Self.env, Self.other, "env-mbp"] { RefusedOfflineApprovalStore.shared.forget(environmentID: env) }
        GoatMachineNameDirectory.shared.update([])
    }

    private func makeClient(connect: Bool = true) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([(Self.env, Self.node, "Studio"), (Self.other, Self.otherNode, "Mini")].map { env, node, name in
            PersistedPairedMachineRecord(
                environmentID: env, nodeID: node, displayName: name,
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.example.test"], direct: [], hostAddress: "", routeKindRaw: "pen_relay"
            )
        })
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        client.workspaceBurstCoalesceNanoseconds = 0
        guard connect else { return (client, bridge) }
        _ = try await client.loadWorkspaceSnapshot()
        for env in [Self.env, Self.other] { try await connectMachine(env, client, bridge) }
        return (client, bridge)
    }

    private func connectMachine(_ env: String, _ client: LiveGoatCoreClient, _ bridge: FakeNativeClientBridge) async throws {
        let node = env == Self.env ? Self.node : Self.otherNode
        if !bridge.openedSockets.contains(where: { $0.nodeID == node }) { _ = try await client.reconnectMachine(id: env) }
        emit(["type": "phone_hello", "scopes": ["orchestration:read", "orchestration:operate", "terminal:operate"]], env, bridge)
        await client.waitForDrainIdle()
    }

    private func socket(_ env: String, _ bridge: FakeNativeClientBridge) -> String {
        let node = env == Self.env ? Self.node : Self.otherNode
        return bridge.openedSockets.last { $0.nodeID == node }?.socketID ?? ""
    }

    private func emit(_ frame: [String: Any], _ env: String, _ bridge: FakeNativeClientBridge) {
        bridge.emitInboundFrame(environmentID: env, socketID: socket(env, bridge), rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame))
    }

    private func waitUntil(_ what: String, _ condition: () -> Bool) async {
        let deadline = ContinuousClock.now + .seconds(10)
        while !condition(), ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep polls the condition with a deadline; it never reads a result after a fixed wait
            try? await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertTrue(condition(), what)
    }

    private func row(
        _ id: String, env: String = env, scope: String = "thr-1", kind: NativeOutboxKind = .threadMessage,
        payload: String = #"{"threadId":"thr-1","text":"old"}"#, status: String = "queued", error: String? = nil, at: UInt64 = 1
    ) -> NativeOutboxEntryRecord {
        NativeOutboxEntryRecord(
            entryID: id, clientRequestID: "cid-\(id)", environmentID: env, scopeID: scope, kind: kind, payloadJSON: payload,
            status: status, lastError: error, createdAtMs: at
        )
    }

    // MARK: - E2E-04, E2E-29: removing a machine

    func testRemovingAMachineDiscardsItsQueuedMessagesOnly() async throws {
        let (client, bridge) = try await makeClient(connect: false)
        bridge.outboxEntries = [
            row("outbox-1"), row("outbox-2", status: "retry_scheduled"), row("outbox-3", status: "failed_permanent"),
            row("approval-1", kind: .offlineApproval), row("outbox-other", env: Self.other),
        ]
        _ = try await client.removeMachine(id: Self.env)
        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), ["outbox-other"])
    }

    func testRemovingAMachineDiscardsItsThreadAndNewTaskDraftsOnly() async throws {
        let (client, _) = try await makeClient(connect: false)
        let drafts = ComposerDraftStore.live, tasks = NewTaskDraftStore.live
        let mine = ComposerDraftStore.key(environmentID: Self.env, threadID: "thr-1")
        let theirs = ComposerDraftStore.key(environmentID: Self.other, threadID: "thr-1")
        drafts.setDraft("unsent", attachments: [], for: mine)
        drafts.setDraft("keep", attachments: [], for: theirs)
        tasks.update("b24-mine") { $0.text = "unsent"; $0.environmentId = Self.env }
        tasks.update("b24-theirs") { $0.text = "keep"; $0.environmentId = Self.other }
        defer {
            drafts.setDraft("", attachments: [], for: mine); drafts.setDraft("", attachments: [], for: theirs)
            drafts.flush(); tasks.remove("b24-mine"); tasks.remove("b24-theirs")
        }
        _ = try await client.removeMachine(id: Self.env)
        XCTAssertNil(drafts.draft(for: mine))
        XCTAssertEqual(drafts.draft(for: theirs)?.text, "keep")
        XCTAssertNil(tasks.record("b24-mine"))
        XCTAssertEqual(tasks.record("b24-theirs")?.text, "keep")
    }

    /// Build 23 removed machines without their messages, and the app can die while one is being sent.
    func testPairingARemovedMachineAgainSendsNothingOld() async throws {
        let bridge = FakeNativeClientBridge()
        let client = LiveGoatCoreClient(
            bridge: bridge, identity: .preview, machineStore: NativePairedMachineStore(backend: InMemoryKeychainForRealHub()),
            enableNetworkMonitor: false
        )
        bridge.outboxEntries = [row("outbox-1", env: "env-mbp"), row("outbox-other", env: Self.other)]
        let machine = try await client.pairMachine(input: .qrPayload("goat2://pair?pen=\(Self.penLink())"))
        XCTAssertEqual(machine.id, "env-mbp")
        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), ["outbox-other"])
    }

    /// A machine that is already paired is admitted again on every account refresh, and must keep its messages.
    func testAdmittingANewMachineThroughTheAccountSendsNothingOld() throws {
        let bridge = FakeNativeClientBridge()
        let client = LiveGoatCoreClient(
            bridge: bridge, identity: .preview, machineStore: NativePairedMachineStore(backend: InMemoryKeychainForRealHub()),
            enableNetworkMonitor: false
        )
        let phoneKey = try bridge.newPhoneIdentity().noiseKeyB64
        func admit() throws {
            try client.admitCloudAccountMachine(
                environmentID: "env-cloud", nodeID: "node-cloud", displayName: "Studio", remoteNoisePubB64: "pub-1",
                relays: ["wss://relay.example.test"], phoneKey: phoneKey, keyRef: "goat.native.cloud.identity.b24"
            )
        }
        bridge.outboxEntries = [row("outbox-old", env: "env-cloud"), row("outbox-other", env: Self.other)]
        try admit()
        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), ["outbox-other"])
        bridge.outboxEntries.append(row("outbox-new", env: "env-cloud"))
        try admit()
        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), ["outbox-other", "outbox-new"])
    }

    /// The core refuses to delete a message that is being sent, so it goes when the send ends.
    func testAMessageBeingSentWhenItsMachineGoesAwayIsDiscardedAfterwards() async throws {
        let (client, bridge) = try await makeClient(connect: false)
        _ = try await client.removeMachine(id: Self.env)
        bridge.outboxEntries = [row("outbox-in-flight"), row("outbox-other", env: Self.other)]
        await client.drainPendingOutbox(environmentID: Self.env)
        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), ["outbox-other"])
    }

    func testAMachineThatIsOnlyOfflineKeepsItsMessages() async throws {
        let (client, bridge) = try await makeClient(connect: false)
        bridge.outboxEntries = [row("outbox-1")]
        await client.drainPendingOutbox(environmentID: Self.env)
        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), ["outbox-1"])
    }

    #if canImport(GoatClientCore)
    func testTheRustCoreForgetsARemovedMachineAndKeepsTheOther() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("b24-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let native = try UniFFINativeClientBridge(
            conversationsDBPath: folder.appendingPathComponent("conversations.sqlite").path,
            shellStorePath: folder.appendingPathComponent("shell.sqlite").path
        )
        let client = LiveGoatCoreClient(
            bridge: native, identity: .preview, machineStore: NativePairedMachineStore(backend: InMemoryKeychainForRealHub()),
            enableNetworkMonitor: false
        )
        for env in [Self.env, Self.other] {
            for (id, kind) in [("outbox", NativeOutboxKind.threadMessage), ("approval", .offlineApproval)] {
                _ = try native.enqueueOutbox(
                    entryID: "\(id)-\(env)", clientRequestID: "cid-\(id)-\(env)", environmentID: env, scopeID: "thr-1", kind: kind,
                    payloadJSON: #"{"threadId":"thr-1","text":"old"}"#, attachmentPaths: []
                )
            }
            _ = try client.setPersistedComposerDraftText(environmentID: env, scopeID: "thr-1", text: "draft")
            try native.saveThreadBaseline(environmentID: env, threadID: "thr-1", seq: 1, payloadJSON: "{}", essential: true)
        }
        // One is being sent: the core keeps it until the send ends.
        XCTAssertEqual(try native.takeReadyOutboxEntries(environmentID: Self.env, maxEntries: 1)?.entries.count, 1)
        _ = try await client.removeMachine(id: Self.env)
        XCTAssertEqual(try native.listOutbox(environmentID: Self.env, scopeID: "").count, 1)
        XCTAssertNil(try native.loadThreadBaseline(environmentID: Self.env, threadID: "thr-1"))
        XCTAssertEqual(try client.listPersistedComposerDrafts().filter { !$0.text.isEmpty }.map(\.environmentID), [Self.other])
        XCTAssertEqual(try native.listOutbox(environmentID: Self.other, scopeID: "").count, 2)
        XCTAssertNotNil(try native.loadThreadBaseline(environmentID: Self.other, threadID: "thr-1"))

        let sending = try XCTUnwrap(native.listOutbox(environmentID: Self.env, scopeID: "").first)
        let generation = try XCTUnwrap(native.composerOutbox.listOutboxEntries(environmentId: Self.env, scopeId: nil).first?.inFlightSocketGeneration)
        try native.requeueAbortedOutboxEntry(
            entryID: sending.entryID, clientRequestID: sending.clientRequestID, environmentID: Self.env,
            socketGeneration: generation, reason: "Environment disconnected before delivery ack"
        )
        await client.drainPendingOutbox(environmentID: Self.env)
        XCTAssertEqual(try native.listOutbox(environmentID: Self.env, scopeID: "").count, 0)
    }

    func testTheRustCoreSendsWhatWaitedBehindASettledApproval() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("b24-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let native = try UniFFINativeClientBridge(
            conversationsDBPath: folder.appendingPathComponent("conversations.sqlite").path,
            shellStorePath: folder.appendingPathComponent("shell.sqlite").path
        )
        for (id, kind) in [("approval", NativeOutboxKind.offlineApproval), ("outbox", .threadMessage)] {
            _ = try native.enqueueOutbox(
                entryID: id, clientRequestID: "cid-\(id)", environmentID: Self.env, scopeID: "thr-1", kind: kind,
                payloadJSON: #"{"threadId":"thr-1","text":"next"}"#, attachmentPaths: []
            )
        }
        let first = try XCTUnwrap(native.takeReadyOutboxEntries(environmentID: Self.env, maxEntries: 32))
        XCTAssertEqual(first.entries.map(\.entryID), ["approval"])
        try native.recordOutboxFailure(
            entryID: "approval", clientRequestID: "cid-approval", environmentID: Self.env, socketGeneration: first.generation,
            error: "Already answered.", permanent: true
        )
        XCTAssertEqual(try native.takeReadyOutboxEntries(environmentID: Self.env, maxEntries: 32)?.entries.count, 0, "It holds its thread back")
        XCTAssertTrue(try native.cancelOutbox(entryID: "approval"))
        XCTAssertEqual(try native.takeReadyOutboxEntries(environmentID: Self.env, maxEntries: 32)?.entries.map(\.entryID), ["outbox"])
    }
    #endif

    func testDraftKeysOfAMachine() {
        for key in ["m::thr-1", "m::m::thr-1", "default::m::thr-1", "m::project:p"] {
            XCTAssertTrue(ComposerDraftStore.draftKey(key, belongsTo: "m"), key)
        }
        for key in ["m2::thr-1", "default::thr-1", "default::m2::thr-1", "x::m::thr-1"] {
            XCTAssertFalse(ComposerDraftStore.draftKey(key, belongsTo: "m"), key)
        }
        XCTAssertFalse(ComposerDraftStore.draftKey("::thr-1", belongsTo: ""))
    }

    func testDraftsStillOnDiskAreRemovedToo() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("b24-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appendingPathComponent("drafts.json")
        let first = ComposerDraftStore(fileURL: file, scheduler: { _, _ in })
        first.setDraft("old", attachments: [], for: "m::thr-1")
        first.setDraft("keep", attachments: [], for: "n::thr-1")
        first.flush()
        let running = ComposerDraftStore(fileURL: file, scheduler: { _, _ in }, backgroundIO: true)
        running.removeDrafts(environmentID: "m")
        // The background store saves on its own queue.
        let deadline = ContinuousClock.now + .seconds(5)
        var last = ComposerDraftStore(fileURL: file, scheduler: { _, _ in })
        // Written under the keys of earlier builds, they are read back under the one key a thread has now.
        let old = ComposerDraftStore.key(environmentID: "m", threadID: "thr-1"), keep = ComposerDraftStore.key(environmentID: "n", threadID: "thr-1")
        while last.draft(for: old) != nil, ContinuousClock.now < deadline {
            last = ComposerDraftStore(fileURL: file, scheduler: { _, _ in })
        }
        withExtendedLifetime(running) {}
        XCTAssertNil(last.draft(for: old))
        XCTAssertNil(last.draft(for: "m::thr-1"))
        XCTAssertEqual(last.draft(for: keep)?.text, "keep")
    }

    private static func penLink() -> String {
        var bytes: [UInt8] = [2] + Array(repeating: 0x11, count: 16) + Array(repeating: 0x22, count: 32) + Array(repeating: 0x33, count: 32)
        let expires = UInt32(Date().timeIntervalSince1970) + 600, relay = Array("https://158-180-76-7.sslip.io".utf8)
        withUnsafeBytes(of: expires.bigEndian) { bytes.append(contentsOf: $0) }
        bytes += [1, UInt8(relay.count)] + relay + [1, 4, 100, 64, 1, 9, 0xB7, 0xAD]
        return Data(bytes).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }

    // MARK: - E2E-15: a terminal behind a hub

    private func subscriptions(_ bridge: FakeNativeClientBridge) -> [[String: Any]] {
        bridge.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .filter { $0["type"] as? String == "subscribe_terminal" }
    }

    private func openRelayedTerminal(
        _ client: LiveGoatCoreClient, _ bridge: FakeNativeClientBridge
    ) async throws -> (TerminalOutputSubscription, B24Box<[LiveTerminalLifecycleEvent]>, B24Box<[String]>) {
        let id = LiveTerminalSessionID.encode(environmentID: Self.env, remoteNodeID: Self.peer, rawTerminalID: "t1")
        let events = B24Box<[LiveTerminalLifecycleEvent]>([]), failures = B24Box<[String]>([])
        let subscription = TerminalOutputSubscription()
        subscription.startResilient(
            sessionID: id, client: client, receive: { _, _ in },
            onLifecycleEvent: { event in events.withValue { $0.append(event) } },
            fail: { message in failures.withValue { $0.append(message) } }
        )
        await waitUntil("The terminal subscribes") { self.subscriptions(bridge).count == 1 }
        let sub = try XCTUnwrap(subscriptions(bridge).last?["subId"] as? String)
        emit(["type": "terminal_output", "subId": sub, "terminalId": "t1", "data": "$ ", "cursor": ["epoch": 3, "position": 2]], Self.env, bridge)
        return (subscription, events, failures)
    }

    func testARelayedTerminalAttachesAgainAfterItsMachineWasUnreachable() async throws {
        let (client, bridge) = try await makeClient()
        let (subscription, events, failures) = try await openRelayedTerminal(client, bridge)
        defer { subscription.cancel() }
        let first = try XCTUnwrap(subscriptions(bridge).last?["subId"] as? String)
        emit(["type": "error", "subId": first, "code": "remote_unreachable", "message": "lidge is offline or unreachable"], Self.env, bridge)
        await waitUntil("The terminal attaches again") { self.subscriptions(bridge).count >= 2 }
        XCTAssertEqual(failures.value, [])
        XCTAssertTrue(events.value.contains(.transportDisconnected))
        let after = subscriptions(bridge).last?["after"] as? [String: Any]
        XCTAssertEqual(after?["position"] as? Int, 2, "It goes on where it stopped")
    }

    func testAFinalTerminalErrorStillEndsTheTerminal() async throws {
        let (client, bridge) = try await makeClient()
        let (subscription, _, failures) = try await openRelayedTerminal(client, bridge)
        defer { subscription.cancel() }
        let first = try XCTUnwrap(subscriptions(bridge).last?["subId"] as? String)
        emit(["type": "error", "subId": first, "code": "terminal_error", "message": "t1: no such terminal"], Self.env, bridge)
        await waitUntil("The error shows") { failures.value.count == 1 }
        XCTAssertEqual(subscriptions(bridge).count, 1)
    }

    func testAnOutageWithoutItsCodeIsRecognizedForARelayedTerminalOnly() async throws {
        for (node, isOutage) in [(Self.peer, true), (nil, false)] as [(String?, Bool)] {
            let broker = LiveTerminalOutputBroker()
            let stream = broker.subscribeEvents(subID: "s", environmentID: Self.env, remoteNodeID: node, rawTerminalID: "t1", onCancel: {})
            broker.failSubscription(subID: "s", environmentID: Self.env, message: "lidge is offline or unreachable")
            do {
                for try await event in stream { XCTFail("A failed attach reports nothing first: \(event)") }
                XCTFail("The stream ends with an error")
            } catch { XCTAssertEqual(error is LiveTerminalStreamDisconnectError, isOutage) }
        }
    }

    /// Reporting a reconnect would send the typing that waits into a machine that is still away, and restart the backoff.
    func testAnAttachThatKeepsFailingNeverReadsAsAReconnect() async {
        let attaches = B24Box<[ContinuousClock.Instant]>([]), events = B24Box<[LiveTerminalLifecycleEvent]>([])
        let broker = LiveTerminalOutputBroker()
        let loop = Task { @MainActor in
            await TerminalOutputSubscription.runResilientLoop(
                subscribe: { _ in
                    attaches.withValue { $0.append(.now) }
                    let stream = broker.subscribeEvents(subID: "s", environmentID: "e", remoteNodeID: "p", rawTerminalID: "t", onCancel: {})
                    broker.failSubscription(subID: "s", environmentID: "e", message: "", code: "remote_unreachable")
                    return stream
                },
                isEnvironmentOnline: { true }, notificationCenter: NotificationCenter(), receive: { _, _ in },
                onLifecycleEvent: { event in events.withValue { $0.append(event) } }, fail: { XCTFail($0) }
            )
        }
        await waitUntil("Four attaches") { attaches.value.count >= 4 }
        loop.cancel()
        await loop.value
        XCTAssertEqual(events.value, [.transportDisconnected])
        let times = attaches.value
        XCTAssertGreaterThanOrEqual(times[3] - times[2], .milliseconds(390), "The wait doubles from 100 ms")
    }

    func testAMachineThatComesBackEndsTheWaitAtOnce() async {
        let online = B24Box(true), attaches = B24Box(0), center = NotificationCenter()
        let loop = Task { @MainActor in
            await TerminalOutputSubscription.runResilientLoop(
                subscribe: { _ in
                    attaches.withValue { $0 += 1 }
                    // The hub's own list of machines follows the failed attach.
                    if attaches.value == 1 { online.withValue { $0 = false } }
                    throw LiveTerminalStreamDisconnectError.transportDisconnected
                },
                isEnvironmentOnline: { online.value }, notificationCenter: center, maxBackoffMs: 60_000, receive: { _, _ in },
                onLifecycleEvent: { _ in }, fail: { XCTFail($0) }
            )
        }
        await waitUntil("The first attach") { attaches.value == 1 }
        online.withValue { $0 = true }
        // Posted until it is heard: the loop may not wait yet.
        await waitUntil("The next attach") {
            center.post(name: .goatLiveWorkspaceDidChange, object: nil)
            return attaches.value >= 2
        }
        loop.cancel()
        await loop.value
    }

    // MARK: - E2E-23: terminal query replies

    func testQueriesAreAnsweredOnlyAfterTheReplay() {
        var gate = TerminalReplayGate(now: 0)
        XCTAssertFalse(gate.isOpen)
        gate.receive(.statusChanged(status: .running, exitCode: nil), now: 0.1)
        gate.receive(.resumed(cursor: TerminalCursor(epoch: 1, byteOffset: 9), resumed: false), now: 0.1)
        gate.output(now: 0.2)
        gate.tick(now: 0.3)
        XCTAssertFalse(gate.isOpen, "The host is still replaying")
        gate.receive(.resized(cols: 80, rows: 24, leads: nil), now: 0.4)
        XCTAssertTrue(gate.isOpen)
        gate.receive(.transportDisconnected, now: 5)
        XCTAssertFalse(gate.isOpen, "The next attach replays again")
    }

    func testAnOlderHostThatSendsNoGridStillGetsAnswers() {
        var paused = TerminalReplayGate(now: 0)
        paused.output(now: 1.5)
        paused.tick(now: 3)
        XCTAssertFalse(paused.isOpen)
        paused.tick(now: 3.5)
        XCTAssertTrue(paused.isOpen)
        var busy = TerminalReplayGate(now: 0)
        for second in 1...9 { busy.output(now: Double(second)); busy.tick(now: Double(second)) }
        XCTAssertFalse(busy.isOpen)
        busy.output(now: 10)
        busy.tick(now: 10)
        XCTAssertTrue(busy.isOpen, "A spinner cannot keep it closed")
    }

    func testAnAnswerOnItsWayIsDroppedWhenItsSurfaceCloses() async {
        let received = B24Box<[String]>([])
        let old = TerminalReplySink { reply in received.withValue { $0.append(reply) } }
        let new = TerminalReplySink { reply in received.withValue { $0.append(reply) } }
        for sink in [old, new] { sink.receive(TerminalReplayFence.answer) }
        old.receive(Data("\u{1B}[?62;c".utf8))
        old.close()
        new.receive(Data("\u{1B}[1;1R".utf8))
        await waitUntil("The new surface answers") { !received.value.isEmpty }
        XCTAssertEqual(received.value, ["\u{1B}[1;1R"])
    }

    func testAnswersBeforeTheFenceAreDropped() async {
        let received = B24Box<[String]>([])
        let sink = TerminalReplySink { reply in received.withValue { $0.append(reply) } }
        sink.receive(Data("\u{1B}[?62;c".utf8))
        sink.receive(Data("\u{1B}[1;1R".utf8) + TerminalReplayFence.answer + Data("\u{1B}[2;2R".utf8))
        sink.receive(Data("\u{1B}[3;3R".utf8))
        await waitUntil("Both later answers") { received.value.count >= 2 }
        XCTAssertEqual(received.value, ["\u{1B}[2;2R", "\u{1B}[3;3R"])
    }

    func testTheFenceNeverBreaksASequenceOrACharacter() {
        for whole in ["", "$ ", "한", "😀", "\u{1B}[31m", "\u{1B}[31mred", "\u{1B}]0;title\u{07}", "\u{1B}]0;title\u{1B}\\", "\u{1B}(B", "\u{1B}7$ 한"] {
            XCTAssertTrue(TerminalReplayFence.canFollow(Data(whole.utf8)), whole.debugDescription)
        }
        for part in ["\u{1B}", "\u{1B}[", "\u{1B}[3", "\u{1B}[?25", "\u{1B}]0;title", "\u{1B}P+q", "\u{1B}(", "ok\u{1B}[31m\u{1B}"] {
            XCTAssertFalse(TerminalReplayFence.canFollow(Data(part.utf8)), part.debugDescription)
        }
        for text in ["한", "😀", "é"] {
            for cut in 1..<text.utf8.count {
                XCTAssertFalse(TerminalReplayFence.canFollow(Data(text.utf8.prefix(cut))), text)
                XCTAssertFalse(TerminalReplayFence.canFollow(Data("\u{1B}[0m".utf8) + Data(text.utf8.prefix(cut))), text)
            }
        }
        // A slice keeps the indices of the data it comes from.
        XCTAssertTrue(TerminalReplayFence.canFollow(Data("xx\u{1B}[0m".utf8).dropFirst(2)))
    }

    func testAnAnswerNeverWaitsForAReconnectWhileTypingDoes() async throws {
        let (client, bridge) = try await makeClient()
        let terminal: [String: Any] = ["terminalId": "t1", "threadId": "thr-1", "cwd": "/repo", "title": "zsh", "cols": 80, "rows": 24, "live": true]
        let listed = LiveGoatCoreClientProjections.encodeJSON(["terminals": [terminal], "terminal": terminal])
        bridge.rpcResponder = { _, _ in (true, listed, nil) }
        let vm = TerminalViewModel(
            threadID: "thr-1", client: client, environmentID: Self.env, target: .existing(terminalId: "t1"),
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        await vm.loadRoute()
        let id = try XCTUnwrap(vm.activeSession?.sessionID)
        let reply = "\u{1B}[?62;c"
        vm.applyLiveLifecycleEvent(.transportDisconnected)
        vm.sendQueryReply(reply, forSessionID: id)
        _ = await vm.writeTerminal("ls")
        await vm.drainInput()
        XCTAssertEqual(vm.queuedReconnectInputCount, 1, "Only the typing waits")
        vm.applyLiveLifecycleEvent(.transportReconnected)
        await vm.drainInput()
        let typed = { bridge.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .filter { $0["type"] as? String == "terminal_input" }.compactMap { $0["data"] as? String } }
        await waitUntil("The typing goes out") { typed() == ["ls"] }
        vm.pendingModifier.toggle(.ctrl)
        vm.sendQueryReply(reply, forSessionID: id)
        vm.sendQueryReply(reply, forSessionID: "another terminal")
        await vm.drainInput()
        XCTAssertEqual(typed(), ["ls", reply])
        XCTAssertEqual(vm.pendingModifier.pending, .ctrl, "Ctrl waits for the person's next key")
    }

    #if canImport(GoatClientCore)
    func testAllFramesOfATerminalShareOneQueue() {
        for type in ["terminal_output", "terminal_resume", "terminal_resized", "terminal_status", "terminal_exited"] {
            let frame = #"{"type":"\#(type)","subId":"s","terminalId":"t1"}"#
            XCTAssertEqual(UniFFINativeClientBridge.InboundFrameLaneClassifier.classify(rawJSON: frame), .urgent, type)
        }
    }
    #endif

    // MARK: - E2E-17: push machine ids

    func testAPushLinkOpensOnThePairedMachine() async throws {
        let (client, _) = try await makeClient(connect: false)
        func opened(_ payload: [String: Any]) async throws -> GoatDeepLink {
            try await XCTUnwrap(GoatDeepLink.fromNotificationUserInfo(payload)).resolvingPushMachine(with: client)
        }
        let paired = GoatThreadRef(environmentId: Self.env, threadId: "\(Self.env)::thr-9")
        for key in ["environmentId", "machineId", "nodeId"] {
            let link = try await opened(["kind": "turn_completed", key: Self.node, "threadId": "thr-9"])
            XCTAssertEqual(link, .detail(.thread(.existing(paired))), key)
        }
        let same = try await opened(["kind": "turn_completed", "environmentId": Self.env, "threadId": "thr-9"])
        XCTAssertEqual(same, .detail(.thread(.existing(paired))))
        let bot = try await opened(["kind": "bot_reply", "environmentId": Self.node, "botId": "bot-main"])
        XCTAssertEqual(bot, .detail(.goatBot(botId: "bot-main", rosterEnvironmentId: Self.env)))
        // A machine behind a hub has no pairing of its own; its node id is its key.
        XCTAssertEqual(client.pairedEnvironmentID(forPushMachine: Self.peer), Self.peer)
        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(accessGroup: nil, backend: InMemoryKeychainBackend(), protectedDataGate: gate)
        let cutover = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: gate))
        _ = await cutover.awaitMigration(waitForUnlock: false)
        let wrapped = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: cutover)
        XCTAssertEqual(LiveGoatCoreClient.pairedEnvironmentID(forPushMachine: Self.node, client: wrapped), Self.env)
    }

    /// A link names the bot's computer by its node id, and the card still reads the artifact there.
    func testAnArtifactLinkedOnTheBotsOwnComputerIsReadThere() async throws {
        let (client, _) = try await makeClient(connect: false)
        let model = GoatBotFullViewModel(service: PreviewGoatBotFullService())
        model.liveVoiceClient = client
        model.bot = GoatBotFullBot(id: "main", name: "GOAT", machineName: "Studio", machineID: Self.env, isConnected: true, chats: [])
        func computer(_ host: String?) -> String? {
            GoatBotArtifactCard(artifact: GoatBotArtifactRef(artifactID: "art_1", title: "Plan", machineLabel: "", host: host), viewModel: model).machineID
        }
        XCTAssertEqual([computer(nil), computer(Self.env), computer(Self.node)], [Self.env, Self.env, Self.env])
        XCTAssertNil(computer(Self.peer), "another computer is asked only on a tap")
    }

    func testAPushForTheThreadOnScreenIsRecognized() {
        let presence = ForegroundPresenceSnapshot(isVisible: true, activeThreadIDs: ["\(Self.env)::thr-9"], activeEnvironmentID: Self.env)
        let push = ["kind": "turn_completed", "environmentId": Self.node, "threadId": "thr-9"]
        XCTAssertTrue(ForegroundNotificationPolicy.notificationTargetsActiveConversation(
            userInfo: push, presence: presence, resolveMachine: { $0 == Self.node ? Self.env : $0 }
        ))
        XCTAssertFalse(ForegroundNotificationPolicy.notificationTargetsActiveConversation(
            userInfo: push, presence: presence, resolveMachine: { $0 == Self.node ? Self.other : $0 }
        ))
    }

    func testAPushReplyReachesTheMachineNamedByItsNodeID() async throws {
        let (client, bridge) = try await makeClient()
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let outcome = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.replyActionIdentifier, userText: "go on",
            userInfo: ["kind": "turn_completed", "environmentId": Self.otherNode, "threadId": "thr-9"], client: client
        )
        XCTAssertEqual(outcome, .accepted)
        XCTAssertEqual(bridge.recordedRPCs.last { $0.method == "send_input" }?.environmentID, Self.other)
    }

    // MARK: - E2E-21: a refused offline approval

    func testARefusedOfflineApprovalLetsTheNextMessageGo() async throws {
        let (client, bridge) = try await makeClient()
        bridge.rpcStructuredResponder = { method, _ -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) in
            method == "resolve_request" ? (false, nil, "not_found", "This request was already answered.") : (true, "{}", nil, nil)
        }
        bridge.outboxEntries = [
            row("approval-r1-c", kind: .offlineApproval, payload: #"{"threadId":"thr-1","requestId":"r1","outcome":"accept"}"#),
            row("outbox-next", at: 2),
        ]
        await client.drainPendingOutbox(environmentID: Self.env)
        XCTAssertTrue(bridge.recordedRPCs.contains { $0.method == "send_input" })
        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), [])
        let told = try XCTUnwrap(RefusedOfflineApprovalStore.shared.pending.last)
        XCTAssertEqual(told.id, "approval-r1-c")
        XCTAssertEqual(told.threadRef, GoatThreadRef(environmentId: Self.env, threadId: "\(Self.env)::thr-1"))
        GoatMachineNameDirectory.shared.update([
            MachineSummary(id: Self.env, name: "Studio", transportLabel: "Pen", status: .online, activeThreadCount: 0),
        ])
        XCTAssertEqual(
            told.message(korean: false),
            "Studio did not take the answer you gave while it was offline. This request was already answered. "
                + "Messages waiting in this thread are sent next."
        )
    }

    /// What a hub answers when it cannot reach the machine behind it, or lost it after sending (reason code, message).
    private static let awayAnswers = [
        ("peer_unreachable", "Peer host 'lidge' is unknown or offline"),
        ("peer_unreachable", "Could not reach peer 'lidge' over Pen 2"),
        ("peer_unreachable", "node-9 did not answer in time: it may be asleep or offline, or its Pen link is down"),
        ("unknown_outcome", "The remote machine may have applied this command; retry with the same request key"),
    ]

    func testAnApprovalForAMachineBehindAHubThatIsAwayIsKept() async throws {
        let (client, bridge) = try await makeClient()
        for (code, message) in Self.awayAnswers {
            bridge.rpcStructuredResponder = { _, _ -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) in (false, nil, code, message) }
            bridge.outboxEntries = [row("approval-r1-c", kind: .offlineApproval)]
            await client.drainPendingOutbox(environmentID: Self.env)
            XCTAssertEqual(bridge.outboxEntries.map(\.entryID), ["approval-r1-c"], message)
        }
        XCTAssertFalse(RefusedOfflineApprovalStore.shared.pending.contains { $0.environmentID == Self.env })
    }

    /// The core gives up after five attempts, about 15 seconds. The machine can be away for longer.
    func testAnApprovalThatRanOutOfAttemptsWhileItsMachineWasAwayIsSentAgain() async throws {
        let (client, bridge) = try await makeClient()
        let saved = Self.awayAnswers.map(\.1) + ["socket reconnected before delivery ack", "요청 시간이 초과되었습니다. 다시 시도해 주세요."]
        for message in saved {
            let before = bridge.recordedRPCs.filter { $0.method == "resolve_request" }.count
            bridge.rpcStructuredResponder = { _, _ -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) in (true, "{}", nil, nil) }
            bridge.outboxEntries = [
                row("approval-r1-c", kind: .offlineApproval, status: "failed", error: message),
                row("approval-r2-c", scope: "thr-2", kind: .offlineApproval, status: "failed", error: message),
            ]
            await client.drainPendingOutbox(environmentID: Self.env)
            XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "resolve_request" }.count, before + 2, message)
            XCTAssertEqual(bridge.outboxEntries.map(\.entryID), [], message)
        }
        XCTAssertFalse(RefusedOfflineApprovalStore.shared.pending.contains { $0.environmentID == Self.env })
    }

    /// Errors without a reason code can arrive already translated, so their words say nothing about a refusal.
    func testOnlyAnAnswerWithAReasonCodeRefusesAnApproval() async throws {
        let original = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(original) }
        for language in ["en", "ko"] {
            GoatL10n.setActiveLocale(Locale(identifier: language))
            let temporary: [any Error] = [
                GoatCoreError.rpcFailure(message: "RPC 'resolve_request' timed out after 15000ms."), URLError(.timedOut),
                GoatCoreError.transportBackpressure, GoatCoreError.authExpired(environmentID: Self.env),
                GoatCoreError.rpcFailure(message: GoatCoreError.sanitizeErrorText("PenTransportError: stream closed")),
                GoatCoreError.rpcFailure(message: GoatCoreError.sanitizeErrorText("socket closed")),
                GoatCoreError.rpcFailure(message: "Session for this machine expired. Re-pair to reconnect."),
                LiveStructuredRPCError(reason: "unavailable", message: "x"),
            ]
            for error in temporary { XCTAssertFalse(LiveGoatCoreClient.isApprovalRefusal(error), "\(language) \(error)") }
        }
        XCTAssertTrue(LiveGoatCoreClient.isApprovalRefusal(LiveStructuredRPCError(reason: "not_found", message: "This request was already answered.")))
        XCTAssertTrue(LiveGoatCoreClient.isApprovalRefusal(LiveHostRpcSessionCoordinator.mapRoutedRpcError(.payloadTooLarge(bytes: 2, limit: 1))))

        // The same through a drain, with the app in Korean and an answer that carries no code.
        let (client, bridge) = try await makeClient()
        bridge.rpcStructuredResponder = { _, _ -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) in
            (false, nil, nil, "일시적인 연결 오류가 발생했습니다. 잠시 후 다시 시도해 주세요.")
        }
        bridge.outboxEntries = [row("approval-r1-c", kind: .offlineApproval)]
        await client.drainPendingOutbox(environmentID: Self.env)
        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), ["approval-r1-c"])
        XCTAssertFalse(RefusedOfflineApprovalStore.shared.pending.contains { $0.environmentID == Self.env })
    }

    #if canImport(GoatClientCore)
    func testTheRustCoreQueuesAnApprovalAgainAfterItsLastAttempt() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("b24-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let native = try UniFFINativeClientBridge(
            conversationsDBPath: folder.appendingPathComponent("conversations.sqlite").path,
            shellStorePath: folder.appendingPathComponent("shell.sqlite").path
        )
        let client = LiveGoatCoreClient(
            bridge: native, identity: .preview, machineStore: NativePairedMachineStore(backend: InMemoryKeychainForRealHub()),
            enableNetworkMonitor: false
        )
        _ = try native.enqueueOutbox(
            entryID: "approval", clientRequestID: "cid", environmentID: Self.env, scopeID: "thr-1", kind: .offlineApproval,
            payloadJSON: #"{"threadId":"thr-1","requestId":"r1","outcome":"accept"}"#, attachmentPaths: []
        )
        var now = LiveGoatCoreClient.outboxNowMs(), attempts = 0
        while attempts < 20, try !native.composerOutbox.takeReadyForDispatch(
            environmentId: Self.env, socketGeneration: 1, nowMs: now, maxEntries: 1
        ).isEmpty {
            attempts += 1
            _ = try native.composerOutbox.recordTransientFailure(clientRequestId: "cid", socketGeneration: 1, error: "요청 시간이 초과되었습니다.", nowMs: now)
            now += 60_000
        }
        XCTAssertEqual(attempts, 5)
        let last = try XCTUnwrap(native.listOutbox(environmentID: Self.env, scopeID: "").first)
        XCTAssertEqual(last.status, "failed")
        let again = try XCTUnwrap(client.requeueFailedApprovals(environmentID: Self.env).first)
        XCTAssertEqual(again.status, "queued")
        XCTAssertEqual(again.clientRequestID, "cid")
    }
    #endif

    func testRefusedApprovalsAreKeptUntilSeen() throws {
        let suite = "b24-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = RefusedOfflineApprovalStore(defaults: defaults)
        for n in 0..<10 { store.record(RefusedOfflineApproval(row("a\(n)", kind: .offlineApproval), reason: nil)) }
        XCTAssertEqual(RefusedOfflineApprovalStore(defaults: defaults).pending.map(\.id), (2..<10).map { "a\($0)" })
        store.acknowledge("a2")
        XCTAssertEqual(store.pending.first?.id, "a3")
        store.forget(environmentID: Self.env)
        XCTAssertTrue(store.pending.isEmpty)
    }

    /// The saved text does not say why it failed, so the machine is asked once more.
    func testAnApprovalThatAnEarlierBuildLeftRefusedNoLongerBlocks() async throws {
        let (client, bridge) = try await makeClient()
        bridge.rpcStructuredResponder = { method, _ -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) in
            method == "resolve_request" ? (false, nil, "not_found", "This request was already answered.") : (true, "{}", nil, nil)
        }
        bridge.outboxEntries = [
            row("approval-old", kind: .offlineApproval, status: "failed", error: "Already answered."), row("outbox-next", at: 2),
        ]
        await client.drainPendingOutbox(environmentID: Self.env)
        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), [])
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "resolve_request" }.count, 1)
        XCTAssertEqual(RefusedOfflineApprovalStore.shared.pending.last?.id, "approval-old")
    }

    func testAnApprovalFromBeforeANewPairingIsNotSent() async throws {
        let (client, bridge) = try await makeClient()
        bridge.outboxEntries = [
            row("approval-stale", kind: .offlineApproval, status: "failed", error: "offline approval rejected by updated tombstone floor"),
        ]
        await client.drainPendingOutbox(environmentID: Self.env)
        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), [])
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "resolve_request" })
        let told = try XCTUnwrap(RefusedOfflineApprovalStore.shared.pending.last)
        XCTAssertEqual(told.id, "approval-stale")
        XCTAssertNil(told.reason)
    }

    func testAnApprovalThatCouldNotBeSentYetIsKept() async throws {
        let (client, bridge) = try await makeClient()
        bridge.rpcStructuredResponder = { _, _ -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) in (false, nil, "unavailable", "The host is busy, try again.") }
        bridge.outboxEntries = [row("approval-r1-c", kind: .offlineApproval)]
        await client.drainPendingOutbox(environmentID: Self.env)
        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), ["approval-r1-c"])
    }

    // MARK: - UX-09, UX-16: names

    func testOfflineErrorsNeverShowAnEnvironmentID() {
        for error in [GoatCoreError.environmentOffline(environmentID: "3c8c75d1-921f"), .authExpired(environmentID: "3c8c75d1-921f")] {
            XCTAssertFalse(error.localizedDescription.contains("3c8c75d1-921f"), error.localizedDescription)
            XCTAssertFalse(GoatCoreError.userFacingMessage(for: error).contains("3c8c75d1-921f"))
        }
    }

    func testOfflineErrorsNameAKnownMachine() {
        GoatMachineNameDirectory.shared.update([
            MachineSummary(id: "m1", name: "Studio", transportLabel: "Pen", status: .offline, activeThreadCount: 0),
            MachineSummary(id: "m2", name: "m2", transportLabel: "Pen", status: .offline, activeThreadCount: 0),
        ])
        XCTAssertEqual(GoatCoreError.environmentOffline(environmentID: "m1").localizedDescription, "Studio is offline.")
        XCTAssertEqual(GoatCoreError.environmentOffline(environmentID: "Studio").localizedDescription, "Studio is offline.")
        XCTAssertEqual(GoatCoreError.environmentOffline(environmentID: "Demo Mac").localizedDescription, "Demo Mac is offline.")
        XCTAssertEqual(GoatCoreError.environmentOffline(environmentID: "m2").localizedDescription, "This machine is offline.")
    }

    func testAnUntitledThreadNeverShowsItsID() throws {
        let gaps = InboxFeedGapsSummary(
            gaps: [InboxFeedGaps(environmentID: "e", unreadableThreadIDs: ["thr_9f2"])],
            machines: [MachineSummary(id: "e", name: "Studio", transportLabel: "Pen", status: .online, activeThreadCount: 0)],
            threads: []
        )
        XCTAssertEqual(gaps.threads.map(\.title), ["Untitled thread"])
        let sent = ComposerContextSerializer.prepareForSend(text: "See [](goat-thread://v1/thr_9f2)").text
        XCTAssertFalse(sent.contains("Thread: thr_9f2"), sent)
        let thread = ThreadSummary(id: "e::thr_9f2", title: "", projectName: "", machineName: "Studio", previewText: "", runState: .idle, unreadCount: 0, isPinned: false, isArchived: false, isOwnedAgent: false, machineID: "e")
        XCTAssertEqual(ComposerMentionSource.threadCandidates([thread]).map(\.title), ["Untitled thread"])
    }
}

private final class B24Box<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var storage: Value
    init(_ initial: Value) { storage = initial }
    func withValue(_ body: (inout Value) -> Void) { lock.withLock { body(&storage) } }
    var value: Value { lock.withLock { storage } }
}

#if canImport(UIKit) && canImport(GhosttyKit)
import UIKit

/// The real Ghostty surface: what it writes while the host replays, and afterwards.
@MainActor
final class Build24TerminalSurfaceReplyTests: XCTestCase {
    /// Old history asks for the device attributes. A live program asks for the status, whose answer looks different.
    private static let oldQuery = Data("\u{1B}[c".utf8)
    private static let liveQuery = Data("\u{1B}[5n".utf8)
    private static let liveAnswer = "\u{1B}[0n"

    /// The test bundle has no window; the surface only needs a size.
    private func makeView(_ replies: B24Box<[String]>) -> GoatTerminalCoreView {
        let view = GoatTerminalCoreView(frame: CGRect(x: 0, y: 0, width: 390, height: 600))
        view.onQueryReply = { reply in replies.withValue { $0.append(reply) } }
        view.layoutIfNeeded()
        return view
    }

    /// Answers arrive in the order of their queries, so once the live one is there, every old one would be too.
    private func askLive(_ view: GoatTerminalCoreView, _ replies: B24Box<[String]>, answers count: Int) async {
        view.writeOutput(Self.liveQuery, reset: false)
        let deadline = ContinuousClock.now + .seconds(10)
        while replies.value.filter({ $0 == Self.liveAnswer }).count < count, ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep polls for the answer with a deadline; it never reads a result after a fixed wait
            try? await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(replies.value, Array(repeating: Self.liveAnswer, count: count))
    }

    func testReplayedQueriesGetNoAnswerAndLiveOnesDo() async {
        let replies = B24Box<[String]>([])
        let view = makeView(replies)
        view.writeOutput(Data("$ ".utf8) + Self.oldQuery, reset: false)
        XCTAssertNotNil(view.surface)
        view.writeOutput(Self.oldQuery, reset: false)
        view.answersQueries = true
        await askLive(view, replies, answers: 1)

        view.fontSize = 12 // Builds a new surface, which replays everything above.
        await askLive(view, replies, answers: 2)

        view.answersQueries = false
        view.writeOutput(Self.oldQuery, reset: false)
        view.answersQueries = true
        await askLive(view, replies, answers: 3)
    }

    /// The host sends the end of the replay right behind it, so the gate opens while Ghostty still works on the replay.
    /// 40 queries stay below the 64 messages at which the vendored Ghostty blocks on its own mailbox (see the devlog).
    func testOpeningRightAfterALongReplayAnswersNothingOld() async {
        let replies = B24Box<[String]>([])
        let view = makeView(replies)
        let page = Data(String(repeating: "line of history\r\n", count: 50).utf8) + Self.oldQuery
        view.writeOutput((0..<40).reduce(into: Data()) { data, _ in data += page }, reset: false)
        view.answersQueries = true
        await askLive(view, replies, answers: 1)
    }

    func testAReplayThatStopsInsideASequenceIsFinishedFirst() async {
        let replies = B24Box<[String]>([])
        let view = makeView(replies)
        view.writeOutput(Self.oldQuery + Data("\u{1B}[3".utf8), reset: false)
        view.answersQueries = true
        XCTAssertTrue(view.replayFencePending)
        view.writeOutput(Data("1mred".utf8), reset: false)
        XCTAssertFalse(view.replayFencePending)
        await askLive(view, replies, answers: 1)
        let captured = B24Box("")
        view.onCapture = { payload in captured.withValue { $0 = payload["text"] as? String ?? "" } }
        view.captureRequest = 1
        XCTAssertTrue(captured.value.hasPrefix("red"), "The sequence stayed whole: \(captured.value.debugDescription)")
    }
}
#endif

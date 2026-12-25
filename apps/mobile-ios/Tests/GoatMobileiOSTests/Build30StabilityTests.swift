import XCTest
@testable import GoatMobileiOSCore

/// Build 30: how many feed rows stay mounted, which web visual gives way, what a cold start with two hubs closes, and the record
/// that names a bot.
@MainActor
final class Build30StabilityTests: XCTestCase {
    // MARK: The rows below the lazy stack

    private struct Row: Identifiable { let id: String }

    /// A turn of short rows that the reader follows. Returns the most rows that were mounted at once, below the lazy stack.
    private func mostMounted(rows count: Int, height: CGFloat, viewport: CGFloat, replyAt reply: Int? = nil) -> Int {
        var eager = ThreadFeedEagerRows(), rows = (0..<40).map { Row(id: "\($0)") }, most = 0
        for next in 40..<count {
            rows.append(Row(id: "\(next)"))
            let end = CGFloat(rows.count) * height
            let start = eager.start(in: rows, isReply: { $0.id == reply.map(String.init) }) { id in
                // As `ThreadFeedRowPlaces.isFarAbove` for a feed that stands at its end.
                CGFloat(Int(id)! + 1) * height - (end - viewport) < -viewport
            }
            most = max(most, rows.count - start)
        }
        return most
    }

    func testTheMountedRowsAreBoundedByTheScreenAndNotByTheTurn() {
        // Two screens of rows, and one batch that waits to go.
        for height: CGFloat in [28, 44, 90] {
            let bound = Int(2 * 760 / height) + 1 + ThreadFeedEagerRows.batch
            XCTAssertLessThanOrEqual(mostMounted(rows: 1_500, height: height, viewport: 760), max(bound, ThreadFeedEagerRows.atMost), "\(height) pt")
        }
        XCTAssertLessThanOrEqual(mostMounted(rows: 1_500, height: 900, viewport: 760), ThreadFeedEagerRows.atMost, "tall rows")
    }

    func testAReplyBeingWrittenStaysHoweverManyRowsFollow() {
        XCTAssertEqual(mostMounted(rows: 300, height: 28, viewport: 760, replyAt: 60), 240, "60 to 299")
    }

    func testRowsGoInBatches() {
        let open = (0..<100).map { Row(id: "\($0)") }, more = (0..<130).map { Row(id: "\($0)") }
        func start(leaving: Range<Int>) -> Int {
            var eager = ThreadFeedEagerRows()
            _ = eager.start(in: open, isReply: { _ in false }) { _ in false }
            return eager.start(in: more, isReply: { _ in false }) { leaving.contains(Int($0)!) }
        }
        XCTAssertEqual(start(leaving: 0..<107), 96, "11 rows are too few")
        XCTAssertEqual(start(leaving: 0..<108), 108)
        XCTAssertEqual(start(leaving: 97..<130), 96, "the first one is still in sight")
        XCTAssertEqual(start(leaving: 0..<130), 118, "the last 12 stay")
    }

    // MARK: Web visuals

    private let one = UUID(), two = UUID(), coming = UUID()

    /// Two visuals on screen, "two" used last, and a third one whose card is mounted below the screen without a place.
    private func fullPool() -> LiveHtmlWebViewPoolCoordinator {
        let pool = LiveHtmlWebViewPoolCoordinator(visibilityRestoreDebounce: .zero)
        for (slot, holder) in [("one", one), ("two", two)] {
            pool.acquire(slotID: slot, holder: holder)
            pool.reportVisibility(slotID: slot, holder: holder, isVisible: true)
            pool.acquire(slotID: slot, holder: holder)
        }
        pool.acquire(slotID: "coming", holder: coming)
        XCTAssertEqual(pool.activeSlotIDs, ["one", "two"])
        return pool
    }

    private func bringOnScreen(in pool: LiveHtmlWebViewPoolCoordinator) async {
        pool.reportVisibility(slotID: "coming", holder: coming, isVisible: true)
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while !pool.isActive(slotID: "coming"), ContinuousClock.now < deadline { await Task.yield() }
    }

    /// The hidden one was used last, so by its order alone the visible one would go.
    func testAVisualThatComesOnScreenTakesThePlaceOfAHiddenOne() async {
        let pool = fullPool()
        pool.reportVisibility(slotID: "two", holder: two, isVisible: false)
        await bringOnScreen(in: pool)
        XCTAssertEqual(pool.activeSlotIDs, ["one", "coming"])
    }

    func testAMemoryWarningKeepsTheVisualThatIsSeen() {
        let pool = fullPool()
        pool.reportVisibility(slotID: "two", holder: two, isVisible: false)
        XCTAssertEqual(pool.transition(to: .memoryWarning), ["two"])
        XCTAssertEqual(pool.activeSlotIDs, ["one"])
    }

    /// With more on screen than there are places, one of them has to give way, as before.
    func testAThirdVisibleVisualGetsAPlace() async {
        let pool = fullPool()
        await bringOnScreen(in: pool)
        XCTAssertTrue(pool.isActive(slotID: "coming"))
        XCTAssertEqual(pool.activeSlotIDs.count, 2)
    }

    // MARK: A cold start with two hubs

    nonisolated private static let fast = "env-fast", slow = "env-slow", peer = "node-behind-slow", other = "node-behind-fast"

    private func record(_ id: String) -> PersistedPairedMachineRecord {
        PersistedPairedMachineRecord(
            environmentID: id, nodeID: id, displayName: id, remoteNoisePubB64: Data(repeating: 0x30, count: 32).base64EncodedString(),
            relays: ["https://relay.example.test"], direct: [], hostAddress: "", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
        )
    }

    /// The app as the last launch left it: two hubs, a computer behind each, and a thread on the slow hub's computer open.
    private func coldStart(overrides: MachineDeviceOverridesSource = .shared) async throws -> (bridge: FakeNativeClientBridge, client: LiveGoatCoreClient, workspace: WorkspaceViewModel) {
        let bridge = FakeNativeClientBridge()
        bridge.openSocketHandler = { environmentID, request, _ in
            NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: environmentID, socketID: request.socketID, state: "connected", detail: nil)], hasMore: false
            )
        }
        let machines = NativePairedMachineStore(backend: InMemoryKeychainForRealHub(), overridesSource: overrides)
        machines.savePairedMachines([record(Self.fast), record(Self.slow)])
        let shell = NativeHotShellSnapshotStore.inMemory()
        shell.writeSync(NativeHotShellSnapshot(
            schemaVersion: NativeHotShellSnapshot.schemaVersion, savedAtMs: 1, activeMachineID: Self.fast,
            machines: [Self.fast, Self.slow, Self.peer, Self.other].map {
                NativeHotShellMachineSummary(id: $0, name: $0, routeKind: ConnectionRouteKind.penRelay.rawValue, hostAddress: nil, waiting: 0, running: 0)
            },
            cards: [NativeHotShellCardSummary(
                id: "\(Self.peer)::thr-1", environmentID: Self.peer, threadID: "thr-1", projectID: "p", projectName: "p", machineName: Self.peer,
                title: "Open", status: "ready", isPinned: false, isOwnedAgent: false, unreadCount: 0, updatedAtMs: 1
            )],
            bots: [], inboxCounts: NativeHotShellInboxCounts(needsYou: 0, unread: 0)
        ))
        let client = LiveGoatCoreClient(
            bridge: bridge, identity: .preview, machineStore: machines,
            reconnectBaseDelaySeconds: 60, reconnectMaxDelaySeconds: 60, enableNetworkMonitor: false, hotShellStore: shell
        )
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        XCTAssertTrue(workspace.machines.contains { $0.id == Self.peer }, "the saved list is on screen")
        workspace.navigator.openFromOutside(.detail(.thread(.existing(GoatThreadRef(environmentId: Self.peer, threadId: "thr-1")))))
        await workspace.refresh()
        await client.waitForDrainIdle()
        return (bridge, client, workspace)
    }

    /// The list of a hub, as it arrives.
    private func list(
        _ peers: [String], from hub: String, seq: Int = 1, _ app: (bridge: FakeNativeClientBridge, client: LiveGoatCoreClient, workspace: WorkspaceViewModel)
    ) async {
        let socket = app.client.lock.withLock { () -> String in
            let socket = app.client.socketIDByEnv[hub] ?? "sock-\(hub)"
            app.client.socketIDByEnv[hub] = socket
            app.client.connectionStatusByEnv[hub] = .online
            return socket
        }
        app.bridge.emitInboundFrame(environmentID: hub, socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "fleet_summary", "seq": seq, "homeNodeId": hub,
            "machines": peers.map { ["machine": ["nodeId": $0, "name": $0], "state": "online", "enabled": true, "hidden": false] as [String: Any] },
        ]))
        await app.client.waitForDrainIdle()
        await app.workspace.refresh()
    }

    func testTheFasterHubDoesNotCloseAThreadOnlyTheSlowerOneKnows() async throws {
        let app = try await coldStart()
        let screen = app.workspace.detailViewModel(for: "thr-1", machineID: Self.peer)
        await list([Self.other], from: Self.fast, app)
        XCTAssertFalse(app.workspace.machines.contains { $0.id == Self.peer }, "the fast hub does not know it")
        XCTAssertEqual(app.workspace.selectedThreadID, "thr-1", "but the slow one has not answered")
        XCTAssertTrue(app.workspace.detailViewModel(for: "thr-1", machineID: Self.peer) === screen, "the open screen keeps its state")
        // The shorter list has been saved by now, and must not count as the one of the last launch.
        await list([Self.other], from: Self.fast, seq: 2, app)
        XCTAssertEqual(app.workspace.selectedThreadID, "thr-1")
        await list([Self.peer], from: Self.slow, app)
        XCTAssertTrue(app.workspace.machines.contains { $0.id == Self.peer })
        XCTAssertEqual(app.workspace.selectedThreadID, "thr-1")
        // Once listed, a computer that leaves is gone.
        await list([], from: Self.slow, seq: 2, app)
        XCTAssertNil(app.workspace.selectedThreadID)
    }

    func testAComputerNoHubListsClosesItsThreadOnceAllHaveAnswered() async throws {
        let app = try await coldStart()
        await list([Self.other], from: Self.fast, app)
        XCTAssertEqual(app.workspace.selectedThreadID, "thr-1")
        await list([], from: Self.slow, app)
        XCTAssertNil(app.workspace.selectedThreadID, "it was removed while the app was closed")
    }

    /// The slow hub never answers. A computer the fast one listed and removed is gone all the same.
    func testAComputerThatWasListedAndRemovedDoesNotWaitForTheOtherHub() async throws {
        let app = try await coldStart()
        await list([Self.other, Self.peer], from: Self.fast, app)
        XCTAssertEqual(app.workspace.selectedThreadID, "thr-1")
        await list([Self.other], from: Self.fast, seq: 2, app)
        XCTAssertNil(app.workspace.selectedThreadID)
    }

    /// Without the slow hub nobody is left who could list its computer.
    func testRemovingTheSilentHubClosesTheThreadBehindIt() async throws {
        let app = try await coldStart()
        await list([Self.other], from: Self.fast, app)
        XCTAssertEqual(app.workspace.selectedThreadID, "thr-1")
        _ = try await app.client.removeMachine(id: Self.slow)
        await app.workspace.refresh()
        XCTAssertNil(app.workspace.selectedThreadID)
    }

    /// The slow hub refuses this phone, so it will never list anything.
    func testAHubThatRefusesThePhoneIsNotWaitedFor() async throws {
        let app = try await coldStart()
        await list([Self.other], from: Self.fast, app)
        XCTAssertEqual(app.workspace.selectedThreadID, "thr-1")
        app.client.lock.withLock {
            app.client.revokedEnvIDs.insert(Self.slow)
            app.client.workspaceStateGeneration &+= 1
        }
        await app.workspace.refresh()
        XCTAssertNil(app.workspace.selectedThreadID)
    }

    /// The person turns the slow hub off while no connection to it is open.
    func testAHubThatIsTurnedOffIsNotWaitedFor() async throws {
        let suite = "build30-\(UUID().uuidString)", defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let overrides = MachineDeviceOverridesSource(defaults: defaults, notificationCenter: NotificationCenter())
        let app = try await coldStart(overrides: overrides)
        await list([Self.other], from: Self.fast, app)
        XCTAssertEqual(app.workspace.selectedThreadID, "thr-1")
        XCTAssertNil(app.client.lock.withLock { app.client.socketIDByEnv[Self.slow] })
        defaults.set([Self.slow], forKey: overrides.disabledKey)
        app.client.applyMachineDeviceOverrides()
        await app.workspace.refresh()
        XCTAssertNil(app.workspace.selectedThreadID)
    }

    /// The slow hub's list arrives while a snapshot is put together, after the computers were read.
    func testAListThatArrivesDuringASnapshotLosesNoComputer() async throws {
        let app = try await coldStart(), client = app.client
        await list([Self.other], from: Self.fast, app)
        client.lock.withLock {
            client.cachedOfflineShellSummary = nil
            client.connectionStatusByEnv[Self.slow] = .offline
        }
        let arrived = Build24Box(false)
        app.bridge.onShellSummary = {
            arrived.value = true
            client.frames.catalog.updateFleetSummary(from: [
                "seq": 1, "homeNodeId": Self.slow, "machines": [["machine": ["nodeId": Self.peer, "name": Self.peer], "state": "online", "enabled": true]],
            ], transportEnvironmentID: Self.slow)
        }
        let snapshot = client.buildWorkspaceSnapshot()
        XCTAssertTrue(arrived.value)
        XCTAssertFalse(snapshot.machines.contains { $0.id == Self.peer }, "it was read before")
        XCTAssertEqual(snapshot.awaitedMachineIDs, [Self.peer])
        XCTAssertTrue(client.buildWorkspaceSnapshot().machines.contains { $0.id == Self.peer }, "the next one lists it")
    }

    // MARK: The settled part of a bot chat

    /// It is not laid out again for each piece of a reply, but it is when a day begins or a proposal runs out.
    func testTheSettledRowsFollowTheClock() {
        let evening = Date(timeIntervalSince1970: 1_798_153_200)
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        let proposal = GoatBotProposal(proposalID: "p", name: "Ops", purpose: "", reason: "", expiresAt: evening.addingTimeInterval(60))
        let items: [GoatBotChatListItem] = [
            .row(GoatBotChatRow(id: "p", kind: .proposal(proposal), text: "", createdAt: evening), .single),
            .row(GoatBotChatRow(id: "r", kind: .bot, text: "Hi", createdAt: evening), .single),
        ]
        func moment(_ seconds: TimeInterval) -> GoatBotFeedMoment {
            GoatBotFeedMoment(items[...], now: evening.addingTimeInterval(seconds), calendar: calendar)
        }
        XCTAssertEqual(moment(0), moment(30))
        XCTAssertEqual(moment(30).expiredProposalIDs, [])
        XCTAssertEqual(moment(90).expiredProposalIDs, ["p"])
        XCTAssertEqual(moment(90), moment(120))
        XCTAssertNotEqual(moment(90), moment(86_400), "the next day")
        XCTAssertEqual(moment(90).part(for: items[0]).expiredProposalIDs, ["p"])
        XCTAssertEqual(moment(90).part(for: items[1]), moment(0).part(for: items[1]), "another row does not change with it")
    }

    // MARK: The record of a bot

    /// The values of `bot_records_go_out_as_the_host_reads_them` in `crates/goat2-client-ffi/tests/cross_thread_ffi.rs`, and
    /// the edges of `bot_recipient_context_record`.
    func testTheRecordOfABotIsTheOneOfTheSharedCore() {
        func sent(_ id: String, _ name: String) -> [ComposerContextWireRecord] {
            ComposerContextWireSerializer.prepareForSend(text: "Hi", botTarget: GoatBotComposerTarget(botID: id, name: name)).typedRecords
        }
        XCTAssertEqual(sent("env::main", "GOAT"), [.bot(mentionID: "bot-target", botID: "main", name: "GOAT")])
        XCTAssertEqual(sent(" ops ", "  Ops "), [.bot(mentionID: "bot-target", botID: "ops", name: "Ops")])
        XCTAssertEqual(sent("env::ops", " "), [.bot(mentionID: "bot-target", botID: "ops", name: "ops")], "a bot without a name goes by its ID")
        XCTAssertEqual(sent("env::", "Nobody"), [], "no ID, no record")
        XCTAssertEqual(sent("env::ops", String(repeating: "가", count: 300)).first.map { "\($0)".filter { $0 == "가" }.count }, 200)
    }

    // MARK: The name of the app

    func testAboutNamesTheAppGOAT2() {
        for language in ["en", "ko"] {
            let locale = Locale(identifier: language)
            XCTAssertTrue(SettingsRouteName.settingsAbout.localizedTitle(locale: locale).contains("GOAT2"), language)
            XCTAssertTrue(GoatRouteName.settingsAbout.localizedTitle(locale: locale)?.contains("GOAT2") == true, language)
        }
    }
}

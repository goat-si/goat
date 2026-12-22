import Foundation
import Security
import XCTest
@testable import GoatMobileiOSCore

/// Build 23 lane L9: states that used to last until the app was killed (audit G5: SL-01, SL-04, SL-05, SL-06), and two
/// requests that were sent to hosts that cannot answer them (reset credits, and notes of a peer behind a hub).
@MainActor
final class Build23StuckLatchesTests: XCTestCase {
    private nonisolated static let env = "env-studio"
    private nonisolated static let path = "standup.md"

    // MARK: - Fakes

    /// A Keychain whose reads can fail for a while, as they do before the first unlock or while securityd restarts.
    private final class FlakyKeychain: KeychainStorageBackend, @unchecked Sendable {
        private let inner = InMemoryKeychainBackend()
        private let lock = NSLock()
        private var failure: KeychainLookupOutcome?
        private var writes = 0

        var readFailure: KeychainLookupOutcome? {
            get { lock.withLock { failure } }
            set { lock.withLock { failure = newValue } }
        }
        var writeCount: Int { lock.withLock { writes } }

        func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome { readFailure ?? inner.copyMatching(query) }
        func upsert(_ item: NativeKeychainWriteItem) -> OSStatus {
            lock.withLock { writes += 1 }
            return inner.upsert(item)
        }
        func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus { inner.delete(query) }
    }

    private final class NoOpTaskRunner: SuspensionBackgroundTaskRunner {
        func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { 1 }
        func end(_ taskID: Int) {}
    }

    /// Fails the first opens, then hands out a working bridge.
    private final class FlakyBridgeFactory: @unchecked Sendable {
        private let lock = NSLock()
        private var failuresLeft: Int
        private var calls = 0
        let bridge = FakeNativeClientBridge()

        init(failures: Int) { failuresLeft = failures }
        var openCount: Int { lock.withLock { calls } }

        func open() throws -> any NativeClientBridgeProtocol {
            try lock.withLock {
                calls += 1
                guard failuresLeft > 0 else { return bridge }
                failuresLeft -= 1
                throw GoatCoreError.rpcFailure(message: "database is locked")
            }
        }
    }

    /// Lets a test act while a request is on its way.
    private final class Gate {
        private var entered = false, opened = false
        private var enteredWaiter: CheckedContinuation<Void, Never>?, openWaiter: CheckedContinuation<Void, Never>?

        func enterAndWait() async {
            entered = true
            enteredWaiter?.resume()
            enteredWaiter = nil
            if !opened { await withCheckedContinuation { openWaiter = $0 } }
        }
        func waitUntilEntered() async {
            if !entered { await withCheckedContinuation { enteredWaiter = $0 } }
        }
        func open() {
            opened = true
            openWaiter?.resume()
            openWaiter = nil
        }
    }

    private final class FakeHub: GoatCoreClientForwarding, @unchecked Sendable {
        struct State {
            var writes: [String] = []
            var isRevoked = false
            var revokesDuringWrite = false
            var writeGate: Gate?
        }

        private let base = PreviewGoatCoreClient()
        private let lock = NSLock()
        private var state = State()

        func update(_ change: (inout State) -> Void) { lock.withLock { change(&state) } }
        var writes: [String] { lock.withLock { state.writes } }

        func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
        var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
        func canEditNotes(environmentID: String) -> Bool { true }
        func notesAccessState(environmentID: String) -> NotesHubAccessState { .editable }
        func isNotesEnvironmentRevoked(environmentID: String) throws -> Bool { lock.withLock { state.isRevoked } }

        func writeNote(
            environmentID: String, path: String, body: String, status: GoatNoteStatus, baseRevision: String?
        ) async throws -> GoatNoteWriteOutcome {
            let gate = lock.withLock { () -> Gate? in
                state.writes.append(path)
                defer { state.writeGate = nil }
                return state.writeGate
            }
            await gate?.enterAndWait()
            return try lock.withLock {
                if state.revokesDuringWrite {
                    state.isRevoked = true
                    throw GoatCoreError.authExpired(environmentID: environmentID)
                }
                return .saved(GoatNoteDocument(
                    environmentID: environmentID, path: path, title: path, body: body, status: status, revision: "hub-\(state.writes.count)"
                ))
            }
        }
    }

    // MARK: - Helpers

    private func record(_ id: String) -> PersistedPairedMachineRecord {
        PersistedPairedMachineRecord(
            environmentID: id, nodeID: "node-\(id)", displayName: id, remoteNoisePubB64: "bm9pc2VwdWI=",
            relays: ["https://relay.example"], direct: [], hostAddress: "\(id).local", routeKindRaw: "penRelay"
        )
    }

    private func machineStore(_ keychain: any KeychainStorageBackend) -> NativePairedMachineStore {
        NativePairedMachineStore(backend: keychain, accessGroup: "test.b23.latches")
    }

    private func keychain(saved ids: [String], active: String? = nil) -> FlakyKeychain {
        let keychain = FlakyKeychain()
        let seed = machineStore(keychain)
        seed.savePairedMachines(ids.map(record))
        if let active { seed.saveActiveMachineID(active) }
        return keychain
    }

    private func liveClient(_ keychain: FlakyKeychain, bridge: FakeNativeClientBridge = FakeNativeClientBridge()) -> LiveGoatCoreClient {
        LiveGoatCoreClient(bridge: bridge, machineStore: machineStore(keychain), enableNetworkMonitor: false)
    }

    private func machineIDs(_ client: LiveGoatCoreClient) -> [String] { client.lock.withLock { client.machineOrder } }

    private func outboxClient(connected: Bool, capabilities: [String] = []) -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let client = liveClient(keychain(saved: [Self.env]), bridge: bridge)
        bridge.rpcResponder = { method, _ in
            switch method {
            case "send_input": (true, #"{"inputId":"in-1"}"#, nil)
            case "start_thread": (true, #"{"threadId":"thr-started"}"#, nil)
            default: (true, "{}", nil)
            }
        }
        if connected {
            client.lock.withLock {
                client.socketIDByEnv[Self.env] = "sock-1"
                client.connectionStatusByEnv[Self.env] = .online
                // The reconnect drain counts as done, so only the call under test can send an entry.
                client.lastDrainedSocketIDByEnv[Self.env] = "sock-1"
            }
            bridge.emitInboundFrame(
                environmentID: Self.env, socketID: "sock-1",
                rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                    "type": "phone_hello", "environmentId": Self.env, "label": "Studio", "trustLevel": "owner",
                    "scopes": ["orchestration:read", "orchestration:operate"], "hello": ["capabilities": capabilities],
                ])
            )
        }
        return (client, bridge)
    }

    private func sent(_ method: String, _ bridge: FakeNativeClientBridge) -> Int {
        bridge.recordedRPCs.filter { $0.method == method }.count
    }

    /// A draft whose request died without telling the store, so its mark is still set.
    private func leaveInFlight(_ outbox: GoatNotesOutboxStore, path: String = Build23StuckLatchesTests.path) throws {
        _ = try outbox.enqueue(environmentID: Self.env, path: path, body: "Draft", status: .doing, baseRevision: "rev-1")
        _ = try outbox.markInFlight(environmentID: Self.env, path: path)
    }

    // MARK: - SL-04: a failed Keychain read is not "no computers"

    func testSL04_ForegroundRestoresComputersAfterAFailedKeychainRead() async {
        let keychain = keychain(saved: ["env-a", "env-b"], active: "env-b")
        keychain.readFailure = .osError(errSecNotAvailable)
        let client = liveClient(keychain)
        XCTAssertEqual(machineIDs(client), [])

        keychain.readFailure = nil
        client.suspensionParticipant.willEnterForeground()

        _ = await waitUntilPolled("saved computers return on foreground") { machineIDs(client) == ["env-a", "env-b"] }
        XCTAssertEqual(client.lock.withLock { client.activeMachineID }, "env-b")
    }

    func testSL04_RefreshRestoresComputersAfterALockedKeychain() async throws {
        let keychain = keychain(saved: ["env-a"])
        keychain.readFailure = .interactionNotAllowed
        let client = liveClient(keychain)
        XCTAssertEqual(machineIDs(client), [])

        keychain.readFailure = nil
        let snapshot = try await client.loadWorkspaceSnapshot()

        XCTAssertEqual(machineIDs(client), ["env-a"])
        XCTAssertTrue(snapshot.machines.contains { $0.id == "env-a" }, "The same refresh already shows the computer")
    }

    func testSL04_AComputerPairedMeanwhileJoinsTheSavedOnes() async throws {
        let keychain = keychain(saved: ["env-a", "env-b"], active: "env-a")
        keychain.readFailure = .osError(errSecNotAvailable)
        let client = liveClient(keychain)
        client.lock.withLock {
            client.pairedMachines["env-new"] = record("env-new")
            client.machineOrder = ["env-new"]
            client.activeMachineID = "env-new"
        }

        keychain.readFailure = nil
        _ = try await client.loadWorkspaceSnapshot()

        XCTAssertEqual(machineIDs(client), ["env-a", "env-b", "env-new"])
        XCTAssertEqual(client.lock.withLock { client.activeMachineID }, "env-new")
        XCTAssertEqual(machineStore(keychain).loadPairedMachines().map(\.environmentID), ["env-a", "env-b", "env-new"])
    }

    func testSL04_TheListIsUnknownUntilOneReadWorks() async throws {
        let keychain = keychain(saved: ["env-a"])
        let writesBefore = keychain.writeCount
        for failure in [KeychainLookupOutcome.interactionNotAllowed, .osError(errSecNotAvailable)] {
            keychain.readFailure = failure
            let client = liveClient(keychain)
            XCTAssertTrue(client.hasPendingHydrationRetry)
            XCTAssertFalse(client.canPersistMachineCatalog)
            XCTAssertFalse(client.retryMachineHydrationIfNeeded(), "Still failing")
            XCTAssertTrue(client.hasPendingHydrationRetry)
            XCTAssertEqual(keychain.writeCount, writesBefore, "A failed read never writes")

            keychain.readFailure = nil
            XCTAssertTrue(client.retryMachineHydrationIfNeeded())
            XCTAssertFalse(client.hasPendingHydrationRetry)
            XCTAssertTrue(client.canPersistMachineCatalog)
            XCTAssertFalse(client.retryMachineHydrationIfNeeded(), "Read once is enough")
        }
        let fresh = liveClient(FlakyKeychain())
        XCTAssertTrue(fresh.canPersistMachineCatalog, "No saved computers is an answer, so the first pairing can be saved")
    }

    // MARK: - SL-05: a failed launch can be retried

    func testSL05_AFailedDatabaseOpenIsRetriedInsteadOfKeepingADeadClient() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("b23-latches-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let factory = FlakyBridgeFactory(failures: 1)
        let bootstrap = GoatAppBootstrap(
            identity: .preview, protectedDataGate: ProtectedDataGate(provider: MutableProtectedDataProvider(initial: true)),
            taskRunner: NoOpTaskRunner(), keychainBackend: InMemoryKeychainForRealHub(),
            cacheDirectoryOverride: directory, bridgeFactory: { _, _, _ in try factory.open() }
        )
        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)

        XCTAssertTrue(bootstrap.resolveLiveClientPostCutover() is UnconfiguredGoatCoreClient)
        XCTAssertNil(bootstrap.existingLiveClientIfInitialized(), "A failed open must not be kept")
        XCTAssertTrue(bootstrap.lastCoreStartupStatus.contains("UnconfiguredGoatCoreClient"))

        let live = try XCTUnwrap(bootstrap.resolveLiveClientPostCutover() as? LiveGoatCoreClient)
        XCTAssertTrue(bootstrap.lastCoreStartupStatus.contains("LiveGoatCoreClient"))
        XCTAssertTrue(bootstrap.resolveLiveClientPostCutover() as? LiveGoatCoreClient === live)
        XCTAssertEqual(factory.openCount, 2, "A working client is opened once")
    }

    // MARK: - SL-06: a note never stays "still syncing"

    func testSL06_DrainSendsADraftWhoseRequestNeverSettled() async throws {
        let hub = FakeHub(), outbox = GoatNotesOutboxStore()
        try leaveInFlight(outbox)
        await NotesOutboxWorker(client: hub, outbox: outbox, coordinator: NotesDeliveryCoordinator()).flush(environmentID: Self.env)
        XCTAssertEqual(hub.writes, [Self.path])
        XCTAssertNil(outbox.entry(environmentID: Self.env, path: Self.path))
    }

    func testSL06_RevocationDuringADrainReleasesTheDraft() async throws {
        let hub = FakeHub(), outbox = GoatNotesOutboxStore()
        _ = try outbox.enqueue(environmentID: Self.env, path: Self.path, body: "Draft", status: .doing, baseRevision: "rev-1")
        hub.update { $0.revokesDuringWrite = true }
        await NotesOutboxWorker(client: hub, outbox: outbox, coordinator: NotesDeliveryCoordinator()).flush(environmentID: Self.env)
        let row = try XCTUnwrap(outbox.entry(environmentID: Self.env, path: Self.path))
        XCTAssertFalse(row.inFlight)
        XCTAssertEqual(row.body, "Draft")
    }

    func testSL06_RevocationDuringASaveReleasesTheDraft() async throws {
        let hub = FakeHub(), outbox = GoatNotesOutboxStore()
        let note = NoteDetailViewModel(
            environmentID: Self.env, path: Self.path, client: hub, outbox: outbox, coordinator: NotesDeliveryCoordinator(), startEditing: true
        )
        note.body = "Typed"
        hub.update { $0.revokesDuringWrite = true }
        let saved = await note.save()
        XCTAssertFalse(saved)
        let row = try XCTUnwrap(outbox.entry(environmentID: Self.env, path: Self.path))
        XCTAssertFalse(row.inFlight)
        XCTAssertEqual(row.body, "Typed")
    }

    func testSL06_SaveGoesThroughWhenAnOldMarkWasLeftBehind() async throws {
        let hub = FakeHub(), outbox = GoatNotesOutboxStore()
        try leaveInFlight(outbox)
        let note = NoteDetailViewModel(
            environmentID: Self.env, path: Self.path, client: hub, outbox: outbox, coordinator: NotesDeliveryCoordinator(), startEditing: true
        )
        note.body = "Draft, continued"
        let saved = await note.save()
        XCTAssertTrue(saved, note.errorMessage ?? "")
        XCTAssertEqual(hub.writes, [Self.path])
        XCTAssertNil(outbox.entry(environmentID: Self.env, path: Self.path))
    }

    func testSL06_DiscardWorksOnTheSecondTryWhenAnOldMarkWasLeftBehind() throws {
        let hub = FakeHub(), outbox = GoatNotesOutboxStore()
        try leaveInFlight(outbox)
        let note = NoteDetailViewModel(
            environmentID: Self.env, path: Self.path, client: hub, outbox: outbox, coordinator: NotesDeliveryCoordinator()
        )
        XCTAssertFalse(note.discardEdits(), "The draft changed state, so the person is asked again")
        XCTAssertTrue(note.discardEdits())
        XCTAssertNil(outbox.entry(environmentID: Self.env, path: Self.path))
    }

    func testSL06_RevocationWhileKeepingMineReleasesTheDraft() async throws {
        let hub = FakeHub(), outbox = GoatNotesOutboxStore()
        _ = try outbox.enqueue(environmentID: Self.env, path: Self.path, body: "Mine", status: .doing, baseRevision: "rev-1")
        let theirs = GoatNoteDocument(environmentID: Self.env, path: Self.path, title: "Standup", body: "Theirs", status: .doing, revision: "rev-2")
        let conflicted = try outbox.markConflict(environmentID: Self.env, path: Self.path, remote: theirs)
        hub.update { $0.revokesDuringWrite = true }
        _ = await NoteConflictView.performResolveMine(
            environmentID: Self.env, path: Self.path, entry: conflicted, current: theirs, client: hub, outbox: outbox
        )
        let row = try XCTUnwrap(outbox.entry(environmentID: Self.env, path: Self.path))
        XCTAssertFalse(row.inFlight)
        XCTAssertEqual(row.body, "Mine")
    }

    func testSL06_ADrainLeavesASaveThatIsStillRunningAlone() async throws {
        let hub = FakeHub(), outbox = GoatNotesOutboxStore(), coordinator = NotesDeliveryCoordinator()
        let gate = Gate()
        hub.update { $0.writeGate = gate }
        let note = NoteDetailViewModel(
            environmentID: Self.env, path: Self.path, client: hub, outbox: outbox, coordinator: coordinator, startEditing: true
        )
        note.body = "Typed"
        let save = Task { await note.save() }
        await gate.waitUntilEntered()
        try leaveInFlight(outbox, path: "other.md")

        await NotesOutboxWorker(client: hub, outbox: outbox, coordinator: coordinator).flush(environmentID: Self.env)
        XCTAssertEqual(hub.writes, [Self.path, "other.md"], "Only the abandoned draft is sent again")
        XCTAssertEqual(outbox.entry(environmentID: Self.env, path: Self.path)?.inFlight, true)

        gate.open()
        let saved = await save.value
        XCTAssertTrue(saved)
        XCTAssertNil(outbox.entry(environmentID: Self.env, path: Self.path), "The running save still settles its own draft")
    }

    func testSL06_KeepMineHoldsTheNoteSoADrainLeavesItAlone() async throws {
        let hub = FakeHub(), outbox = GoatNotesOutboxStore(), coordinator = NotesDeliveryCoordinator()
        _ = try outbox.enqueue(environmentID: Self.env, path: Self.path, body: "Mine", status: .doing, baseRevision: "rev-1")
        let theirs = GoatNoteDocument(environmentID: Self.env, path: Self.path, title: "Standup", body: "Theirs", status: .doing, revision: "rev-2")
        let conflicted = try outbox.markConflict(environmentID: Self.env, path: Self.path, remote: theirs)
        let gate = Gate()
        hub.update { $0.writeGate = gate }
        let resolve = Task {
            await NoteConflictView.performResolveMine(
                environmentID: Self.env, path: Self.path, entry: conflicted, current: theirs,
                client: hub, outbox: outbox, coordinator: coordinator
            )
        }
        await gate.waitUntilEntered()
        await NotesOutboxWorker(client: hub, outbox: outbox, coordinator: coordinator).flush(environmentID: Self.env)
        XCTAssertEqual(hub.writes, [Self.path], "The note is sent once")

        gate.open()
        let outcome = await resolve.value
        XCTAssertEqual(outcome, .resolved)
        XCTAssertNil(outbox.entry(environmentID: Self.env, path: Self.path))
        XCTAssertFalse(coordinator.isDelivering(NoteDeliveryKey(environmentID: Self.env, path: Self.path)))
    }

    func testSL06_ALateFailureLeavesANewerSendAlone() throws {
        let outbox = GoatNotesOutboxStore()
        try leaveInFlight(outbox)
        let sent = try XCTUnwrap(outbox.entry(environmentID: Self.env, path: Self.path))
        let kept = try outbox.releaseInFlight(environmentID: Self.env, path: Self.path, sentUpdatedAtMs: sent.localUpdatedAtMs + 1)
        XCTAssertEqual(kept?.inFlight, true)
        let released = try outbox.releaseInFlight(environmentID: Self.env, path: Self.path, sentUpdatedAtMs: sent.localUpdatedAtMs)
        XCTAssertEqual(released?.inFlight, false)
        XCTAssertEqual(released?.localUpdatedAtMs, sent.localUpdatedAtMs, "Releasing is not an edit")
    }

    /// Replaces the old rule that a save gives up while the conflict screen sends: the save now waits for its turn.
    func testSL06_ASaveWaitsForTheConflictScreenAndContinuesOnItsRevision() async throws {
        let hub = FakeHub(), outbox = GoatNotesOutboxStore(), coordinator = NotesDeliveryCoordinator()
        let key = NoteDeliveryKey(environmentID: Self.env, path: Self.path)
        _ = try outbox.enqueue(environmentID: Self.env, path: Self.path, body: "Phone text", status: .doing, baseRevision: "rev-1")
        XCTAssertTrue(coordinator.tryAcquire(key))
        let sent = try outbox.markInFlight(environmentID: Self.env, path: Self.path)
        let note = NoteDetailViewModel(
            environmentID: Self.env, path: Self.path, client: hub, outbox: outbox, coordinator: coordinator, startEditing: true
        )
        note.body = "Phone text plus typing"
        let save = Task { await note.save() }
        _ = await waitUntilPolled("the typing is stored before the save waits") {
            outbox.entry(environmentID: Self.env, path: Self.path)?.body == "Phone text plus typing"
        }
        XCTAssertTrue(hub.writes.isEmpty, "Not sent again while the conflict screen is sending")

        let remaining = try outbox.settleDelivery(of: sent, savedRevision: "hub-9")
        XCTAssertEqual(remaining?.body, "Phone text plus typing")
        XCTAssertEqual(remaining?.baseRevision, "hub-9")
        coordinator.release(key)
        let saved = await save.value
        XCTAssertTrue(saved)
        XCTAssertEqual(hub.writes, [Self.path])
        XCTAssertNil(outbox.entry(environmentID: Self.env, path: Self.path))
    }

    func testSL06_ReleasingAHostLeavesOtherHostsAlone() throws {
        let outbox = GoatNotesOutboxStore()
        try leaveInFlight(outbox)
        try leaveInFlight(outbox, path: "b.md")
        _ = try outbox.enqueue(environmentID: "env-other", path: Self.path, body: "Other", status: .doing, baseRevision: "rev-1")
        _ = try outbox.markInFlight(environmentID: "env-other", path: Self.path)
        XCTAssertEqual(try outbox.releaseHostInFlight(environmentID: Self.env), 2)
        XCTAssertEqual(try outbox.list(environmentID: Self.env).map(\.inFlight), [false, false])
        XCTAssertEqual(outbox.entry(environmentID: "env-other", path: Self.path)?.inFlight, true)
    }

    // MARK: - SL-01: a message queued while online is sent now

    #if canImport(GoatClientCore)
    /// The same rules in the store the app ships (`NotesStoreHandle.clearInFlight` and `clearHostInFlight`).
    func testSL06_TheRustStoreClearsTheMarks() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("b23-notes-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let native = try UniFFINativeClientBridge(
            conversationsDBPath: directory.appendingPathComponent("conversations.sqlite").path,
            shellStorePath: directory.appendingPathComponent("shell.sqlite").path
        )
        let outbox = GoatNotesOutboxStore(backend: try XCTUnwrap(native.notesOutboxBackend))
        try leaveInFlight(outbox)
        let sent = try XCTUnwrap(outbox.entry(environmentID: Self.env, path: Self.path))
        XCTAssertTrue(sent.inFlight)
        let kept = try outbox.releaseInFlight(environmentID: Self.env, path: Self.path, sentUpdatedAtMs: sent.localUpdatedAtMs + 1)
        XCTAssertEqual(kept?.inFlight, true, "A late failure leaves a newer send alone")
        let released = try outbox.releaseInFlight(environmentID: Self.env, path: Self.path, sentUpdatedAtMs: sent.localUpdatedAtMs)
        XCTAssertEqual(released?.inFlight, false)
        XCTAssertEqual(released?.body, "Draft")
        XCTAssertEqual(released?.baseRevision, "rev-1")

        _ = try outbox.markInFlight(environmentID: Self.env, path: Self.path)
        try leaveInFlight(outbox, path: "b.md")
        XCTAssertEqual(try outbox.releaseHostInFlight(environmentID: Self.env), 2)

        _ = try outbox.markInFlight(environmentID: Self.env, path: Self.path)
        let hub = FakeHub()
        await NotesOutboxWorker(client: hub, outbox: outbox, coordinator: NotesDeliveryCoordinator()).flush(environmentID: Self.env)
        XCTAssertEqual(Set(hub.writes), [Self.path, "b.md"])
        XCTAssertEqual(try outbox.list(environmentID: Self.env), [])
    }
    #endif

    func testSL01_AMessageQueuedOnlineIsSentWithoutAReconnect() async throws {
        let (client, bridge) = outboxClient(connected: true)
        let thread = HostScopedThreadID.format(environmentID: Self.env, threadID: "thr-1")
        let queued = try await client.queueOutboxMessage(threadID: thread, text: "From an MCP app", attachments: [])
        XCTAssertEqual(queued.status, .queued)
        _ = await waitUntilPolled("the queued message is sent") { sent("send_input", bridge) == 1 && bridge.outboxEntries.isEmpty }
    }

    func testSL01_ARetriedNewThreadIsStartedWithoutAReconnect() async throws {
        let (client, bridge) = outboxClient(connected: true)
        bridge.outboxEntries = [failedNewThread]
        _ = try await client.retryOutboxMessage(entryID: failedNewThread.entryID)
        _ = await waitUntilPolled("the retried thread is started") { sent("start_thread", bridge) == 1 && bridge.outboxEntries.isEmpty }
    }

    func testSL01_NothingIsSentWhileOffline() async throws {
        let (client, bridge) = outboxClient(connected: false)
        bridge.outboxEntries = [failedNewThread]
        let thread = HostScopedThreadID.format(environmentID: Self.env, threadID: "thr-1")
        _ = try await client.queueOutboxMessage(threadID: thread, text: "Later", attachments: [])
        _ = try await client.retryOutboxMessage(entryID: failedNewThread.entryID)
        await client.drainPendingOutbox(environmentID: Self.env)
        XCTAssertTrue(bridge.recordedRPCs.isEmpty)
        XCTAssertEqual(bridge.outboxEntries.map(\.status), ["queued", "queued"])
    }

    // MARK: - Reset credits need a host that handles them

    private func creditLimits(canManage: Bool) -> [UsageLimitAccount] {
        [UsageLimitAccount(
            id: "codex", provider: .codex, name: "Codex",
            resetCredits: UsageResetCredits(availableCount: 2, expiresIn: "4d", canManage: canManage)
        )]
    }

    func testResetCreditIsRefusedLocallyWhenTheHostDoesNotAdvertiseIt() async throws {
        let (client, bridge) = outboxClient(connected: true)
        do {
            _ = try await client.consumeUsageResetCredit(environmentID: Self.env, accountID: "codex")
            XCTFail("Expected a refusal")
        } catch let error as GoatCoreError {
            XCTAssertTrue(error.localizedDescription.lowercased().contains("desktop"), error.localizedDescription)
        }
        XCTAssertTrue(bridge.recordedRPCs.isEmpty)
    }

    func testResetCreditIsSentWhenTheHostAdvertisesIt() async throws {
        let (client, bridge) = outboxClient(connected: true, capabilities: ["provider.consumeResetCredit"])
        bridge.rpcResponder = { _, _ in (true, #"{"outcome":"reset"}"#, nil) }
        let result = try await client.consumeUsageResetCredit(environmentID: Self.env, accountID: "codex")
        XCTAssertEqual(result.outcome, .reset)
        XCTAssertEqual(bridge.recordedRPCs.map(\.method), ["provider.consumeResetCredit"])
    }

    func testResetCreditManagementFollowsTheHostCapability() {
        func canManage(_ wire: Bool, connected: Bool = true, supported: Bool) -> Bool? {
            LiveGoatCoreClient.hydrateResetCreditContext(
                creditLimits(canManage: wire), environmentID: Self.env, connected: connected, supportsResetCredits: supported
            ).first?.resetCredits?.canManage
        }
        XCTAssertEqual(canManage(false, supported: true), true)
        XCTAssertEqual(canManage(false, supported: false), false)
        XCTAssertEqual(canManage(true, supported: false), false, "The limits payload cannot turn it on")
        XCTAssertEqual(canManage(true, connected: false, supported: true), false)
        let unchangedCallers = LiveGoatCoreClient.hydrateResetCreditContext(creditLimits(canManage: true), environmentID: Self.env, connected: true)
        XCTAssertEqual(unchangedCallers.first?.resetCredits?.canManage, false, "Callers that do not ask the host stay closed")
        XCTAssertEqual(unchangedCallers.first?.resetCredits?.availableCount, 2)
    }

    // MARK: - Notes of a peer need a hub that relays them

    private func peerNotesClient(capabilities: [String]) -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let (client, bridge) = outboxClient(connected: true, capabilities: capabilities)
        bridge.emitInboundFrame(environmentID: Self.env, socketID: "sock-1", rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "fleet",
            "snapshot": ["localNodeId": "node-\(Self.env)", "machines": [
                ["penNodeId": "node-peer", "status": [
                    "machine": ["nodeId": "node-peer", "name": "Mac mini"], "state": "online", "enabled": true, "link": ["connected": true],
                ]],
            ]],
        ]))
        return (client, bridge)
    }

    func testPeerNotesSendNothingWhenTheHubDoesNotRelayThem() async throws {
        let (client, bridge) = peerNotesClient(capabilities: [])
        XCTAssertNotNil(try client.resolvePanelTransport(for: "node-peer").remoteMachine, "The peer is reached through the hub")
        XCTAssertEqual(client.notesAccessState(environmentID: "node-peer"), .hostUnsupported)
        do {
            _ = try await client.loadNotesFeed(environmentID: "node-peer")
            XCTFail("Expected a refusal")
        } catch { XCTAssertTrue(error is GoatCoreError) }
        do {
            _ = try await client.readNote(environmentID: "node-peer", path: Self.path)
            XCTFail("Expected a refusal")
        } catch { XCTAssertTrue(error is GoatCoreError) }
        do {
            _ = try await client.writeNote(environmentID: "node-peer", path: Self.path, body: "x", status: .idea, baseRevision: nil)
            XCTFail("Expected a refusal")
        } catch { XCTAssertTrue(error is GoatCoreError) }
        XCTAssertTrue(bridge.recordedRPCs.isEmpty, "\(bridge.recordedRPCs.map(\.method))")
    }

    func testPeerNotesAreRelayedWhenTheHubAdvertisesThem() async throws {
        let (client, bridge) = peerNotesClient(capabilities: ["notes.remotePeer"])
        bridge.rpcResponder = { _, _ in (true, #"{"notes":[{"path":"remote.md","title":"Remote","status":"idea","revision":"r1"}],"truncated":false}"#, nil) }
        let feed = try await client.loadNotesFeed(environmentID: "node-peer")
        XCTAssertEqual(feed.notes.map(\.path), ["remote.md"])
        XCTAssertEqual(bridge.recordedRPCs.map(\.method), ["notes.list"])
        let params = LiveGoatCoreClientProjections.parseJSONObject(bridge.recordedRPCs.first?.paramsJSON)
        XCTAssertEqual((params?["machine"] as? [String: Any])?["nodeId"] as? String, "node-peer")
    }

    func testPeerNotesNeverFallBackToAFolderListingWithoutAThread() async throws {
        let (client, bridge) = peerNotesClient(capabilities: ["notes.remotePeer"])
        bridge.rpcResponder = { _, _ in (false, nil, "unknown method") }
        do {
            _ = try await client.loadNotesFeed(environmentID: "node-peer")
            XCTFail("Expected a refusal")
        } catch { XCTAssertTrue(error is GoatCoreError) }
        XCTAssertEqual(bridge.recordedRPCs.map(\.method), ["notes.list"])
    }

    private let failedNewThread = NativeOutboxEntryRecord(
        entryID: "new-thread-m", clientRequestID: "cmd-m", environmentID: Build23StuckLatchesTests.env, scopeID: "thr-pending",
        kind: .threadMessage, payloadJSON: #"{"kind":"user","projectId":"p","text":"Hello"}"#, status: "failed", lastError: "Host busy"
    )
}

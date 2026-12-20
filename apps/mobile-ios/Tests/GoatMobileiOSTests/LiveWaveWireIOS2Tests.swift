import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Focused red->green verification for Wave-Wire-iOS-2 (`LANE-RS-2`):
/// 1. `ConversationCache::{loadThreadBaseline, saveThreadBaseline}` + `threadBaselineScopeKey`
/// 2. `ComposerOutboxHandle::{listDrafts, getStickyModelSelection, setStickyModelSelection, flushDrafts}`
/// 3. `NotesStoreHandle` durable outbox/conflict resolution & environment revocation tombstones.
final class LiveWaveWireIOS2Tests: XCTestCase {
    private static let envID = "11111111-2222-3333-4444-555555555555"
    private static let penNodeID = "pennode26charbase32ident02"

    /// Forwarding test bridge conforming to `NativeClientBridgeProtocol` plus all 3 RS-2 seams,
    /// mirroring exact Rust `ConversationCache`, `ComposerOutboxHandle`, and `NotesStoreHandle` invariants.
    private final class RS2FakeBridge:
        NativeClientBridgeProtocol,
        NativeThreadBaselineCacheBridge,
        NativeComposerDraftsBridge,
        NativeNotesOutboxBridge,
        @unchecked Sendable
    {
        let inner = FakeNativeClientBridge()
        let stateLock = NSLock()

        // ConversationCache baseline state
        var baselinesByScope: [String: NativeThreadBaselineRecord] = [:]
        var savedBaselineScopes: [String] = []
        var loadedBaselineScopes: [String] = []
        var removedBaselineScopes: [String] = []

        // ComposerOutboxHandle v2 drafts + sticky model state
        var draftsByKey: [String: NativeComposerDraftRecord] = [:]
        var stickyModel: NativeComposerModelSelection?
        var flushDraftsCount: Int = 0

        // NotesStoreHandle durable outbox state (simulating Rust `domains_parity_ffi/notes.rs`)
        let notesStoreFake = FakeRustNotesOutboxBackend()
        var notesOutboxBackend: (any GoatNotesOutboxBackend)? { notesStoreFake }

        // MARK: NativeThreadBaselineCacheBridge

        func threadBaselineScopeKey(environmentID: String, threadID: String) -> String {
            "\(environmentID):\(threadID)"
        }

        func loadThreadBaseline(environmentID: String, threadID: String) throws -> NativeThreadBaselineRecord? {
            let scope = threadBaselineScopeKey(environmentID: environmentID, threadID: threadID)
            return stateLock.withLock {
                loadedBaselineScopes.append(scope)
                return baselinesByScope[scope]
            }
        }

        func saveThreadBaseline(
            environmentID: String,
            threadID: String,
            seq: UInt64,
            payloadJSON: String,
            essential: Bool
        ) throws {
            _ = essential
            let scope = threadBaselineScopeKey(environmentID: environmentID, threadID: threadID)
            stateLock.withLock {
                savedBaselineScopes.append(scope)
                baselinesByScope[scope] = NativeThreadBaselineRecord(
                    scopeKey: scope,
                    seq: seq,
                    payloadJSON: payloadJSON
                )
            }
        }

        func removeThreadBaseline(environmentID: String, threadID: String) throws {
            let scope = threadBaselineScopeKey(environmentID: environmentID, threadID: threadID)
            stateLock.withLock {
                removedBaselineScopes.append(scope)
                baselinesByScope.removeValue(forKey: scope)
            }
        }

        // MARK: NativeComposerDraftsBridge

        func listComposerDrafts() throws -> [NativeComposerDraftRecord] {
            stateLock.withLock {
                draftsByKey.values.sorted {
                    if $0.environmentID != $1.environmentID { return $0.environmentID < $1.environmentID }
                    return $0.scopeID < $1.scopeID
                }
            }
        }

        func getComposerDraft(environmentID: String, scopeID: String) throws -> NativeComposerDraftRecord? {
            stateLock.withLock { draftsByKey["\(environmentID)::\(scopeID)"] }
        }

        func setComposerDraftText(
            environmentID: String,
            scopeID: String,
            text: String,
            nowMs: UInt64
        ) throws -> NativeComposerDraftRecord {
            stateLock.withLock {
                let key = "\(environmentID)::\(scopeID)"
                let prev = draftsByKey[key]
                let updated = NativeComposerDraftRecord(
                    environmentID: environmentID,
                    scopeID: scopeID,
                    text: text,
                    attachmentPaths: prev?.attachmentPaths ?? [],
                    updatedAtMs: nowMs,
                    attachments: prev?.attachments ?? [],
                    modelSelection: prev?.modelSelection,
                    replyToMessageID: prev?.replyToMessageID,
                    editingOutboxEntryID: prev?.editingOutboxEntryID,
                    editSessionID: prev?.editSessionID
                )
                draftsByKey[key] = updated
                return updated
            }
        }

        func setComposerDraftModelSelection(
            environmentID: String,
            scopeID: String,
            selection: NativeComposerModelSelection,
            nowMs: UInt64
        ) throws -> NativeComposerDraftRecord {
            stateLock.withLock {
                let key = "\(environmentID)::\(scopeID)"
                let prev = draftsByKey[key]
                let updated = NativeComposerDraftRecord(
                    environmentID: environmentID,
                    scopeID: scopeID,
                    text: prev?.text ?? "",
                    attachmentPaths: prev?.attachmentPaths ?? [],
                    updatedAtMs: nowMs,
                    attachments: prev?.attachments ?? [],
                    modelSelection: selection,
                    replyToMessageID: prev?.replyToMessageID,
                    editingOutboxEntryID: prev?.editingOutboxEntryID,
                    editSessionID: prev?.editSessionID
                )
                draftsByKey[key] = updated
                return updated
            }
        }

        func clearComposerDraft(
            environmentID: String,
            scopeID: String,
            preserveModelSelection: Bool,
            nowMs: UInt64
        ) throws -> Bool {
            stateLock.withLock {
                let key = "\(environmentID)::\(scopeID)"
                guard let prev = draftsByKey[key] else { return false }
                if preserveModelSelection, let sel = prev.modelSelection {
                    draftsByKey[key] = NativeComposerDraftRecord(
                        environmentID: environmentID,
                        scopeID: scopeID,
                        text: "",
                        attachmentPaths: [],
                        updatedAtMs: nowMs,
                        attachments: [],
                        modelSelection: sel
                    )
                } else {
                    draftsByKey.removeValue(forKey: key)
                }
                return true
            }
        }

        func getStickyModelSelection() throws -> NativeComposerModelSelection? {
            stateLock.withLock { stickyModel }
        }

        func setStickyModelSelection(_ selection: NativeComposerModelSelection?) throws {
            stateLock.withLock { stickyModel = selection }
        }

        func flushComposerDrafts() throws {
            stateLock.withLock { flushDraftsCount += 1 }
        }

        // MARK: NativeClientBridgeProtocol forwarding

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws { try inner.openManagedSocket(environmentID: environmentID, request: request) }
        func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
            try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs)
        }
        func cancelRpcRequest(requestID: String) { inner.cancelRpcRequest(requestID: requestID) }
        func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
            try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
        }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64) }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] { try inner.queryShellCards(environmentID: environmentID, limit: limit) }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { try inner.listActivityItems(environmentID: environmentID) }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID) }
        func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { try inner.listOutbox(environmentID: environmentID, scopeID: scopeID) }
        func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
        func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
        func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
        func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs) }
        func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
        func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
        func trimMemory() -> NativeTrimReport { inner.trimMemory() }
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }
        func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) { inner.setSocketCloseDetailHandler(handler) }
    }

    /// Faithful in-memory model of Rust `NotesStoreHandle` outbox & tombstone semantics
    /// (`crates/goat2-client-ffi/src/domains_parity_ffi/notes.rs`) that records every operation.
    private final class FakeRustNotesOutboxBackend: GoatNotesOutboxBackend, @unchecked Sendable {
        private let lock = NSLock()
        private var entries: [String: (entry: GoatNoteOutboxEntry, flightTs: UInt64?)] = [:]
        private var tombstones: [String: GoatRevokedEnvTombstone] = [:]
        var recordedOps: [String] = []

        private static func key(_ env: String, _ path: String) -> String { "\(env)::\(path)" }

        func enqueueNoteOutbox(
            environmentID: String,
            path: String,
            title: String?,
            body: String,
            status: GoatNoteStatus?,
            tags: [String],
            baseRevision: String?,
            nowMs: UInt64
        ) throws -> GoatNoteOutboxEntry {
            try lock.withLock {
                recordedOps.append("enqueue:\(environmentID):\(path)")
                if let t = tombstones[environmentID], t.active || nowMs <= t.revokedAtMs {
                    throw GoatCoreError.rpcFailure(message: "environment `\(environmentID)` revoked")
                }
                let k = Self.key(environmentID, path)
                let prev = entries[k]
                let ts = prev.map { max(nowMs, $0.entry.localUpdatedAtMs &+ 1) } ?? nowMs
                let next = GoatNoteOutboxEntry(
                    environmentID: environmentID,
                    path: path,
                    title: title ?? prev?.entry.title,
                    body: body,
                    status: status ?? prev?.entry.status ?? .idea,
                    tags: tags,
                    baseRevision: prev?.entry.baseRevision ?? baseRevision,
                    localUpdatedAtMs: ts,
                    inFlight: prev?.entry.inFlight ?? false,
                    conflictCurrent: prev?.entry.conflictCurrent,
                    conflictRemoteJSON: prev?.entry.conflictRemoteJSON,
                    lastError: prev?.entry.lastError
                )
                entries[k] = (next, prev?.flightTs)
                return next
            }
        }

        func listNoteOutbox(environmentID: String?) throws -> [GoatNoteOutboxEntry] {
            lock.withLock {
                entries.values
                    .map(\.entry)
                    .filter { entry in environmentID.map { entry.environmentID == $0 } ?? true }
                    .sorted {
                        if $0.localUpdatedAtMs != $1.localUpdatedAtMs { return $0.localUpdatedAtMs < $1.localUpdatedAtMs }
                        return $0.path < $1.path
                    }
            }
        }

        func markNoteOutboxInFlight(environmentID: String, path: String) throws -> GoatNoteOutboxEntry {
            try lock.withLock {
                recordedOps.append("markInFlight:\(environmentID):\(path)")
                if tombstones[environmentID]?.active == true {
                    throw GoatCoreError.rpcFailure(message: "environment revoked")
                }
                let k = Self.key(environmentID, path)
                guard var row = entries[k] else {
                    throw GoatCoreError.rpcFailure(message: "missing entry")
                }
                if row.entry.isConflict || row.entry.inFlight {
                    throw GoatCoreError.rpcFailure(message: "already in-flight or conflicted")
                }
                row.entry.inFlight = true
                row.flightTs = row.entry.localUpdatedAtMs
                entries[k] = row
                return row.entry
            }
        }

        func ackNoteOutbox(
            environmentID: String,
            path: String,
            sentUpdatedAtMs: UInt64,
            newRevision: String
        ) throws -> GoatNoteOutboxEntry? {
            lock.withLock {
                recordedOps.append("ack:\(environmentID):\(path):\(newRevision)")
                let k = Self.key(environmentID, path)
                guard var row = entries[k] else { return nil }
                guard !row.entry.isConflict,
                      row.entry.inFlight,
                      row.flightTs == sentUpdatedAtMs,
                      row.entry.localUpdatedAtMs >= sentUpdatedAtMs else {
                    return row.entry
                }
                if row.entry.localUpdatedAtMs == sentUpdatedAtMs {
                    entries.removeValue(forKey: k)
                    return nil
                }
                row.entry.baseRevision = newRevision
                row.entry.inFlight = false
                row.flightTs = nil
                entries[k] = row
                return row.entry
            }
        }

        func markNoteOutboxConflict(
            environmentID: String,
            path: String,
            remoteNoteJSON: String
        ) throws -> GoatNoteOutboxEntry {
            try lock.withLock {
                recordedOps.append("markConflict:\(environmentID):\(path)")
                let k = Self.key(environmentID, path)
                guard var row = entries[k] else {
                    throw GoatCoreError.rpcFailure(message: "missing entry")
                }
                row.entry.inFlight = false
                row.entry.conflictRemoteJSON = remoteNoteJSON
                row.entry.conflictCurrent = GoatNoteDocument.decodeRemoteNoteJSON(
                    remoteNoteJSON,
                    fallbackEnvironmentID: environmentID,
                    fallbackPath: path
                )
                row.flightTs = nil
                entries[k] = row
                return row.entry
            }
        }

        func resolveNoteOutboxConflict(
            environmentID: String,
            path: String,
            keepMine: Bool,
            newBaseRevision: String?
        ) throws -> GoatNoteOutboxEntry? {
            try lock.withLock {
                recordedOps.append("resolveConflict:\(environmentID):\(path):keepMine=\(keepMine)")
                let k = Self.key(environmentID, path)
                guard var row = entries[k] else {
                    throw GoatCoreError.rpcFailure(message: "missing entry")
                }
                guard row.entry.isConflict else {
                    throw GoatCoreError.rpcFailure(message: "entry not in conflict")
                }
                if !keepMine {
                    entries.removeValue(forKey: k)
                    return nil
                }
                row.entry.baseRevision = newBaseRevision
                row.entry.conflictCurrent = nil
                row.entry.conflictRemoteJSON = nil
                row.entry.inFlight = false
                row.flightTs = nil
                entries[k] = row
                return row.entry
            }
        }

        func removeNoteOutbox(environmentID: String, path: String) throws -> Bool {
            lock.withLock {
                recordedOps.append("remove:\(environmentID):\(path)")
                return entries.removeValue(forKey: Self.key(environmentID, path)) != nil
            }
        }

        func revokeEnvironment(
            environmentID: String,
            reason: GoatRevokedEnvReason,
            nowMs: UInt64
        ) throws -> GoatRevokedEnvTombstone {
            lock.withLock {
                recordedOps.append("revokeEnv:\(environmentID):\(reason.rawValue)")
                let prev = tombstones[environmentID]
                let isActive = (reason == .ws4401 || reason == .roomRevoked) || (prev?.active ?? false)
                let tombstone = GoatRevokedEnvTombstone(
                    environmentID: environmentID,
                    reason: reason,
                    revokedAtMs: max(prev?.revokedAtMs ?? 0, nowMs),
                    active: isActive,
                    generation: (prev?.generation ?? 0) &+ 1
                )
                tombstones[environmentID] = tombstone
                entries = entries.filter { $0.value.entry.environmentID != environmentID }
                return tombstone
            }
        }

        func reinstateEnvironment(environmentID: String) throws -> GoatRevokedEnvTombstone? {
            lock.withLock {
                recordedOps.append("reinstateEnv:\(environmentID)")
                guard var t = tombstones[environmentID] else { return nil }
                t = GoatRevokedEnvTombstone(
                    environmentID: t.environmentID,
                    reason: t.reason,
                    revokedAtMs: t.revokedAtMs,
                    active: false,
                    generation: t.generation
                )
                tombstones[environmentID] = t
                return t
            }
        }

        func getRevokedEnvTombstone(environmentID: String) throws -> GoatRevokedEnvTombstone? {
            lock.withLock { tombstones[environmentID] }
        }

        func isEnvironmentRevoked(environmentID: String) throws -> Bool {
            lock.withLock { tombstones[environmentID]?.active == true }
        }

        func listRevokedEnvs() throws -> [GoatRevokedEnvTombstone] {
            lock.withLock { Array(tombstones.values) }
        }
    }

    private func makeClient(connected: Bool = true) -> (client: LiveGoatCoreClient, bridge: RS2FakeBridge) {
        let bridge = RS2FakeBridge()
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.wavewire2.\(UUID().uuidString)"
        )
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.envID,
                nodeID: Self.penNodeID,
                displayName: "Studio Mac",
                remoteNoisePubB64: "bm9pc2VwdWI=",
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "studio.local",
                routeKindRaw: "penRelay"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 200_000_000,
            enableNetworkMonitor: false
        )
        if connected {
            client.lock.withLock {
                client.socketIDByEnv[Self.envID] = "sock-1"
                client.connectionStatusByEnv[Self.envID] = .online
            }
        }
        return (client, bridge)
    }

    // MARK: - Deliverable 1: ConversationCache Thread Baseline LRU (RS-2)

    func testThreadBaselineSavesOnOnlineLoadAndHydratesOnOfflineColdStartWithZeroReEncode() async throws {
        let (client, bridge) = makeClient(connected: true)
        let threadID = "thr-baseline-1"
        let scoped = HostScopedThreadID.format(environmentID: Self.envID, threadID: threadID)
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "thr-baseline-1",
          "hasMore": false,
          "lines": [
            {"v": 1, "seq": 1, "type": "item.completed", "runId": "r1", "item": {"id": "u1", "type": "user_message", "messageId": "u1", "text": "Persist this thread"}},
            {"v": 1, "seq": 2, "type": "item.completed", "runId": "r1", "item": {"id": "a1", "type": "assistant_message", "text": "Saved in Rust ConversationCache"}}
          ]
        }
        """#
        bridge.inner.rpcResponder = { method, _ in
            guard method == "read_page" else { return (true, "{}", nil) }
            return (true, pageJSON, nil)
        }

        XCTAssertEqual(
            client.threadBaselineScopeKey(environmentID: Self.envID, threadID: threadID),
            "\(Self.envID):\(threadID)"
        )

        ThreadHistoryPagePerfCounters.resetForTesting()
        let onlineDetail = try await client.loadThreadDetail(threadID: scoped, machineID: Self.envID)
        XCTAssertEqual(onlineDetail.messages.map(\.body), ["Persist this thread", "Saved in Rust ConversationCache"])
        XCTAssertEqual(ThreadHistoryPagePerfCounters.jsonEncodeCount, 0, "Saving raw read_page baseline must perform zero JSON re-encodes")
        XCTAssertEqual(bridge.savedBaselineScopes, ["\(Self.envID):\(threadID)"])
        XCTAssertEqual(bridge.baselinesByScope["\(Self.envID):\(threadID)"]?.seq, 2)

        // Simulate app relaunch (empty in-memory historyPages) while offline:
        // must load durable baseline from Rust ConversationCache instead of returning an empty thread!
        client.historyPages.clearAll()
        client.lock.withLock {
            client.socketIDByEnv.removeAll()
            client.connectionStatusByEnv[Self.envID] = .offline
        }
        let offlineDetail = try await client.loadThreadDetail(threadID: scoped, machineID: Self.envID)
        XCTAssertTrue(offlineDetail.isMachineOffline)
        XCTAssertEqual(bridge.loadedBaselineScopes, ["\(Self.envID):\(threadID)"])
        XCTAssertEqual(offlineDetail.messages.map(\.body), ["Persist this thread", "Saved in Rust ConversationCache"])

        // Explicit removal clears the Rust baseline scope.
        try client.removePersistedThreadBaseline(environmentID: Self.envID, threadID: threadID)
        XCTAssertEqual(bridge.removedBaselineScopes, ["\(Self.envID):\(threadID)"])
        XCTAssertNil(try client.loadPersistedThreadBaseline(environmentID: Self.envID, threadID: threadID))
    }

    // MARK: - Deliverable 2: Composer v2 Drafts & Sticky Model (RS-2)

    func testComposerV2DraftsAndStickyModelPersistAtomicallyViaBridge() throws {
        let (client, bridge) = makeClient(connected: true)
        let selection = NativeComposerModelSelection(
            providerInstanceID: "openai-main",
            modelID: "gpt-5.4",
            reasoningEffort: .high,
            interactionMode: .plan
        )

        XCTAssertNil(try client.getPersistedStickyModelSelection())
        try client.setPersistedStickyModelSelection(selection)
        XCTAssertEqual(try client.getPersistedStickyModelSelection(), selection)

        let draft = try client.setPersistedComposerDraftText(
            environmentID: Self.envID,
            scopeID: "thr-1",
            text: "Draft persisted in Rust",
            nowMs: 1_700_000_001_000
        )
        XCTAssertEqual(draft.text, "Draft persisted in Rust")
        let withModel = try client.setPersistedComposerDraftModelSelection(
            environmentID: Self.envID,
            scopeID: "thr-1",
            selection: selection,
            nowMs: 1_700_000_002_000
        )
        XCTAssertEqual(withModel.modelSelection, selection)

        let allDrafts = try client.listPersistedComposerDrafts()
        XCTAssertEqual(allDrafts.count, 1)
        XCTAssertEqual(allDrafts.first?.text, "Draft persisted in Rust")
        XCTAssertEqual(allDrafts.first?.modelSelection, selection)

        try client.flushPersistedComposerDrafts()
        XCTAssertEqual(bridge.flushDraftsCount, 1)

        XCTAssertTrue(try client.clearPersistedComposerDraft(
            environmentID: Self.envID,
            scopeID: "thr-1",
            preserveModelSelection: false,
            nowMs: 1_700_000_003_000
        ))
        XCTAssertTrue(try client.listPersistedComposerDrafts().isEmpty)

        try client.setPersistedStickyModelSelection(nil)
        XCTAssertNil(try client.getPersistedStickyModelSelection())
    }

    // MARK: - Deliverable 3: Durable Notes Outbox, Conflict Resolution & Revocation (RS-2 + MIG-12)

    @MainActor
    func testNoteDetailAndConflictFlowDriveRustNotesStoreHandleLifecycle() async throws {
        let previewClient = PreviewGoatCoreClient()
        let backend = FakeRustNotesOutboxBackend()
        let outbox = GoatNotesOutboxStore(backend: backend)

        // 1. Successful edit: enqueue -> markInFlight -> writeNote(.saved) -> ack (removes entry).
        let vm = NoteDetailViewModel(
            environmentID: "studio",
            path: "standup.md",
            client: previewClient,
            outbox: outbox
        )
        await vm.load()
        vm.isEditing = true
        vm.body = "# Updated standup\nWired to Rust NotesStoreHandle"
        vm.status = .done
        let saved = await vm.save()
        XCTAssertTrue(saved)
        XCTAssertNil(outbox.entry(environmentID: "studio", path: "standup.md"))
        XCTAssertTrue(backend.recordedOps.contains("enqueue:studio:standup.md"))
        XCTAssertTrue(backend.recordedOps.contains("markInFlight:studio:standup.md"))
        XCTAssertTrue(backend.recordedOps.contains(where: { $0.hasPrefix("ack:studio:standup.md:rev-") }))

        // 2. Conflict flow: stale revision -> markConflict persists remote JSON -> resolveConflict(keepMine: true) -> ack.
        vm.isEditing = true
        vm.revision = "stale-rev"
        vm.body = "# Phone version"
        let conflicted = await vm.save()
        XCTAssertFalse(conflicted)
        XCTAssertTrue(vm.hasConflict)
        let conflictEntry = try XCTUnwrap(outbox.entry(environmentID: "studio", path: "standup.md"))
        XCTAssertTrue(conflictEntry.isConflict)
        XCTAssertNotNil(conflictEntry.conflictRemoteJSON)
        XCTAssertEqual(conflictEntry.conflictCurrent?.body, "# Updated standup\nWired to Rust NotesStoreHandle")

        // Resolve via "Keep mine": rebases baseRevision to hub's current rev, marks in-flight, saves, and acks.
        let hubCurrent = try XCTUnwrap(conflictEntry.conflictCurrent)
        let rebased = try XCTUnwrap(try outbox.resolveConflict(
            environmentID: "studio",
            path: "standup.md",
            keepMine: true,
            newBaseRevision: hubCurrent.revision
        ))
        XCTAssertFalse(rebased.isConflict)
        XCTAssertEqual(rebased.baseRevision, hubCurrent.revision)

        // Create another conflict and resolve via "Use theirs" (keepMine: false -> deletes entry).
        _ = try outbox.markConflict(environmentID: "studio", path: "standup.md", remote: hubCurrent)
        let theirsResult = try outbox.resolveConflict(
            environmentID: "studio",
            path: "standup.md",
            keepMine: false,
            newBaseRevision: nil
        )
        XCTAssertNil(theirsResult)
        XCTAssertNil(outbox.entry(environmentID: "studio", path: "standup.md"))

        // 3. Transient failure resets inFlight so immediate retry succeeds without "already in-flight" conflict.
        previewClient.forcedError = GoatCoreError.rpcFailure(message: "temporary network timeout")
        vm.isEditing = true
        vm.revision = hubCurrent.revision
        vm.body = "# Retryable draft"
        let failedFirst = await vm.save()
        XCTAssertFalse(failedFirst)
        let queuedAfterFailure = try XCTUnwrap(outbox.entry(environmentID: "studio", path: "standup.md"))
        XCTAssertFalse(queuedAfterFailure.inFlight, "Transient failure must clear inFlight so retry can proceed")

        previewClient.forcedError = nil
        let succeededRetry = await vm.save()
        XCTAssertTrue(succeededRetry)
        XCTAssertNil(outbox.entry(environmentID: "studio", path: "standup.md"))

        // 4. Environment revocation wipes queued entries, blocks writes, and reinstate lifts active block.
        _ = try outbox.enqueue(
            environmentID: "studio",
            path: "standup.md",
            title: "standup",
            body: "Offline pending edit",
            status: .idea,
            baseRevision: "rev-2",
            nowMs: 1_000
        )
        XCTAssertEqual(try outbox.list(environmentID: "studio").count, 1)
        let tombstone = try outbox.revokeEnv(environmentID: "studio", reason: .ws4401, nowMs: 2_000)
        XCTAssertTrue(tombstone.active)
        XCTAssertTrue(try outbox.isRevokedEnv(environmentID: "studio"))
        XCTAssertTrue(try outbox.list(environmentID: "studio").isEmpty, "revokeEnv must wipe queued outbox entries")

        let blockedSave = await vm.save()
        XCTAssertFalse(blockedSave)
        XCTAssertTrue(vm.errorMessage?.lowercased().contains("revoked") == true)

        let reinstated = try outbox.reinstateEnv(environmentID: "studio")
        XCTAssertEqual(reinstated?.active, false)
        XCTAssertEqual(reinstated?.revokedAtMs, 2_000)
        XCTAssertFalse(try outbox.isRevokedEnv(environmentID: "studio"))

        // Stale pre-revocation timestamp remains blocked by durable floor; newer timestamp succeeds.
        XCTAssertThrowsError(try outbox.enqueue(
            environmentID: "studio",
            path: "standup.md",
            title: "standup",
            body: "Stale edit",
            status: .idea,
            baseRevision: nil,
            nowMs: 2_000
        ))
        let postReinstate = try outbox.enqueue(
            environmentID: "studio",
            path: "standup.md",
            title: "standup",
            body: "Fresh post-repair edit",
            status: .doing,
            baseRevision: nil,
            nowMs: 2_001
        )
        XCTAssertEqual(postReinstate.body, "Fresh post-repair edit")
    }

    func testLiveClientResolvesRustNotesOutboxBackendInsteadOfSharedLocalStore() async throws {
        let (client, bridge) = makeClient(connected: true)
        GoatNotesOutboxStore.shared.clearAll()

        // Enqueue directly into the client's Rust-backed NotesStoreHandle (NOT GoatNotesOutboxStore.shared).
        _ = try bridge.notesStoreFake.enqueueNoteOutbox(
            environmentID: Self.envID,
            path: "work/spec.md",
            title: "spec",
            body: "# Rust-persisted draft body",
            status: .doing,
            tags: [],
            baseRevision: "v1",
            nowMs: 5_000
        )

        bridge.inner.rpcResponder = { method, paramsJSON in
            switch method {
            case "workspace_read_file":
                return (false, nil, "hub file unavailable")
            case "start_thread":
                let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
                let text = (params["text"] as? String) ?? ""
                XCTAssertTrue(text.contains("# Rust-persisted draft body"))
                return (true, #"{"threadId":"thr-rust-note-1"}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let ref = try await client.startWorkFromNote(
            environmentID: Self.envID,
            path: "work/spec.md",
            targetEnvironmentID: Self.envID,
            projectID: "proj-1",
            modelID: nil,
            clientRequestID: "req-rust-note-work"
        )
        XCTAssertEqual(ref.threadId, "thr-rust-note-1")
    }

    @MainActor
    func testNoteConflictViewPerformResolveMineAndTheirsAndTransientErrorRecovery() async throws {
        let previewClient = PreviewGoatCoreClient()
        let backend = FakeRustNotesOutboxBackend()
        let outbox = GoatNotesOutboxStore(backend: backend)

        // Seed a conflict entry for standup.md
        let initialHub = try await previewClient.readNote(environmentID: "studio", path: "standup.md")
        _ = try outbox.enqueue(
            environmentID: "studio",
            path: "standup.md",
            title: "standup",
            body: "# Phone edits winning conflict",
            status: .done,
            baseRevision: "stale-rev",
            nowMs: 10_000
        )
        let conflicted = try outbox.markConflict(environmentID: "studio", path: "standup.md", remote: initialHub)

        // 1. Transient failure during Keep mine restores durable conflict with inFlight == false.
        previewClient.forcedError = GoatCoreError.rpcFailure(message: "socket dropped")
        let failedOutcome = await NoteConflictView.performResolveMine(
            environmentID: "studio",
            path: "standup.md",
            entry: conflicted,
            current: initialHub,
            client: previewClient,
            outbox: outbox
        )
        guard case .failed(let restored, let msg) = failedOutcome else {
            return XCTFail("Expected .failed outcome on transient write error, got \(failedOutcome)")
        }
        XCTAssertTrue(msg.contains("socket dropped"))
        XCTAssertEqual(restored?.inFlight, false)
        XCTAssertEqual(restored?.isConflict, true)

        // 2. Retry Keep mine succeeds, acks outbox, and removes durable entry.
        previewClient.forcedError = nil
        let resolvedOutcome = await NoteConflictView.performResolveMine(
            environmentID: "studio",
            path: "standup.md",
            entry: try XCTUnwrap(restored),
            current: initialHub,
            client: previewClient,
            outbox: outbox
        )
        XCTAssertEqual(resolvedOutcome, .resolved)
        XCTAssertNil(outbox.entry(environmentID: "studio", path: "standup.md"))

        // 3. Use theirs removes durable conflict entry.
        let latestHub = try await previewClient.readNote(environmentID: "studio", path: "standup.md")
        _ = try outbox.enqueue(
            environmentID: "studio",
            path: "standup.md",
            title: "standup",
            body: "# Discarded phone edit",
            status: .idea,
            baseRevision: "stale-rev-2",
            nowMs: 20_000
        )
        _ = try outbox.markConflict(environmentID: "studio", path: "standup.md", remote: latestHub)
        NoteConflictView.performResolveTheirs(environmentID: "studio", path: "standup.md", outbox: outbox)
        XCTAssertNil(outbox.entry(environmentID: "studio", path: "standup.md"))
    }

    func testLiveClientNotesRevocationAndUnbackedDraftsBridgeFailClosed() throws {
        // 1. Revoke / reinstate through LiveGoatCoreClient hits Rust NotesStoreHandle backend.
        let (client, bridge) = makeClient(connected: true)
        _ = try bridge.notesStoreFake.enqueueNoteOutbox(
            environmentID: Self.envID,
            path: "daily.md",
            title: "daily",
            body: "Pending edit",
            status: .idea,
            tags: [],
            baseRevision: "v1",
            nowMs: 1_000
        )
        let tomb = try client.revokeNotesEnvironment(environmentID: Self.envID, reason: .roomRevoked, nowMs: 2_000)
        XCTAssertTrue(tomb.active)
        XCTAssertTrue(try client.isNotesEnvironmentRevoked(environmentID: Self.envID))
        XCTAssertTrue(try bridge.notesStoreFake.listNoteOutbox(environmentID: Self.envID).isEmpty)

        let reinstated = try client.reinstateNotesEnvironment(environmentID: Self.envID)
        XCTAssertEqual(reinstated?.active, false)
        XCTAssertFalse(try client.isNotesEnvironmentRevoked(environmentID: Self.envID))

        // 2. Concurrent edit arriving while in-flight is preserved by ack with updated baseRevision.
        let first = try bridge.notesStoreFake.enqueueNoteOutbox(
            environmentID: Self.envID,
            path: "daily.md",
            title: "daily",
            body: "v1 body",
            status: .doing,
            tags: [],
            baseRevision: "rev-1",
            nowMs: 3_000
        )
        let inFlight = try bridge.notesStoreFake.markNoteOutboxInFlight(environmentID: Self.envID, path: "daily.md")
        XCTAssertEqual(inFlight.localUpdatedAtMs, first.localUpdatedAtMs)
        _ = try bridge.notesStoreFake.enqueueNoteOutbox(
            environmentID: Self.envID,
            path: "daily.md",
            title: "daily",
            body: "v2 concurrent edit",
            status: .doing,
            tags: [],
            baseRevision: "rev-1",
            nowMs: 3_500
        )
        let remaining = try XCTUnwrap(try bridge.notesStoreFake.ackNoteOutbox(
            environmentID: Self.envID,
            path: "daily.md",
            sentUpdatedAtMs: inFlight.localUpdatedAtMs,
            newRevision: "rev-2"
        ))
        XCTAssertEqual(remaining.body, "v2 concurrent edit")
        XCTAssertEqual(remaining.baseRevision, "rev-2")
        XCTAssertFalse(remaining.inFlight)

        // 3. Bridge without NativeComposerDraftsBridge fails closed with coreBindingNotAttached.
        let plainBridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.plain.\(UUID().uuidString)"
        )
        let plainClient = LiveGoatCoreClient(
            bridge: plainBridge,
            machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 200_000_000,
            enableNetworkMonitor: false
        )
        XCTAssertThrowsError(try plainClient.listPersistedComposerDrafts())
        XCTAssertThrowsError(try plainClient.getPersistedStickyModelSelection())
        XCTAssertThrowsError(try plainClient.flushPersistedComposerDrafts())
    }

    // MARK: - C-Gate P1 Regression Proofs (P1-2, P1-3, P1-4, P1-5, P1-6, P1-7)

    func testP1_6_And_P1_7_BaselineDedupEmptyClearAndRevokedOfflineBlock() async throws {
        let (client, bridge) = makeClient(connected: true)
        let threadID = "thr-p1-6-7"
        let scoped = HostScopedThreadID.format(environmentID: Self.envID, threadID: threadID)
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "thr-p1-6-7",
          "hasMore": false,
          "lines": [
            {"v": 1, "seq": 1, "type": "item.completed", "runId": "r1", "item": {"id": "u1", "type": "user_message", "messageId": "u1", "text": "Original prompt"}}
          ]
        }
        """#
        let emptyPageJSON = #"{"type":"page","threadId":"thr-p1-6-7","hasMore":false,"lines":[]}"#
        let respondEmptyBox = NSLock()
        nonisolated(unsafe) var respondEmpty = false
        bridge.inner.rpcResponder = { method, _ in
            guard method == "read_page" else { return (true, "{}", nil) }
            let empty = respondEmptyBox.withLock { respondEmpty }
            return (true, empty ? emptyPageJSON : pageJSON, nil)
        }

        // P1-7: Two identical online refreshes must persist baseline ONCE (deduplicated).
        _ = try await client.loadThreadDetail(threadID: scoped, machineID: Self.envID)
        _ = try await client.loadThreadDetail(threadID: scoped, machineID: Self.envID)
        XCTAssertEqual(bridge.savedBaselineScopes.count, 1, "Unchanged (scoped, seq, byteCount) must skip redundant SQLite write")

        // P1-6a: Empty online page evicts both in-memory historyPages and persisted Rust baseline.
        respondEmptyBox.withLock { respondEmpty = true }
        let cleared = try await client.loadThreadDetail(threadID: scoped, machineID: Self.envID)
        XCTAssertTrue(cleared.messages.isEmpty)
        XCTAssertEqual(bridge.removedBaselineScopes, ["\(Self.envID):\(threadID)"])

        // Offline reload after clear must NOT resurrect pre-clear messages.
        client.lock.withLock {
            client.socketIDByEnv.removeAll()
            client.connectionStatusByEnv[Self.envID] = .offline
        }
        let offlineAfterClear = try await client.loadThreadDetail(threadID: scoped, machineID: Self.envID)
        XCTAssertTrue(offlineAfterClear.messages.isEmpty, "Cleared thread must not resurrect stale baseline offline")

        // P1-6b: Revoked environment must NOT serve persisted ConversationCache baseline offline.
        try client.savePersistedThreadBaseline(
            environmentID: Self.envID,
            threadID: threadID,
            seq: 1,
            payloadJSON: pageJSON,
            essential: true
        )
        _ = try client.revokeNotesEnvironment(environmentID: Self.envID, reason: .ws4401, nowMs: 9_000)
        XCTAssertTrue(try client.isNotesEnvironmentRevoked(environmentID: Self.envID))
        let offlineRevoked = try await client.loadThreadDetail(threadID: scoped, machineID: Self.envID)
        XCTAssertTrue(offlineRevoked.messages.isEmpty, "Revoked environment must never hydrate cached baseline offline")

        // P1-5: reinstateNotesEnvironment clears revokedEnvIDs so isNotesEnvironmentRevoked flips false.
        _ = try client.reinstateNotesEnvironment(environmentID: Self.envID)
        XCTAssertFalse(try client.isNotesEnvironmentRevoked(environmentID: Self.envID))
    }

    @MainActor
    func testP1_2_And_P1_3_And_P1_4_DynamicOutboxGatingConflictProtectionAndTagsPreservation() async throws {
        // P1-2: CutoverGatedGoatCoreClient never leaks into GoatNotesOutboxStore.shared while gated,
        // and dynamically resolves underlying Rust backend once cutover completes.
        let (liveClient, bridge) = makeClient(connected: true)
        let protectedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: "test.wavewire2.cutover.\(UUID().uuidString)",
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedData
        )
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData))
        let gated = CutoverGatedGoatCoreClient(underlying: liveClient, cutoverGate: gate)
        let dynamicOutbox = GoatNotesOutboxStore.forClient(gated)
        XCTAssertThrowsError(
            try dynamicOutbox.enqueue(environmentID: Self.envID, path: "gated.md", body: "blocked", status: .idea),
            "Gated client must fail closed instead of leaking into GoatNotesOutboxStore.shared"
        )
        _ = await gate.awaitMigration(waitForUnlock: false)
        _ = try dynamicOutbox.enqueue(environmentID: Self.envID, path: "gated.md", body: "persisted", status: .doing, nowMs: 1_000)
        XCTAssertEqual(try bridge.notesStoreFake.listNoteOutbox(environmentID: Self.envID).map(\.path), ["gated.md"])

        // P1-4: NoteDetailViewModel.save() refuses to overwrite an unresolved conflict and preserves tags on retry.
        let previewClient = PreviewGoatCoreClient()
        let backend = FakeRustNotesOutboxBackend()
        let outbox = GoatNotesOutboxStore(backend: backend)
        let initialDoc = try await previewClient.readNote(environmentID: "studio", path: "standup.md")
        _ = try outbox.enqueue(
            environmentID: "studio",
            path: "standup.md",
            title: "standup",
            body: "# Tagged draft",
            status: .doing,
            tags: ["ios", "rs2"],
            baseRevision: initialDoc.revision,
            nowMs: 1_000
        )
        previewClient.forcedError = GoatCoreError.rpcFailure(message: "offline")
        let vm = NoteDetailViewModel(environmentID: "studio", path: "standup.md", client: previewClient, outbox: outbox)
        let savedOffline = await vm.save()
        XCTAssertFalse(savedOffline)
        let afterRetryableErr = try XCTUnwrap(outbox.entry(environmentID: "studio", path: "standup.md"))
        XCTAssertEqual(afterRetryableErr.tags, ["ios", "rs2"], "Transient save failure must preserve note tags")
        XCTAssertFalse(afterRetryableErr.inFlight)

        // Mark conflict and verify direct save() refuses without erasing conflict state.
        let conflicted = try outbox.markConflict(environmentID: "studio", path: "standup.md", remote: initialDoc)
        previewClient.forcedError = nil
        let savedWhileConflicted = await vm.save()
        XCTAssertFalse(savedWhileConflicted, "Direct save/status tap must refuse while conflict is unresolved")
        XCTAssertEqual(outbox.entry(environmentID: "studio", path: "standup.md")?.isConflict, true)

        // P1-3: performResolveMine sends live inFlightEntry.body (not stale view entry.body).
        let staleCopy = GoatNoteOutboxEntry(
            environmentID: "studio",
            path: "standup.md",
            title: "standup",
            body: "# STALE BODY",
            status: .idea,
            baseRevision: "stale",
            conflictCurrent: initialDoc
        )
        XCTAssertEqual(conflicted.body, "# Tagged draft")
        let resolveResult = await NoteConflictView.performResolveMine(
            environmentID: "studio",
            path: "standup.md",
            entry: staleCopy,
            current: initialDoc,
            client: previewClient,
            outbox: outbox
        )
        XCTAssertEqual(resolveResult, .resolved)
        let savedOnHub = try await previewClient.readNote(environmentID: "studio", path: "standup.md")
        XCTAssertEqual(savedOnHub.body, "# Tagged draft", "Keep mine must send live outbox body, not stale view state")
    }
}

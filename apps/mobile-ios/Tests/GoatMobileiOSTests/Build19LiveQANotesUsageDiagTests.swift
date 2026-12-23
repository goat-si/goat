import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 19 P0 Live-QA regression suite covering:
/// 1. Notes canonical dotted Hub RPCs (`notes.*`), remote Hub-relayed `machine` routing (seq 810 P0-E1),
///    and fail-closed Bot Notes `wire_map` collision protection.
/// 2. Usage 21-host 20x "No reading" peer card collapse + `omittedMachines` scope notice (seq 810 P2-A1).
/// 3. Diagnostics native iOS copy (zero stale RN/JS wording) + live `.goatLiveThreadDidChange`
///    telemetry ingestion in `LiveStreamDiagnosticsStore` (never leaking message content).
@MainActor
final class Build19LiveQANotesUsageDiagTests: XCTestCase {
    private nonisolated static let hubEnvID = "env-b19-hub"
    private nonisolated static let hubNodeID = "node-b19-hub"
    private nonisolated static let peerNodeID = "node-b19-mini"
    private nonisolated static let siblingPeerNodeID = "node-b19-linux"
    private nonisolated static let samplePub = Data(repeating: 0x44, count: 32).base64EncodedString()

    private final class WireCollidingBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        let inner = FakeNativeClientBridge()

        func canonicalMethodName(_ method: String) -> String {
            switch method {
            case "notes.list": return "list_bot_notes"
            case "notes.write", "notes.update", "notes.create": return "write_bot_notes"
            default: return inner.canonicalMethodName(method)
            }
        }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
            try inner.openManagedSocket(environmentID: environmentID, request: request)
        }
        func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRpcRequest(
            socketID: String, environmentID: String, method: String,
            paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?
        ) throws -> String {
            try inner.sendRpcRequest(
                socketID: socketID, environmentID: environmentID, method: canonicalMethodName(method),
                paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs
            )
        }
        func cancelRpcRequest(requestID: String) { inner.cancelRpcRequest(requestID: requestID) }
        func subscribeTopic(
            socketID: String, environmentID: String, topic: String,
            paramsJSON: String?, cursor: String?
        ) throws {
            try inner.subscribeTopic(
                socketID: socketID, environmentID: environmentID, topic: topic,
                paramsJSON: paramsJSON, cursor: cursor
            )
        }
        func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord {
            try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64)
        }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
            try inner.queryShellCards(environmentID: environmentID, limit: limit)
        }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
            try inner.listActivityItems(environmentID: environmentID)
        }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
            inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID)
        }
        func enqueueOutbox(
            entryID: String, clientRequestID: String, environmentID: String,
            scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]
        ) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(
                entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID,
                scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths
            )
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
            try inner.listOutbox(environmentID: environmentID, scopeID: scopeID)
        }
        func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
        func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
        func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
        func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
            try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs)
        }
        func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
        func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
        func trimMemory() -> NativeTrimReport { inner.trimMemory() }
        func compiledRelays() -> [String] { inner.compiledRelays() }
        func shellSummary() -> NativeShellSummaryRecord? { inner.shellSummary() }
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) {
            inner.setInboundFrameHandler(handler)
        }
        func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) {
            inner.setSocketCloseDetailHandler(handler)
        }
    }

    private final class MemoryReportCopier: SettingsReportCopying {
        var lastCopied: String?
        func copy(_ text: String) -> Bool {
            lastCopied = text
            return true
        }
    }

    private func makeConnectedHubClient(
        bridge: any NativeClientBridgeProtocol,
        fake: FakeNativeClientBridge,
        includePeers: Bool = true
    ) async throws -> (LiveGoatCoreClient, String) {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID,
                nodeID: Self.hubNodeID,
                displayName: "Home Hub",
                remoteNoisePubB64: Self.samplePub,
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let hubSocket = fake.openedSockets.first(where: { $0.nodeID == Self.hubNodeID })?.socketID
            ?? "sock-\(Self.hubEnvID)"
        fake.triggerWake(with: NativeChangeBatch(
            changes: [
                .socketStateChanged(
                    environmentID: Self.hubEnvID,
                    socketID: hubSocket,
                    state: "connected",
                    detail: nil
                ),
            ],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        fake.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "hello": ["capabilities": ["notes.remotePeer"]], "host": ["id": Self.hubNodeID, "name": "Home Hub"],
                "scopes": ["orchestration:read", "orchestration:operate", "diagnostics:read", "settings:write"],
            ])
        )
        if includePeers {
            fake.emitInboundFrame(
                environmentID: Self.hubEnvID,
                socketID: hubSocket,
                rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                    "type": "fleet",
                    "snapshot": [
                        "localNodeId": Self.hubNodeID,
                        "machines": [
                            ["penNodeId": Self.hubNodeID, "status": ["machine": ["nodeId": Self.hubNodeID, "name": "Home Hub"], "state": "online", "enabled": true, "link": ["connected": true]]],
                            ["penNodeId": Self.peerNodeID, "status": ["machine": ["nodeId": Self.peerNodeID, "name": "Mac mini"], "state": "online", "enabled": true, "link": ["connected": true]]],
                            ["penNodeId": Self.siblingPeerNodeID, "status": ["machine": ["nodeId": Self.siblingPeerNodeID, "name": "Linux Box"], "state": "online", "enabled": true, "link": ["connected": true]]],
                        ],
                    ],
                ])
            )
        }
        await client.waitForDrainIdle()
        return (client, hubSocket)
    }

    // MARK: - 1. Notes Canonical Dotted RPCs + Remote Machine Routing (Live QA #2 + seq 810 P0-E1)

    func testNotesLocalHubUsesCanonicalDottedRPCsAndRestoresWritableCrud() async throws {
        let bridge = FakeNativeClientBridge()
        let (client, _) = try await makeConnectedHubClient(bridge: bridge, fake: bridge)

        let rev1 = String(repeating: "a", count: 64)
        let rev2 = String(repeating: "b", count: 64)
        let rev3 = String(repeating: "c", count: 64)

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "notes.list":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "notes": [[
                        "path": "standup.md",
                        "title": "Standup",
                        "preview": "Build 19 live",
                        "status": "doing",
                        "pinned": false,
                        "revision": rev1,
                        "updatedAt": "2026-12-22T01:00:00Z",
                    ]],
                    "truncated": false,
                ]), nil)
            case "notes.read":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "path": params["path"] as? String ?? "standup.md",
                    "title": "Standup",
                    "body": "# Standup\n\nBuild 19",
                    "status": "doing",
                    "pinned": false,
                    "revision": rev1,
                ]), nil)
            case "notes.write":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "path": params["path"] as? String ?? "work/new.md",
                    "title": "new",
                    "body": params["body"] as? String ?? "",
                    "status": params["status"] as? String ?? "idea",
                    "pinned": false,
                    "revision": rev2,
                ]), nil)
            case "notes.update":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "path": params["path"] as? String ?? "standup.md",
                    "title": "Standup",
                    "body": "# Standup\n\nBuild 19",
                    "status": "doing",
                    "pinned": (params["pinned"] as? Bool) ?? true,
                    "revision": rev3,
                ]), nil)
            case "notes.delete":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["path": params["path"] as? String ?? "standup.md"]), nil)
            case "notes.workTargets":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "hub": ["projects": [["projectId": "p1", "title": "GOAT", "workspaceRoot": "/work/goat"]]],
                    "hosts": [["host": Self.peerNodeID, "label": "Mac mini"]],
                ]), nil)
            case "notes.workTargetProjects":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "projects": [["projectId": "rp1", "title": "Mini Repo", "path": "/Users/mini/goat"]],
                ]), nil)
            case "notes.startWork":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "threadId": "thr-b19-1",
                    "host": Self.hubEnvID,
                ]), nil)
            default:
                return (false, nil, "unknown_method: \(method)")
            }
        }

        let feed = try await client.loadNotesFeed(environmentID: Self.hubEnvID)
        XCTAssertTrue(feed.canEdit, "Canonical notes.list must unlock writable Notes on live hubs")
        XCTAssertTrue(client.canEditNotes(environmentID: Self.hubEnvID))
        XCTAssertEqual(feed.notes.count, 1)

        let doc = try await client.readNote(environmentID: Self.hubEnvID, path: "standup.md")
        XCTAssertEqual(doc.revision, rev1)

        let writeOutcome = try await client.writeNote(
            environmentID: Self.hubEnvID,
            path: "work/new.md",
            body: "# Writable",
            status: .idea,
            baseRevision: nil
        )
        guard case .saved(let saved) = writeOutcome else {
            return XCTFail("Expected .saved, got \(writeOutcome)")
        }
        XCTAssertEqual(saved.revision, rev2)

        let pinnedDoc = try await client.updateNote(environmentID: Self.hubEnvID, path: "standup.md", pinned: true)
        XCTAssertTrue(pinnedDoc.pinned)

        try await client.deleteNote(environmentID: Self.hubEnvID, path: "standup.md", baseRevision: rev3)

        let targets = try await client.loadNoteWorkTargets(environmentID: Self.hubEnvID)
        XCTAssertEqual(targets.projectsByHost[Self.peerNodeID]?.first?.title, "Mini Repo")

        let ref = try await client.startWorkFromNote(
            environmentID: Self.hubEnvID,
            path: "standup.md",
            targetEnvironmentID: Self.hubEnvID,
            projectID: "p1",
            modelID: nil,
            clientRequestID: "req-b19-start-1"
        )
        XCTAssertEqual(ref.threadId, "thr-b19-1")

        let methods = Set(bridge.recordedRPCs.map(\.method))
        for expected in ["notes.list", "notes.read", "notes.write", "notes.update", "notes.delete", "notes.workTargets", "notes.workTargetProjects", "notes.startWork"] {
            XCTAssertTrue(methods.contains(expected), "Expected canonical dotted RPC '\(expected)', saw \(methods)")
        }
        for legacy in ["notes_list", "notes_read", "notes_write", "notes_update", "notes_delete", "notes_work_targets", "notes_work_target_projects", "notes_start_work"] {
            XCTAssertFalse(methods.contains(legacy), "Must never emit invented underscore method '\(legacy)'")
        }
    }

    func testNotesRemoteFleetPeerRoutesThroughHubWithMachineRef() async throws {
        let bridge = FakeNativeClientBridge()
        let (client, _) = try await makeConnectedHubClient(bridge: bridge, fake: bridge)
        let rev1 = String(repeating: "d", count: 64)
        let rev2 = String(repeating: "e", count: 64)

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            guard let machine = params["machine"] as? [String: Any],
                  (machine["nodeId"] as? String) == Self.peerNodeID else {
                return (false, nil, "missing machine ref for \(method)")
            }
            switch method {
            case "notes.list":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "notes": [[
                        "path": "remote.md",
                        "title": "Remote Note",
                        "status": "idea",
                        "pinned": false,
                        "revision": rev1,
                    ]],
                    "truncated": false,
                ]), nil)
            case "notes.read":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "path": "remote.md",
                    "body": "Hello from Mac mini",
                    "status": "idea",
                    "revision": rev1,
                ]), nil)
            case "notes.write":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "path": "remote.md",
                    "body": params["body"] as? String ?? "",
                    "status": params["status"] as? String ?? "doing",
                    "revision": rev2,
                ]), nil)
            case "notes.update":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "path": "remote.md",
                    "body": "Updated",
                    "pinned": true,
                    "revision": rev2,
                ]), nil)
            case "notes.delete":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["path": "remote.md"]), nil)
            default:
                return (false, nil, "unexpected method \(method)")
            }
        }

        // seq 810 P0-E1: Remote fleet peer has NO direct socket; every Notes CRUD call must route via Hub + `machine`.
        let feed = try await client.loadNotesFeed(environmentID: Self.peerNodeID)
        XCTAssertTrue(feed.canEdit, "Remote Hub-relayed peer answering notes.list with hub operate scope must unlock canEdit")
        XCTAssertTrue(client.canEditNotes(environmentID: Self.peerNodeID))
        XCTAssertFalse(client.canEditNotes(environmentID: Self.siblingPeerNodeID), "Peer A writability must not leak to sibling peer B")

        let readDoc = try await client.readNote(environmentID: Self.peerNodeID, path: "remote.md")
        XCTAssertEqual(readDoc.environmentID, Self.peerNodeID)
        XCTAssertEqual(readDoc.body, "Hello from Mac mini")

        let writeOutcome = try await client.writeNote(
            environmentID: Self.peerNodeID,
            path: "remote.md",
            body: "Updated on Mac mini",
            status: .doing,
            baseRevision: rev1
        )
        guard case .saved(let saved) = writeOutcome else {
            return XCTFail("Expected .saved on remote peer write, got \(writeOutcome)")
        }
        XCTAssertEqual(saved.environmentID, Self.peerNodeID)

        let updated = try await client.updateNote(environmentID: Self.peerNodeID, path: "remote.md", pinned: true)
        XCTAssertTrue(updated.pinned)

        try await client.deleteNote(environmentID: Self.peerNodeID, path: "remote.md", baseRevision: rev2)

        XCTAssertEqual(bridge.recordedRPCs.count, 5)
        for call in bridge.recordedRPCs {
            XCTAssertEqual(call.environmentID, Self.hubEnvID, "Remote Notes RPC '\(call.method)' must dispatch on hub transport socket")
            let params = LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON)
            let machine = params?["machine"] as? [String: Any]
            XCTAssertEqual(machine?["nodeId"] as? String, Self.peerNodeID)
            XCTAssertEqual(machine?["name"] as? String, "Mac mini")
        }
    }

    func testNotesWireCollisionGuardBlocksMisroutedBotNotesRPCs() async throws {
        let collidingBridge = WireCollidingBridge()
        let (client, _) = try await makeConnectedHubClient(bridge: collidingBridge, fake: collidingBridge.inner)

        collidingBridge.inner.rpcResponder = { method, _ in
            if method == "workspace_list_entries" {
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "workspaceListing": [
                        "entries": [["path": "fallback.md", "kind": "file"]],
                        "truncated": false,
                    ],
                ]), nil)
            }
            return (false, nil, "unexpected \(method)")
        }

        let feed = try await client.loadNotesFeed(environmentID: Self.hubEnvID)
        XCTAssertFalse(feed.canEdit, "When wire_map collides notes.list -> list_bot_notes, Notes must fail closed to read-only")
        XCTAssertFalse(client.canEditNotes(environmentID: Self.hubEnvID))
        XCTAssertEqual(feed.notes.map(\.path), ["fallback.md"])

        do {
            _ = try await client.writeNote(
                environmentID: Self.hubEnvID,
                path: "fallback.md",
                body: "Should not hit write_bot_notes",
                status: .idea,
                baseRevision: nil
            )
            XCTFail("Expected writeNote to fail closed when FFI remaps notes.write -> write_bot_notes")
        } catch {
            XCTAssertFalse(error.localizedDescription.isEmpty)
        }

        let sentMethods = Set(collidingBridge.inner.recordedRPCs.map(\.method))
        XCTAssertFalse(sentMethods.contains("list_bot_notes"), "Must never misroute notes.list to list_bot_notes")
        XCTAssertFalse(sentMethods.contains("write_bot_notes"), "Must never misroute notes.write to write_bot_notes")
    }

    // MARK: - 2. Usage 20x "No reading" Peer Cards Clutter + `omittedMachines` Notice (Live QA #3 + seq 810 P2-A1)

    func testUsageLimitsCollapses20EmptyPeersInsteadOfRendering20NoReadingCards() {
        let peers = (1...20).map { i in
            UsagePeer(id: "peer-\(i)", name: "Host \(i)", viaEnvironmentID: Self.hubEnvID, online: i <= 15)
        }
        let populatedAccount = UsageLimitAccount(
            id: "codex-1",
            provider: .codex,
            name: "Codex",
            status: .ready,
            windows: [UsageLimitWindow(id: "w1", label: "Weekly", usedPercent: 25)]
        )
        let snapshotWithTwoPopulated = UsageSnapshot(
            environments: [UsageEnvironmentRecord(id: Self.hubEnvID, label: "Home Hub", enabled: true, connected: true)],
            peers: peers,
            peerLimits: [
                "peer-1": [populatedAccount],
                "peer-2": [populatedAccount],
            ]
        )
        let model = UsageViewModel(initialSnapshot: snapshotWithTwoPopulated)
        XCTAssertEqual(model.visibleLimitPeers.map(\.id), ["peer-1", "peer-2"], "Only peers with actual readings should render individual peer sections")
        XCTAssertEqual(model.emptyLimitPeers.count, 18, "Empty peers without readings must be collapsed out of visibleLimitPeers")

        // When ALL 20 peers have no readings, 0 noisy peer cards render and all 20 collapse into 1 summary.
        let allEmptySnapshot = UsageSnapshot(
            environments: [UsageEnvironmentRecord(id: Self.hubEnvID, label: "Home Hub", enabled: true, connected: true)],
            peers: peers,
            peerLimits: [:]
        )
        let emptyModel = UsageViewModel(initialSnapshot: allEmptySnapshot)
        XCTAssertTrue(emptyModel.visibleLimitPeers.isEmpty, "Zero empty 'No reading' peer cards when viewing all environments")
        XCTAssertEqual(emptyModel.emptyLimitPeers.count, 20)

        let enSummary = UsageFormatting.emptyLimitPeersSummary(peers: emptyModel.emptyLimitPeers, locale: Locale(identifier: "en_US"))
        XCTAssertTrue(enSummary.contains("20"), "Summary should show collapsed peer count: \(enSummary)")
        let koSummary = UsageFormatting.emptyLimitPeersSummary(peers: emptyModel.emptyLimitPeers, locale: Locale(identifier: "ko_KR"))
        XCTAssertTrue(koSummary.contains("20"), "Korean summary should show collapsed peer count: \(koSummary)")

        // Selecting a single empty peer explicitly still surfaces its individual No reading / Offline message.
        emptyModel.selectPeer(peers[0])
        XCTAssertEqual(emptyModel.visibleLimitPeers, [peers[0]])
        XCTAssertTrue(emptyModel.emptyLimitPeers.isEmpty)
        XCTAssertEqual(emptyModel.limitsMessage, "No reading")
    }

    func testUsageFleetLedgerParsesAndSurfacesOmittedMachinesNotice() async throws {
        let bridge = FakeNativeClientBridge()
        let (client, _) = try await makeConnectedHubClient(bridge: bridge, fake: bridge)

        bridge.rpcResponder = { method, paramsJSON in
            guard method == "query_usage" else { return (true, "{}", nil) }
            let totals: [String: Any] = [
                "eventCount": 4, "inputTokens": 10_000, "cacheReadTokens": 0, "cacheWriteTokens": 0,
                "outputTokens": 2_000, "reasoningTokens": 0, "totalTokens": 12_000,
                "cacheHitRate": 0.0, "estimatedCostUsd": 0.42, "effectiveCostUsd": 0.42,
                "pricedEventCount": 4, "unpricedEventCount": 0,
            ]
            let bucket: [String: Any] = [
                "totals": totals,
                "byProvider": [], "byModel": [], "byDay": [], "bySession": [],
            ]
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            if (params["fleet"] as? Bool) == true {
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "usageLedger": ["generatedAt": "2026-12-22T01:00:00Z", "today": bucket, "week7d": bucket, "month30d": bucket, "all": bucket],
                    "usageLedgerScope": [
                        "omittedMachines": 7,
                        "machines": [
                            ["machine": ["nodeId": Self.hubNodeID, "name": "Home Hub"], "status": "reporting", "totals": ["week7d": totals]],
                        ],
                    ],
                ]), nil)
            }
            return (true, LiveGoatCoreClientProjections.encodeJSON([
                "usageLedger": ["generatedAt": "2026-12-22T01:00:00Z", "today": bucket, "week7d": bucket, "month30d": bucket, "all": bucket],
            ]), nil)
        }

        let service = ClientUsageService(client: client)
        let window = UsageWindow(sinceDay: "2026-12-15", untilDay: "2026-12-22", timeZone: "UTC", resolution: "day")
        let snapshot = try await service.loadUsage(window: window, forceRefresh: true)
        XCTAssertEqual(snapshot.fleetOmittedMachines, 7, "seq 810 P2-A1: UsageSnapshot must preserve usageLedgerScope.omittedMachines")
        XCTAssertEqual(
            UsageFormatting.omittedMachinesNotice(count: snapshot.fleetOmittedMachines, locale: Locale(identifier: "en_US")),
            "Machines not asked: 7"
        )
        XCTAssertEqual(
            UsageFormatting.omittedMachinesNotice(count: snapshot.fleetOmittedMachines, locale: Locale(identifier: "ko_KR")),
            "조회하지 않은 머신: 7대"
        )
        XCTAssertNil(LiveGoatCoreClient.parseUsageLedgerScopeOmittedMachines(["omittedMachines": -1]))
        XCTAssertEqual(LiveGoatCoreClient.parseUsageLedgerScopeOmittedMachines([:]), 0)
        // Verify JSONSerialization NSNumber(0/1) vs real JSON boolean (`true`/`false`) handling.
        let jsonZero = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(#"{"omittedMachines":0}"#))
        let jsonOne = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(#"{"omittedMachines":1}"#))
        let jsonBool = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(#"{"omittedMachines":true}"#))
        XCTAssertEqual(LiveGoatCoreClient.parseUsageLedgerScopeOmittedMachines(jsonZero), 0)
        XCTAssertEqual(LiveGoatCoreClient.parseUsageLedgerScopeOmittedMachines(jsonOne), 1)
        XCTAssertNil(LiveGoatCoreClient.parseUsageLedgerScopeOmittedMachines(jsonBool))
    }

    // MARK: - 3. Diagnostics Stale JS Copy Removed + Live Thread Streams Wired (Live QA #4)

    func testDiagnosticsCopyContainsZeroStaleJavaScriptOrReactNativeWording() async {
        let forbidden = ["javascript", "js bundle", "unhandled js", "main.js", "app.js", "component stack"]
        let samples: [String] = [
            CrashLogCopy.footer,
            CrashLogCopy.footer(locale: Locale(identifier: "en_US")),
            CrashLogCopy.footer(locale: Locale(identifier: "ko_KR")),
            CrashLogCopy.emptyDetail(.kept),
            CrashLogCopy.emptyDetail(.disabled),
            CrashLogCopy.emptyDetail(.unreadable),
            CrashLogCopy.emptyDetail(.kept, locale: Locale(identifier: "ko_KR")),
            CrashLogCopy.emptyDetail(.disabled, locale: Locale(identifier: "ko_KR")),
            CrashLogCopy.emptyDetail(.unreadable, locale: Locale(identifier: "ko_KR")),
        ]
        let previewVM = SettingsDiagnosticsPreviewFixtures.populated()
        await previewVM.load()
        if case .records(let rows) = previewVM.crashSection {
            for row in rows {
                let combined = ([row.message] + row.frames).joined(separator: "\n").lowercased()
                for banned in forbidden {
                    XCTAssertFalse(combined.contains(banned), "Stale RN/JS wording '\(banned)' found in preview fixture: \(combined)")
                }
            }
        }
        for text in samples {
            let lower = text.lowercased()
            for banned in forbidden {
                XCTAssertFalse(lower.contains(banned), "Stale RN/JS wording '\(banned)' found in Diagnostics copy: \(text)")
            }
        }
    }

    func testLiveStreamDiagnosticsStoreCapturesThreadStreamEventsWithoutLeakingMessageText() async {
        let center = NotificationCenter()
        let fixedNow = Date(timeIntervalSince1970: 1_766_365_200) // 2025-12-22T01:00:00Z
        let store = LiveStreamDiagnosticsStore(
            observeNotifications: true,
            notificationCenter: center,
            clock: { fixedNow }
        )
        XCTAssertTrue(store.lines().isEmpty)

        center.post(
            name: .goatLiveThreadDidChange,
            object: nil,
            userInfo: [
                "environmentId": "env-studio",
                "rawThreadId": "thr_live_stream_99",
                "threadId": "env-studio::thr_live_stream_99",
                "deltaItemId": "msg_reply_1",
                "deltaOffsetUtf16": UInt64(0),
                "deltaText": "PRIVATE_USER_PROMPT_BODY token=sk-live-secret1234567890",
                "deltaIsFinal": false,
                "deltaRevision": UInt64(11),
            ]
        )
        center.post(
            name: .goatLiveThreadDidChange,
            object: nil,
            userInfo: [
                "environmentId": "env-studio",
                "rawThreadId": "thr_live_stream_99",
                "threadId": "env-studio::thr_live_stream_99",
                "deltaItemId": "msg_reply_1",
                "deltaOffsetUtf16": UInt64(55),
                "deltaText": " done",
                "deltaIsFinal": true,
                "deltaRevision": UInt64(12),
            ]
        )

        let lines = store.lines()
        XCTAssertEqual(lines.count, 1, "Events for the same thread should aggregate into one live thread stream diagnostic entry")
        let entry = lines[0]
        XCTAssertTrue(entry.contains("thr_live_stream_99"), "Entry must name thread ID: \(entry)")
        XCTAssertTrue(entry.contains("env-studio"), "Entry must name environment ID: \(entry)")
        XCTAssertTrue(entry.contains("#12"), "Entry must include latest revision: \(entry)")
        XCTAssertTrue(entry.contains("msg_reply_1"), "Entry must track latest reply item ID: \(entry)")
        XCTAssertTrue(entry.contains("60 chars"), "Entry must report cumulative reply char length (55 + 5): \(entry)")
        XCTAssertFalse(entry.contains("PRIVATE_USER_PROMPT_BODY"), "Stream diagnostics must NEVER record message content")
        XCTAssertFalse(entry.contains("sk-live-secret1234567890"), "Stream diagnostics must NEVER contain secrets")

        let copier = MemoryReportCopier()
        let vm = SettingsDiagnosticsViewModel(
            crashes: nil,
            streams: store,
            copier: copier,
            version: "2.0.0",
            build: "19",
            copiedAt: { fixedNow }
        )
        XCTAssertEqual(vm.threadStreamLines.count, 1)
        await vm.perform("copy-stream")
        XCTAssertTrue(vm.streamCopied)
        XCTAssertTrue(copier.lastCopied?.contains("thr_live_stream_99") == true)
        XCTAssertFalse(copier.lastCopied?.contains("PRIVATE_USER_PROMPT_BODY") == true)
    }

    // MARK: - 4. C-Gate R1 Regressions (P1-1 NoteError Guard, P2-1 Saturation, P2-2 FIFO, P2-3 KO Copy)

    func testNotesReadUpdateAndListSurfaceNoteErrorWithoutFabricatingDocOrDemotingWritability() async throws {
        let bridge = FakeNativeClientBridge()
        let (client, _) = try await makeConnectedHubClient(bridge: bridge, fake: bridge)
        let rev1 = String(repeating: "a", count: 64)

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "notes.list":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "notes": [[
                        "path": "keep.md", "title": "Keep", "status": "idea",
                        "pinned": false, "revision": rev1,
                    ]],
                    "truncated": false,
                ]), nil)
            case "notes.read":
                let path = params["path"] as? String ?? ""
                if path == "missing-with-path.md" {
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "_tag": "NoteError",
                        "reason": "not_found",
                        "path": path,
                        "message": "Note not found on hub.",
                    ]), nil)
                }
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "_tag": "NoteError",
                    "reason": "not_found",
                    "message": "Missing note without path.",
                ]), nil)
            case "notes.update":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "_tag": "NoteError",
                    "reason": "not_found",
                    "path": params["path"] as? String ?? "",
                    "message": "Cannot update missing note.",
                ]), nil)
            default:
                return (false, nil, "unexpected fallback \(method)")
            }
        }

        // Confirm hub is writable first.
        let feed = try await client.loadNotesFeed(environmentID: Self.hubEnvID)
        XCTAssertTrue(feed.canEdit)
        XCTAssertTrue(client.canEditNotes(environmentID: Self.hubEnvID))

        // 1. `notes.read` returning NoteError WITH `path` must throw (never fabricate an empty GoatNoteDocument).
        do {
            _ = try await client.readNote(environmentID: Self.hubEnvID, path: "missing-with-path.md")
            XCTFail("Expected NoteError with path to throw")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Note not found on hub"))
        }

        // 2. `notes.read` returning NoteError WITHOUT `path` must throw without demoting writability or falling back.
        do {
            _ = try await client.readNote(environmentID: Self.hubEnvID, path: "missing-no-path.md")
            XCTFail("Expected NoteError without path to throw")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Missing note without path"))
        }
        XCTAssertTrue(client.canEditNotes(environmentID: Self.hubEnvID), "NoteError must not demote writable hub")
        XCTAssertFalse(bridge.recordedRPCs.contains(where: { $0.method == "workspace_read_file" }))

        // 3. `notes.update` returning NoteError WITH `path` must throw.
        do {
            _ = try await client.updateNote(environmentID: Self.hubEnvID, path: "missing-with-path.md", pinned: true)
            XCTFail("Expected updateNote NoteError to throw")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Cannot update missing note"))
        }

        // 4. `notes.list` returning NoteError must throw without falling back to `workspace_list_entries`.
        bridge.rpcResponder = { method, _ in
            if method == "notes.list" {
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "_tag": "NoteError",
                    "reason": "io_error",
                    "message": "Notes store locked.",
                ]), nil)
            }
            return (false, nil, "unexpected fallback \(method)")
        }
        do {
            _ = try await client.loadNotesFeed(environmentID: Self.hubEnvID)
            XCTFail("Expected loadNotesFeed NoteError to throw")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Notes store locked"))
        }
        XCTAssertFalse(bridge.recordedRPCs.contains(where: { $0.method == "workspace_list_entries" }))
    }

    func testLiveStreamDiagnosticsStoreSaturatesMaxOffsetAndPreservesBackgroundFIFO() async {
        let center = NotificationCenter()
        let fixedNow = Date(timeIntervalSince1970: 1_766_365_200)
        let store = LiveStreamDiagnosticsStore(
            observeNotifications: true,
            notificationCenter: center,
            clock: { fixedNow }
        )

        // P2-1: Malformed UInt64.max offset must saturate cleanly instead of trapping on overflow.
        store.recordThreadStreamEvent(
            environmentID: "env-sat",
            threadID: "thr-sat",
            deltaItemID: "item-sat",
            deltaOffsetUTF16: UInt64.max,
            deltaCharCount: 42,
            deltaIsFinal: false,
            deltaRevision: 1
        )
        XCTAssertEqual(store.lines().count, 1)
        XCTAssertTrue(store.lines()[0].contains("\(Int.max) chars"))

        // P2-2: Rapid background-thread posts must arrive in strict FIFO order (delta #1 then delta.final #2).
        let bgExpectation = expectation(description: "Background FIFO delivery")
        DispatchQueue.global(qos: .userInitiated).async {
            center.post(
                name: .goatLiveThreadDidChange,
                object: nil,
                userInfo: [
                    "environmentId": "env-bg",
                    "rawThreadId": "thr-fifo",
                    "deltaItemId": "msg-fifo",
                    "deltaOffsetUtf16": UInt64(0),
                    "deltaText": "hello",
                    "deltaIsFinal": false,
                    "deltaRevision": UInt64(1),
                ]
            )
            center.post(
                name: .goatLiveThreadDidChange,
                object: nil,
                userInfo: [
                    "environmentId": "env-bg",
                    "rawThreadId": "thr-fifo",
                    "deltaItemId": "msg-fifo",
                    "deltaOffsetUtf16": UInt64(5),
                    "deltaText": " world",
                    "deltaIsFinal": true,
                    "deltaRevision": UInt64(2),
                ]
            )
            DispatchQueue.main.async {
                bgExpectation.fulfill()
            }
        }
        await fulfillment(of: [bgExpectation], timeout: 5.0)

        let fifoLine = store.lines().first(where: { $0.contains("thr-fifo") })
        XCTAssertNotNil(fifoLine)
        XCTAssertTrue(fifoLine?.contains("last #2 delta.final") == true, "Expected final revision #2 last: \(fifoLine ?? "")")
        XCTAssertTrue(fifoLine?.contains("11 chars (final)") == true, "Expected 11 chars final: \(fifoLine ?? "")")

        // P2-3: Localized "No reading" label matches EN and KO.
        XCTAssertEqual(UsageFormatting.noReadingLabel(locale: Locale(identifier: "en_US")), "No reading")
        XCTAssertEqual(UsageFormatting.noReadingLabel(locale: Locale(identifier: "ko_KR")), "측정값 없음")
    }
}

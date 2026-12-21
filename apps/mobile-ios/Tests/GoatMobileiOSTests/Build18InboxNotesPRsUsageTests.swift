import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 18 Lane `iOS-18C-D` red-first parity and regression suite:
/// - `B18-ILP-01`: `#6417` Inbox `from.host` origin attribution, canonical relay dedup,
///   owning-host RPC routing, and refusal of synthetic non-resumable `:remote-` approvals.
/// - `B18-ILP-03`: Real writable Notes hub RPCs (`notes.list`, `notes.read`, `notes.write`,
///   `notes.delete`, `notes.workTargets`, `notes.startWork`), conflict handling, and
///   honest read-only fallback on legacy hosts.
/// - `B18-THR-03`: PR sheets & Git linked PRs `LazyVStack` conversion and large-list stability.
/// - Usage Fleet Summary & Scoped Fleet Ledger parity (`peers`, `needsAttention`, `query_usage`
///   with `fleet: true` / `machine`, and unscoped legacy rejection).
@MainActor
final class Build18InboxNotesPRsUsageTests: XCTestCase {
    private nonisolated static let hubEnvID = "env-b18-hub"
    private nonisolated static let hubNodeID = "node-b18-hub"
    private nonisolated static let ownerEnvID = "env-b18-owner"
    private nonisolated static let ownerNodeID = "node-b18-owner"
    private nonisolated static let secondHubEnvID = "env-b18-hub2"
    private nonisolated static let secondHubNodeID = "node-b18-hub2"
    private nonisolated static let remoteOnlyNodeID = "node-b18-remote-only"
    private nonisolated static let samplePub = Data(repeating: 0x33, count: 32).base64EncodedString()

    private nonisolated static func makeUsageBucket(tokens: Int, cost: Double) -> [String: Any] {
        [
            "window": "week7d",
            "totals": ["eventCount": 10, "inputTokens": tokens / 2, "cacheReadTokens": tokens / 4, "cacheWriteTokens": 0, "outputTokens": tokens / 4, "reasoningTokens": 0, "totalTokens": tokens, "cacheHitRate": 0.5, "estimatedCostUsd": cost, "effectiveCostUsd": cost, "pricedEventCount": 10, "unpricedEventCount": 0],
            "byProvider": [["provider": "codex", "aggregate": ["totalTokens": tokens, "effectiveCostUsd": cost]]],
            "byModel": [["provider": "codex", "model": "gpt-6.1", "aggregate": ["totalTokens": tokens, "effectiveCostUsd": cost]]],
            "byDay": [["day": "2026-12-21", "provider": "codex", "sessionCount": 2, "aggregate": ["totalTokens": tokens, "effectiveCostUsd": cost]]],
            "bySession": [], "byHour": [],
        ]
    }

    override func tearDown() {
        GoatNotesOutboxStore.shared.clearAll()
        DecisionHistoryThreadLookup.resetForTesting()
        super.tearDown()
    }

    private func makeMultiHostLiveClient(
        connectOwnerDirect: Bool = true,
        connectSecondHub: Bool = false,
        scopes: [String] = ["orchestration:read", "orchestration:operate", "diagnostics:read"]
    ) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, [String: String]) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        var records: [PersistedPairedMachineRecord] = [
            PersistedPairedMachineRecord(environmentID: Self.hubEnvID, nodeID: Self.hubNodeID, displayName: "Home Hub", remoteNoisePubB64: Self.samplePub, relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si", routeKindRaw: ConnectionRouteKind.penRelay.rawValue),
        ]
        if connectOwnerDirect {
            records.append(PersistedPairedMachineRecord(environmentID: Self.ownerEnvID, nodeID: Self.ownerNodeID, displayName: "Studio Direct", remoteNoisePubB64: Self.samplePub, relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si", routeKindRaw: ConnectionRouteKind.penRelay.rawValue))
        }
        if connectSecondHub {
            records.append(PersistedPairedMachineRecord(environmentID: Self.secondHubEnvID, nodeID: Self.secondHubNodeID, displayName: "Backup Hub", remoteNoisePubB64: Self.samplePub, relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si", routeKindRaw: ConnectionRouteKind.penRelay.rawValue))
        }
        store.savePairedMachines(records)
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        var socketsByEnv: [String: String] = [:]
        var changes: [NativeClientChange] = []
        for record in records {
            let sockID = bridge.openedSockets.first(where: { $0.nodeID == record.nodeID })?.socketID
                ?? "sock-\(record.environmentID)"
            socketsByEnv[record.environmentID] = sockID
            changes.append(.socketStateChanged(
                environmentID: record.environmentID,
                socketID: sockID,
                state: "connected",
                detail: nil
            ))
        }
        bridge.triggerWake(with: NativeChangeBatch(changes: changes, hasMore: false))
        await client.waitForDrainIdle()

        for record in records {
            let sockID = socketsByEnv[record.environmentID] ?? "sock-\(record.environmentID)"
            bridge.emitInboundFrame(
                environmentID: record.environmentID,
                socketID: sockID,
                rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                    "type": "phone_hello",
                    "environmentId": record.environmentID,
                    "nodeId": record.nodeID,
                    "label": record.displayName,
                    "trustLevel": "owner",
                    "platform": "darwin",
                    "scopes": scopes,
                ])
            )
        }
        await client.waitForDrainIdle()
        return (client, bridge, socketsByEnv)
    }

    // MARK: - B18-ILP-01: #6417 Inbox `from.host` + Canonical Relay Dedup

    func testB18ILP01InboxFromHostOriginAttributionAndDirectOwnerRouting() async throws {
        let (client, bridge, sockets) = try await makeMultiHostLiveClient(connectOwnerDirect: true)
        let hubSocket = try XCTUnwrap(sockets[Self.hubEnvID])

        // Hub relays a durable decision carrying `from.host` (no `machine` object), matching RN #6417.
        let relayedDecision: [String: Any] = [
            "id": "dec-ship-42",
            "source": "decision",
            "kind": "decision",
            "status": "open",
            "title": "Ship release train?",
            "context": "All gates green on Studio Direct.",
            "from": [
                "host": Self.ownerNodeID,
                "threadId": "thr-release",
                "threadTitle": "Release Train",
            ],
            "options": [
                ["id": "ship", "label": "Ship now"],
                ["id": "hold", "label": "Hold"],
            ],
            "recommended": "ship",
            "createdAt": "2026-12-21T09:00:00Z",
        ]
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "inbox",
                "items": [relayedDecision],
            ])
        )
        await client.waitForDrainIdle()

        let hubItems = client.frames.liveInboxItems(environmentID: Self.hubEnvID)
        let item = try XCTUnwrap(hubItems.first(where: { $0.id == "dec-ship-42" }))
        // Must attribute to the canonical directly-paired owner environment, NOT the relaying hub.
        XCTAssertEqual(item.machineID, Self.ownerEnvID)
        XCTAssertEqual(item.threadID, HostScopedThreadID.format(environmentID: Self.ownerEnvID, threadID: "thr-release"))

        // Action routing must target the directly connected canonical owning host (no hub relay wrapper needed).
        let target = try client.resolveInboxRPCTarget(decisionID: "dec-ship-42")
        XCTAssertEqual(target.environmentID, Self.ownerEnvID)
        XCTAssertEqual(target.rawThreadID, "thr-release")
        XCTAssertNil(target.remoteMachineWire)

        // Now test a `from.host` that is NOT directly paired: must attribute to remote node and route via hub with `machine`.
        let indirectDecision: [String: Any] = [
            "id": "dec-remote-only-9",
            "source": "decision",
            "kind": "decision",
            "status": "open",
            "title": "Restart remote worker?",
            "from": [
                "host": Self.remoteOnlyNodeID,
                "threadId": "thr-worker-9",
                "threadTitle": "Linux Worker",
            ],
            "options": [["id": "restart", "label": "Restart"]],
            "createdAt": "2026-12-21T09:05:00Z",
        ]
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "inbox",
                "items": [relayedDecision, indirectDecision],
            ])
        )
        await client.waitForDrainIdle()

        let remoteItem = try XCTUnwrap(
            client.frames.liveInboxItems(environmentID: Self.hubEnvID).first(where: { $0.id == "dec-remote-only-9" })
        )
        XCTAssertEqual(remoteItem.machineID, Self.remoteOnlyNodeID)
        // P1-3: Non-directly-paired remote items encode hub-scoped `goat2-remote:<node>:<raw>` thread IDs.
        XCTAssertEqual(
            remoteItem.threadID,
            HostScopedThreadID.format(
                environmentID: Self.hubEnvID,
                threadID: inboxEncodeRemoteMachineThreadID(nodeID: Self.remoteOnlyNodeID, rawThreadID: "thr-worker-9")
            )
        )
        let remoteTarget = try client.resolveInboxRPCTarget(decisionID: "dec-remote-only-9")
        XCTAssertEqual(remoteTarget.environmentID, Self.hubEnvID)
        XCTAssertEqual(remoteTarget.rawThreadID, "thr-worker-9")
        XCTAssertEqual(remoteTarget.remoteMachineWire?["nodeId"] as? String, Self.remoteOnlyNodeID)
        // C-Gate R2 P1: `InboxViewModel.resolveThreadOpen` must route `goat2-remote:` via hub transport, not raw nodeID.
        XCTAssertEqual(InboxViewModel().resolveThreadOpen(for: remoteItem, in: nil), .resolved(threadID: remoteItem.threadID, machineID: Self.hubEnvID))
        // P1-2: `from.environmentId` alone must NOT be misclassified as a remote host.
        XCTAssertNil(inboxExtractRemoteHost(fromObj: ["environmentId": "other-env-id", "threadId": "thr-local"], machineObj: nil, environmentID: Self.hubEnvID).remoteHost)
    }

    func testB18ILP01CanonicalRelayDedupDirectBeatsHubAndMultiHubDeterministic() {
        let machines = [
            MachineSummary(id: Self.hubEnvID, name: "Home Hub", transportLabel: "Pen", status: .online, activeThreadCount: 1),
            MachineSummary(id: Self.ownerEnvID, name: "Studio Direct", transportLabel: "LAN", status: .online, activeThreadCount: 1),
            MachineSummary(id: Self.secondHubEnvID, name: "Backup Hub", transportLabel: "Pen", status: .online, activeThreadCount: 1),
        ]

        // 1. Direct owner emits two live requests on `thr-1`; Hub also forwards a synthesized `:remote-` card projection for `thr-1`.
        let directApproval = InboxDecisionItem(
            id: "pending:thr-1:req-live-1",
            threadID: "\(Self.ownerEnvID)::thr-1",
            kind: .approval,
            title: "Run cargo test",
            summary: "Live approval",
            requiresBiometricApproval: false,
            machineID: Self.ownerEnvID,
            canOperate: true,
            createdAt: Date(timeIntervalSince1970: 1_700_000_001)
        )
        let directQuestion = InboxDecisionItem(
            id: "pending:thr-1:req-live-2",
            threadID: "\(Self.ownerEnvID)::thr-1",
            kind: .userInput,
            title: "Pick target",
            summary: "Live question",
            requiresBiometricApproval: false,
            machineID: Self.ownerEnvID,
            canOperate: true,
            createdAt: Date(timeIntervalSince1970: 1_700_000_002)
        )
        let hubSynthetic = InboxDecisionItem(
            id: "pending:thr-1:remote-node-b18-owner-approval",
            threadID: "\(Self.ownerEnvID)::thr-1",
            kind: .approval,
            title: "Run cargo test",
            summary: "Synthesized remote card",
            requiresBiometricApproval: false,
            machineID: Self.ownerEnvID,
            canOperate: false,
            createdAt: Date(timeIntervalSince1970: 1_700_000_001)
        )

        let live = inboxLiveItems([hubSynthetic, directApproval, directQuestion], machines: machines)
        XCTAssertEqual(Set(live.map(\.id)), Set([directApproval.id, directQuestion.id]))
        XCTAssertEqual(inboxNeedsYouCount(items: [hubSynthetic, directApproval, directQuestion], machines: machines), 2)

        // 2. Two Hubs both relay the SAME remote-only owner's thread (`thr-9`) with different relay IDs.
        let hubARelay = InboxDecisionItem(
            id: "pending:thr-9:remote-\(Self.remoteOnlyNodeID)-approval",
            threadID: "\(Self.remoteOnlyNodeID)::thr-9",
            kind: .approval,
            title: "Remote approval",
            summary: "Via Hub A",
            requiresBiometricApproval: false,
            machineID: Self.remoteOnlyNodeID,
            canOperate: false,
            createdAt: Date(timeIntervalSince1970: 1_700_000_010)
        )
        let hubBRelay = InboxDecisionItem(
            id: "pending:thr-9:remote-\(Self.remoteOnlyNodeID)-approval-hub2",
            threadID: "\(Self.remoteOnlyNodeID)::thr-9",
            kind: .approval,
            title: "Remote approval",
            summary: "Via Hub B",
            requiresBiometricApproval: false,
            machineID: Self.remoteOnlyNodeID,
            canOperate: false,
            createdAt: Date(timeIntervalSince1970: 1_700_000_010)
        )
        let forward = inboxLiveItems([hubARelay, hubBRelay], machines: machines)
        let reverse = inboxLiveItems([hubBRelay, hubARelay], machines: machines)
        XCTAssertEqual(forward.count, 1)
        XCTAssertEqual(reverse.count, 1)
        XCTAssertEqual(forward.first?.id, reverse.first?.id, "Multi-Hub relay dedup must be deterministic regardless of arrival order")

        // 3. P1-1: Hub-relayed durable decision on a remote-only thread must NOT drop a synthesized
        // pending approval on that same remote thread (only direct owner live items supersede synthesized cards).
        let remoteEncodedThread = HostScopedThreadID.format(
            environmentID: Self.hubEnvID,
            threadID: inboxEncodeRemoteMachineThreadID(nodeID: Self.remoteOnlyNodeID, rawThreadID: "thr-9")
        )
        let hubRelayedDecision = InboxDecisionItem(
            id: "dec-remote-durable",
            threadID: remoteEncodedThread,
            kind: .decision,
            title: "Choose deploy mode",
            summary: "Durable relayed decision",
            requiresBiometricApproval: false,
            machineID: Self.remoteOnlyNodeID,
            canOperate: true,
            createdAt: Date(timeIntervalSince1970: 1_700_000_011)
        )
        let hubSynthesizedOnRemote = InboxDecisionItem(
            id: "pending:thr-9:remote-\(Self.remoteOnlyNodeID)-approval",
            threadID: remoteEncodedThread,
            kind: .approval,
            title: "Approve command",
            summary: "Synthesized pending approval",
            requiresBiometricApproval: false,
            machineID: Self.remoteOnlyNodeID,
            canOperate: false,
            createdAt: Date(timeIntervalSince1970: 1_700_000_012)
        )
        let combinedRemote = inboxLiveItems([hubRelayedDecision, hubSynthesizedOnRemote], machines: machines)
        XCTAssertEqual(Set(combinedRemote.map(\.id)), Set([hubRelayedDecision.id, hubSynthesizedOnRemote.id]))
    }

    func testB18ILP01RefusesSyntheticNonResumableRemoteApprovalSubmission() async throws {
        let (client, bridge, sockets) = try await makeMultiHostLiveClient(connectOwnerDirect: false)
        let hubSocket = try XCTUnwrap(sockets[Self.hubEnvID])

        let truncatedRemote: [String: Any] = [
            "id": "pending:thr-remote-7:remote-node-b18-remote-only-approval",
            "source": "pending_request",
            "kind": "approval",
            "status": "open",
            "truncated": true,
            "title": "Run shell command",
            "machine": ["nodeId": Self.remoteOnlyNodeID, "name": "Linux Peer"],
            "from": ["threadId": "thr-remote-7", "threadTitle": "Remote Build"],
            "createdAt": "2026-12-21T09:10:00Z",
        ]
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "inbox",
                "items": [truncatedRemote],
            ])
        )
        await client.waitForDrainIdle()

        let item = try XCTUnwrap(client.frames.liveInboxItems(environmentID: Self.hubEnvID).first)
        XCTAssertFalse(item.canOperate, "Truncated Hub-forwarded remote approval without requestId must not be directly operable")

        do {
            _ = try client.resolveInboxRPCTarget(decisionID: item.id)
            XCTFail("Expected resolveInboxRPCTarget to refuse synthetic Hub-forwarded remote approval without authoritative requestId")
        } catch {
            XCTAssertFalse(error.localizedDescription.isEmpty)
        }

        // P0-4: Non-operable clamped/truncated item WITHOUT `:remote-` must also be refused.
        let clampedLocal: [String: Any] = [
            "id": "pending:thr-local-clamped:req-99",
            "source": "pending_request",
            "kind": "approval",
            "status": "open",
            "clamped": true,
            "pending": ["threadId": "thr-local-clamped", "requestId": "req-99", "kind": "approval"],
            "title": "Clamped approval",
            "from": ["threadId": "thr-local-clamped"],
            "createdAt": "2026-12-21T09:12:00Z",
        ]
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "inbox",
                "items": [clampedLocal],
            ])
        )
        await client.waitForDrainIdle()
        do {
            _ = try client.resolveInboxRPCTarget(decisionID: "pending:thr-local-clamped:req-99")
            XCTFail("Expected resolveInboxRPCTarget to refuse non-operable clamped item")
        } catch {
            XCTAssertFalse(error.localizedDescription.isEmpty)
        }
    }

    // MARK: - B18-ILP-03: Real Writable Notes Hub RPCs

    func testB18ILP03WritableNotesHubCRUDListReadWriteConflictDeleteAndViewModel() async throws {
        let (client, bridge, _) = try await makeMultiHostLiveClient(connectOwnerDirect: false)

        final class NotesServerState: @unchecked Sendable {
            let lock = NSLock()
            var docs: [String: [String: Any]] = [
                "standup.md": [
                    "path": "standup.md",
                    "folder": NSNull(),
                    "title": "Weekly Standup",
                    "preview": "Ship Build 18",
                    "status": "doing",
                    "pinned": true,
                    "revision": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "updatedAt": "2026-12-21T08:00:00Z",
                    "size": 32,
                    "body": "# Weekly Standup\n\nShip Build 18",
                    "threads": [],
                ],
            ]
            var deletedPaths: [String] = []
        }
        let server = NotesServerState()

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "notes.list":
                let items = server.lock.withLock { Array(server.docs.values) }
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "notes": items,
                    "folders": ["work"],
                    "truncated": false,
                ]), nil)
            case "notes.read":
                let path = params["path"] as? String ?? ""
                if let doc = server.lock.withLock({ server.docs[path] }) {
                    return (true, LiveGoatCoreClientProjections.encodeJSON(doc), nil)
                }
                return (false, nil, "Note not found")
            case "notes.write":
                let path = params["path"] as? String ?? ""
                let body = params["body"] as? String ?? ""
                let status = params["status"] as? String ?? "idea"
                let baseRev = params["baseRevision"] as? String
                return server.lock.withLock {
                    if let existing = server.docs[path] {
                        let currentRev = existing["revision"] as? String
                        if baseRev != currentRev {
                            return (true, LiveGoatCoreClientProjections.encodeJSON([
                                "_tag": "NoteConflictError",
                                "path": path,
                                "message": "Note changed on hub",
                                "current": existing,
                            ]), nil)
                        }
                    }
                    let nextRev = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                    let saved: [String: Any] = [
                        "path": path,
                        "folder": path.contains("/") ? String(path.split(separator: "/").first ?? "") : NSNull(),
                        "title": GoatNoteDocument.defaultTitle(forPath: path),
                        "preview": String(body.prefix(100)),
                        "status": status,
                        "pinned": (server.docs[path]?["pinned"] as? Bool) ?? false,
                        "revision": nextRev,
                        "updatedAt": "2026-12-21T09:00:00Z",
                        "size": body.utf8.count,
                        "body": body,
                        "threads": [],
                    ]
                    server.docs[path] = saved
                    return (true, LiveGoatCoreClientProjections.encodeJSON(saved), nil)
                }
            case "notes.delete":
                let path = params["path"] as? String ?? ""
                let baseRev = params["baseRevision"] as? String ?? ""
                if baseRev.isEmpty {
                    return (false, nil, "baseRevision is required")
                }
                server.lock.withLock {
                    server.docs.removeValue(forKey: path)
                    server.deletedPaths.append(path)
                }
                return (true, LiveGoatCoreClientProjections.encodeJSON(["path": path]), nil)
            case "notes.startWork":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "_tag": "NoteError",
                    "reason": "launch_ambiguous",
                    "message": "Remote launch outcome is unknown; check host threads first.",
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        // 1. List via real `notes_list` unlocks per-hub writability without colliding with `wire_map.rs` Bot Notes.
        let feed = try await client.loadNotesFeed(environmentID: Self.hubEnvID)
        XCTAssertTrue(feed.canEdit, "Hub answering notes_list with operate scope must unlock canEdit")
        XCTAssertTrue(client.canEditNotes(environmentID: Self.hubEnvID))
        // P0-2: Per-hub isolation — an unconfirmed / legacy sibling hub stays read-only.
        XCTAssertFalse(client.canEditNotes(environmentID: Self.ownerEnvID))
        let readOnlyHubVM = NoteDetailViewModel(environmentID: Self.ownerEnvID, path: "standup.md", client: client)
        XCTAssertFalse(readOnlyHubVM.canEdit, "Hub A writability must never leak onto read-only Hub B")
        let hubs = NotesRouteScreen.makeHubs(
            from: [
                MachineSummary(id: Self.hubEnvID, name: "Home Hub", transportLabel: "Pen", status: .online, activeThreadCount: 0),
                MachineSummary(id: Self.ownerEnvID, name: "Legacy Hub", transportLabel: "Pen", status: .online, activeThreadCount: 0),
            ],
            client: client
        )
        XCTAssertEqual(hubs.first(where: { $0.id == Self.hubEnvID })?.canEdit, true)
        XCTAssertEqual(hubs.first(where: { $0.id == Self.ownerEnvID })?.canEdit, false)
        XCTAssertEqual(feed.notes.count, 1)
        XCTAssertEqual(feed.notes.first?.title, "Weekly Standup")
        XCTAssertEqual(feed.notes.first?.pinned, true)

        // 2. Create a new note via `notes.write` (baseRevision: null).
        let createOutcome = try await client.writeNote(
            environmentID: Self.hubEnvID,
            path: "work/b18.md",
            body: "# Build 18\nNotes are live.",
            status: .idea,
            baseRevision: nil
        )
        guard case .saved(let createdDoc) = createOutcome else {
            return XCTFail("Expected .saved on create, got \(createOutcome)")
        }
        XCTAssertEqual(createdDoc.path, "work/b18.md")
        XCTAssertEqual(createdDoc.revision, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")

        // 3. Stale revision returns `.conflict(current:)` with hub document.
        let conflictOutcome = try await client.writeNote(
            environmentID: Self.hubEnvID,
            path: "work/b18.md",
            body: "# Stale edit",
            status: .doing,
            baseRevision: "0000000000000000000000000000000000000000000000000000000000000000"
        )
        guard case .conflict(let current) = conflictOutcome else {
            return XCTFail("Expected .conflict on stale baseRevision, got \(conflictOutcome)")
        }
        XCTAssertEqual(current.body, "# Build 18\nNotes are live.")

        // 4. Delete via `notes.delete` succeeds cleanly.
        try await client.deleteNote(
            environmentID: Self.hubEnvID,
            path: "work/b18.md",
            baseRevision: createdDoc.revision
        )
        XCTAssertEqual(server.lock.withLock { server.deletedPaths }, ["work/b18.md"])

        // 5. P1-4: `notes_start_work` returning `NoteError(launch_ambiguous)` must throw immediately without falling through to `start_thread`.
        do {
            _ = try await client.startWorkFromNote(
                environmentID: Self.hubEnvID,
                path: "standup.md",
                targetEnvironmentID: Self.hubEnvID,
                projectID: "proj-1",
                modelID: nil,
                clientRequestID: "req-ambiguous-1"
            )
            XCTFail("Expected launch_ambiguous NoteError to throw")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Remote launch outcome is unknown"))
        }
        XCTAssertFalse(bridge.recordedRPCs.contains(where: { $0.method == "start_thread" }))

        // 6. Build 19 canonical Notes RPCs use dot-separated `notes.*` names (`notes.list/read/write/delete/startWork`).
        let legacyUnderscoreNotesMethods = Set(["notes_list", "notes_read", "notes_write", "notes_delete", "notes_start_work"])
        XCTAssertTrue(
            bridge.recordedRPCs.allSatisfy { !legacyUnderscoreNotesMethods.contains($0.method) },
            "Standalone Notes RPCs must use canonical dot-separated notes.* methods"
        )

        // 7. P2-2: PreviewGoatCoreClient.writeNote with baseRevision == nil refuses existing paths with `.conflict`.
        let preview = PreviewGoatCoreClient()
        let createExisting = try await preview.writeNote(
            environmentID: "studio",
            path: "standup.md",
            body: "Overwrite attempt",
            status: .idea,
            baseRevision: nil
        )
        guard case .conflict = createExisting else {
            return XCTFail("Expected .conflict when creating over an existing note with baseRevision == nil")
        }

        // 8. NoteDetailViewModel end-to-end load -> edit -> save -> delete state transitions.
        let vm = NoteDetailViewModel(environmentID: Self.hubEnvID, path: "standup.md", client: client)
        await vm.load()
        XCTAssertTrue(vm.canEdit)
        XCTAssertEqual(vm.status, .doing)
        vm.body = "# Weekly Standup\n\nUpdated from iOS"
        vm.status = .done
        let saved = await vm.save()
        XCTAssertTrue(saved)
        XCTAssertEqual(vm.status, .done)
        XCTAssertFalse(vm.isDirty)
        let deleted = await vm.delete()
        XCTAssertTrue(deleted)
    }

    // MARK: - B18-THR-03: PR Sheets LazyVStack + Large-List Stability

    func testB18THR03PRSheetsUseLazyVStackAndScaleCleanly() throws {
        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // mobile-ios
        let threadPRsSource = try String(
            contentsOf: repoRoot.appendingPathComponent("Sources/Features/PRs/ThreadPullRequestsSheetView.swift"),
            encoding: .utf8
        )
        let prFilesSource = try String(
            contentsOf: repoRoot.appendingPathComponent("Sources/Features/PRs/PullRequestFilesSheetView.swift"),
            encoding: .utf8
        )
        let gitOverviewPRsSource = try String(
            contentsOf: repoRoot.appendingPathComponent("Sources/Features/Git/GitOverviewLinkedPullRequestsSection.swift"),
            encoding: .utf8
        )

        XCTAssertTrue(
            threadPRsSource.contains("LazyVStack(alignment: .leading, spacing: 0)"),
            "ThreadPullRequestsContentView must use LazyVStack for linked PR rows to avoid +30MB soak spikes"
        )
        XCTAssertTrue(
            prFilesSource.contains("LazyVStack(alignment: .leading, spacing: 0)"),
            "PullRequestFilesSheetContentView must use LazyVStack for changed file lists"
        )
        XCTAssertTrue(
            gitOverviewPRsSource.contains("LazyVStack(spacing: 0)"),
            "GitOverviewLinkedPullRequestsSection must use LazyVStack for linked PR rows"
        )

        // Verify large-list row projection & collapse/hide-tests behavior on 1,500 git-sorted files.
        let files: [DiffFileDetail] = (0..<1_500).map { idx in
            let isTest = (idx % 5 == 0)
            let dir = "Sources/Dir\(idx / 150)"
            let name = isTest ? "File\(idx)Tests.swift" : "File\(idx).swift"
            return DiffFileDetail(
                summary: DiffFileSummaryItem(
                    path: "\(dir)/\(name)",
                    oldPath: nil,
                    status: .modified,
                    additions: 3,
                    deletions: 1,
                    isBinary: false
                ),
                hunks: []
            )
        }
        let lazyRows = PullRequestFilesSheetContentView.buildLazyRows(
            files: files,
            hideTestFiles: true,
            collapsedDirectories: ["Sources/Dir0"]
        )
        // 1,500 files -> 300 test files hidden -> 1,200 visible across 10 contiguous dirs (120 per dir).
        // Collapsing Dir0 hides its 120 file rows while keeping all 10 directory header rows: 10 + 9*120 = 1,090.
        XCTAssertEqual(lazyRows.count, 1_090)
        XCTAssertEqual(Set(lazyRows.map(\.id)).count, 1_090, "Every flattened LazyVStack row must have a unique stable ID")
        XCTAssertTrue(lazyRows.contains(.directory(groupIndex: 0, directory: "Sources/Dir0", collapsed: true)))
        XCTAssertFalse(lazyRows.contains(where: {
            if case .file(let detail) = $0 { return detail.summary.path.hasPrefix("Sources/Dir0/") }
            return false
        }))

        // Also verify non-contiguous interleaved directory runs still produce 100% unique SwiftUI IDs.
        let interleavedFiles: [DiffFileDetail] = [
            DiffFileDetail(summary: DiffFileSummaryItem(path: "Sources/A/One.swift", status: .modified, additions: 1, deletions: 0), hunks: []),
            DiffFileDetail(summary: DiffFileSummaryItem(path: "Sources/B/Two.swift", status: .modified, additions: 1, deletions: 0), hunks: []),
            DiffFileDetail(summary: DiffFileSummaryItem(path: "Sources/A/Three.swift", status: .modified, additions: 1, deletions: 0), hunks: []),
        ]
        let interleavedRows = PullRequestFilesSheetContentView.buildLazyRows(
            files: interleavedFiles,
            hideTestFiles: false,
            collapsedDirectories: []
        )
        XCTAssertEqual(interleavedRows.count, 6)
        XCTAssertEqual(Set(interleavedRows.map(\.id)).count, 6, "Non-contiguous directory groups must never produce duplicate ForEach IDs")

        // P1-5: Duplicate file paths are deduplicated cleanly in `buildLazyRows`.
        let duplicatedFiles: [DiffFileDetail] = [
            DiffFileDetail(summary: DiffFileSummaryItem(path: "Sources/A/One.swift", status: .modified, additions: 1, deletions: 0), hunks: []),
            DiffFileDetail(summary: DiffFileSummaryItem(path: "Sources/A/One.swift", status: .modified, additions: 1, deletions: 0), hunks: []),
        ]
        let dedupRows = PullRequestFilesSheetContentView.buildLazyRows(
            files: duplicatedFiles,
            hideTestFiles: false,
            collapsedDirectories: []
        )
        XCTAssertEqual(dedupRows.count, 2, "Duplicate file paths must collapse to 1 directory header + 1 file row")
    }

    // MARK: - Usage Fleet Summary / Scoped Ledger Parity

    func testB18UsageFleetOverviewAndScopedLedgerParity() async throws {
        let (client, bridge, sockets) = try await makeMultiHostLiveClient(connectOwnerDirect: false)
        let hubSocket = try XCTUnwrap(sockets[Self.hubEnvID])

        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "fleet",
                "snapshot": [
                    "machines": [
                        ["penNodeId": Self.hubNodeID, "status": ["machine": ["nodeId": Self.hubNodeID, "name": "Home Hub"], "state": "online", "enabled": true, "link": ["connected": true]]],
                        ["penNodeId": "node-mini", "status": ["machine": ["nodeId": "node-mini", "name": "Mac mini"], "state": "online", "enabled": true, "link": ["connected": true]]],
                        ["penNodeId": "node-linux", "status": ["machine": ["nodeId": "node-linux", "name": "Linux Box"], "state": "offline", "enabled": true, "link": ["connected": false]]],
                    ],
                ],
            ])
        )
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "inbox",
                "items": [[
                    "id": "pending:thr-hub-1:req-1", "source": "pending_request", "kind": "approval",
                    "status": "open", "title": "Approve build",
                    "pending": ["threadId": "thr-hub-1", "requestId": "req-1", "kind": "approval"],
                    "from": ["threadId": "thr-hub-1"], "createdAt": "2026-12-21T09:00:00Z",
                ]],
            ])
        )
        await client.waitForDrainIdle()

        bridge.rpcResponder = { method, paramsJSON in
            guard method == "query_usage" else { return (true, "{}", nil) }
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            if (params["fleet"] as? Bool) == true {
                let fleetBucket = Self.makeUsageBucket(tokens: 350_000, cost: 5.50)
                let hubTotals: [String: Any] = ["eventCount": 10, "inputTokens": 75_000, "cacheReadTokens": 37_500, "cacheWriteTokens": 0, "outputTokens": 37_500, "reasoningTokens": 0, "totalTokens": 150_000, "cacheHitRate": 0.5, "estimatedCostUsd": 2.50, "effectiveCostUsd": 2.50, "pricedEventCount": 10, "unpricedEventCount": 0]
                let miniTotals: [String: Any] = ["eventCount": 10, "inputTokens": 100_000, "cacheReadTokens": 50_000, "cacheWriteTokens": 0, "outputTokens": 50_000, "reasoningTokens": 0, "totalTokens": 200_000, "cacheHitRate": 0.5, "estimatedCostUsd": 3.00, "effectiveCostUsd": 3.00, "pricedEventCount": 10, "unpricedEventCount": 0]
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "usageLedger": ["generatedAt": "2026-12-21T09:15:00Z", "today": fleetBucket, "week7d": fleetBucket, "month30d": fleetBucket, "all": fleetBucket],
                    "usageLedgerScope": [
                        "omittedMachines": 0,
                        "machines": [
                            ["machine": ["nodeId": Self.hubNodeID, "name": "Home Hub"], "status": "reporting", "totals": ["today": hubTotals, "week7d": hubTotals, "month30d": hubTotals, "all": hubTotals]],
                            ["machine": ["nodeId": "node-mini", "name": "Mac mini"], "status": "reporting", "totals": ["today": miniTotals, "week7d": miniTotals, "month30d": miniTotals, "all": miniTotals]],
                            ["machine": ["nodeId": "node-linux", "name": "Linux Box"], "status": "offline"],
                        ],
                    ],
                ]), nil)
            }
            let localBucket = Self.makeUsageBucket(tokens: 150_000, cost: 2.50)
            return (true, LiveGoatCoreClientProjections.encodeJSON([
                "usageLedger": ["generatedAt": "2026-12-21T09:15:00Z", "today": localBucket, "week7d": localBucket, "month30d": localBucket, "all": localBucket],
            ]), nil)
        }

        let service = ClientUsageService(client: client)
        let window = UsageWindow(sinceDay: "2026-12-15", untilDay: "2026-12-21", timeZone: "UTC", resolution: "day")
        let snapshot = try await service.loadUsage(window: window, forceRefresh: true)

        XCTAssertEqual(Set(snapshot.peers.map(\.id)), Set(["node-mini", "node-linux"]))
        XCTAssertEqual(snapshot.fleetLedgerStatus, .ready)
        XCTAssertEqual(snapshot.fleetTotals?.totalTokens, 350_000)
        XCTAssertEqual(snapshot.fleetTotals?.costUsd ?? 0, 5.50, accuracy: 0.001)
        XCTAssertEqual(snapshot.fleetLedgerMachines.count, 3)
        XCTAssertEqual(snapshot.fleetLedgerMachines.first(where: { $0.id == Self.hubEnvID })?.totals?.totalTokens, 150_000, "Paired Hub nodeId must normalize to environmentID in fleetLedgerMachines")
        XCTAssertEqual(snapshot.fleetLedgerMachines.first(where: { $0.id == "node-mini" })?.totals?.totalTokens, 200_000)
        XCTAssertEqual(snapshot.fleetLedgerMachines.first(where: { $0.id == "node-linux" })?.status, .offline)
        // C-Gate R2 P1: tapping the normalized paired Hub row in "By machine" selects the local environment cleanly.
        let usageVM = UsageViewModel(initialSnapshot: snapshot)
        usageVM.selectPeer(UsagePeer(id: Self.hubEnvID, name: "Home Hub", viaEnvironmentID: "", online: true))
        XCTAssertNil(usageVM.selectedPeer)
        XCTAssertEqual(usageVM.selectedEnvironmentIDs, [Self.hubEnvID])

        let hubFleetMachine = try XCTUnwrap(snapshot.fleetMachines.first(where: { $0.id == Self.hubEnvID }))
        XCTAssertEqual(hubFleetMachine.needsAttention, 1, "Fleet overview machine must carry real live inbox needsAttention count")

        // Verify legacy host returning unscoped usageLedger without `usageLedgerScope` is rejected as `.unsupported`.
        bridge.rpcResponder = { method, _ in
            guard method == "query_usage" else { return (true, "{}", nil) }
            let localBucket = Self.makeUsageBucket(tokens: 150_000, cost: 2.50)
            return (true, LiveGoatCoreClientProjections.encodeJSON([
                "usageLedger": [
                    "generatedAt": "2026-12-21T09:15:00Z",
                    "today": localBucket, "week7d": localBucket, "month30d": localBucket, "all": localBucket,
                ],
            ]), nil)
        }
        let legacySnapshot = try await service.loadUsage(window: window, forceRefresh: true)
        XCTAssertEqual(legacySnapshot.fleetLedgerStatus, .unsupported)
        XCTAssertNil(legacySnapshot.fleetTotals, "Unscoped legacy usageLedger must never masquerade as fleet totals")

        // P0-5: `queryPeerUsageLedger` with `status: "unreachable"` or `"unsupported"` must NOT emit a zeroed `.ready` record.
        bridge.rpcResponder = { method, _ in
            guard method == "query_usage" else { return (true, "{}", nil) }
            let emptyBucket = Self.makeUsageBucket(tokens: 0, cost: 0)
            return (true, LiveGoatCoreClientProjections.encodeJSON([
                "usageLedger": [
                    "generatedAt": "2026-12-21T09:15:00Z",
                    "today": emptyBucket, "week7d": emptyBucket, "month30d": emptyBucket, "all": emptyBucket,
                ],
                "usageLedgerScope": [
                    "omittedMachines": 0,
                    "machines": [
                        ["machine": ["nodeId": "node-mini", "name": "Mac mini"], "status": "unreachable"],
                    ],
                ],
            ]), nil)
        }
        let miniPeer = UsagePeer(id: "node-mini", name: "Mac mini", viaEnvironmentID: Self.hubEnvID, online: true)
        let unreachableResult = await service.loadPeerUsage(peer: miniPeer, window: window, forceRefresh: true)
        XCTAssertEqual(unreachableResult, .unreachable)

        // P1-6: Missing `quarter90d` totals in `usageLedgerScope` must NOT fall back to `all`.
        let ninetyDayWindow = UsageWindow(sinceDay: "2026-09-23", untilDay: "2026-12-21", timeZone: "UTC", resolution: "day")
        let scopeWithout90d: [String: Any] = [
            "machines": [[
                "machine": ["nodeId": "node-mini", "name": "Mac mini"],
                "status": "reporting",
                "totals": ["all": ["totalTokens": 999_999, "effectiveCostUsd": 99.0]],
            ]],
        ]
        let parsed90d = LiveGoatCoreClient.parseUsageLedgerScopeMachines(scopeWithout90d, window: ninetyDayWindow)
        XCTAssertNil(parsed90d?.first?.totals, "Missing quarter90d totals must stay nil instead of misreporting all-time totals")
    }
}

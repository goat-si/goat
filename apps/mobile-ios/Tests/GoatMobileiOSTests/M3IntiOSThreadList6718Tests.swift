import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Regression tests for `#6718` live thread-list calls:
/// `isWoke`, `hasQueuedSend`, `markThreadRead(visitedAt:)`, `markAllThreadsRead` / `markAllInboxRead`,
/// `providerID` driver resolution, bot ownership/lineage fields, and `ThreadListActionsClient` cutover forwarding.
final class M3IntiOSThreadList6718Tests: XCTestCase {
    private func makeConnectedClient(envID: String = "env-mbp") async throws -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain, accessGroup: "test.group")
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: "node-mbp",
                displayName: "Demo Mac",
                remoteNoisePubB64: "bm9pc2VwdWI",
                relays: ["https://relay.example"],
                direct: ["100.64.0.1:443"],
                hostAddress: "100.64.0.1:443",
                routeKindRaw: "tailscale"
            ),
        ])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = bridge.openedSockets.last?.socketID ?? "pen-\(envID)-1"
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: socketID,
            rawJSON: #"{"type":"phone_hello","label":"Demo Mac"}"#
        )
        // The drain queue sends the first subscriptions just after it registers the socket.
        await client.waitForDrainIdle()
        return (client, bridge)
    }

    private func decodeJSON(_ raw: String) -> [String: Any] {
        LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
    }

    func testWokeLifecycleAndMarkThreadReadWithVisitedAtHonorHostAcceptance() async throws {
        let (client, bridge) = try await makeConnectedClient()
        let socketID = bridge.openedSockets.last?.socketID ?? "pen-env-mbp-1"
        let wokeISO = "2026-12-19T10:00:00Z"
        let wokeDate = try XCTUnwrap(ISO8601DateFormatter().date(from: wokeISO))

        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-woke-1",
                "kind": "user",
                "title": "Follow up after snooze",
                "status": "idle",
                "unread": true,
                "wokeAt": "\(wokeISO)",
                "updatedAt": "2026-12-19T09:50:00Z",
                "appliedSeq": 42,
                "cardSeq": 10
              }
            }
            """
        )

        let scopedID = "env-mbp::thr-woke-1"
        let before = try await client.loadThreadListLifecycle(threadIDs: [scopedID])
        XCTAssertTrue(before.lifecycle(for: scopedID).isWoke)
        XCTAssertEqual(
            before.lifecycle(for: scopedID).wokeAt,
            wokeDate,
            "P16M-06: ThreadListLifecycle.wokeAt must carry rec.wokeAt so Woke dismiss passes visitedAt"
        )
        XCTAssertTrue(before.calls.contains(.markRead))

        // Refused mark_read must NOT clear isWoke or unreadCount
        bridge.rpcResponder = { _, _ in (false, nil, "temporarily_unavailable") }
        do {
            try await client.markThreadRead(threadID: scopedID, visitedAt: wokeDate)
            XCTFail("Expected refused mark_read to throw")
        } catch {
            // Expected
        }
        let afterFail = try await client.loadThreadListLifecycle(threadIDs: [scopedID])
        XCTAssertTrue(afterFail.lifecycle(for: scopedID).isWoke, "Refused mark_read must preserve isWoke")

        // Accepted mark_read with visitedAt BEFORE wokeAt keeps isWoke active
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        try await client.markThreadRead(threadID: scopedID, visitedAt: wokeDate.addingTimeInterval(-60))
        let earlierVisit = try await client.loadThreadListLifecycle(threadIDs: [scopedID])
        XCTAssertTrue(earlierVisit.lifecycle(for: scopedID).isWoke, "visitedAt < wokeAt must keep isWoke true")

        // Accepted mark_read with visitedAt >= wokeAt clears isWoke and unreadCount and sends observed appliedSeq
        try await client.markThreadRead(threadID: scopedID, visitedAt: wokeDate)
        let afterRead = try await client.loadThreadListLifecycle(threadIDs: [scopedID])
        XCTAssertFalse(afterRead.lifecycle(for: scopedID).isWoke)

        let readRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "mark_read" }))
        let params = decodeJSON(readRPC.paramsJSON)
        XCTAssertEqual(params["threadId"] as? String, "thr-woke-1")
        XCTAssertEqual((params["seq"] as? NSNumber)?.uint64Value, 42)

        let snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.threads.first(where: { $0.id == scopedID })?.unreadCount, 0)
    }

    func testHasQueuedSendTracksOutboxAndHostQueueAndMarkAllReadClearsAllUnreadAndWoke() async throws {
        let (client, bridge) = try await makeConnectedClient()
        let socketID = bridge.openedSockets.last?.socketID ?? "pen-env-mbp-1"
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }

        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: """
            {
              "type": "cards_changed",
              "cards": [
                {
                  "id": "thr-queued",
                  "kind": "user",
                  "title": "Queued local send",
                  "status": "idle",
                  "settledAt": "2026-12-19T08:00:00Z",
                  "updatedAt": "2026-12-19T08:05:00Z",
                  "appliedSeq": 11,
                  "cardSeq": 1
                },
                {
                  "id": "thr-unread-1",
                  "kind": "user",
                  "title": "Unread thread",
                  "status": "idle",
                  "unread": true,
                  "updatedAt": "2026-12-19T09:00:00Z",
                  "appliedSeq": 15,
                  "cardSeq": 2
                },
                {
                  "id": "thr-woke-2",
                  "kind": "user",
                  "title": "Woke thread",
                  "status": "idle",
                  "unread": false,
                  "wokeAt": "2026-12-19T09:30:00Z",
                  "updatedAt": "2026-12-19T09:20:00Z",
                  "appliedSeq": 22,
                  "cardSeq": 3
                }
              ]
            }
            """
        )

        _ = try bridge.enqueueOutbox(
            entryID: "outbox-approval",
            clientRequestID: "req-appr-1",
            environmentID: "env-mbp",
            scopeID: "thr-unread-1",
            kind: .offlineApproval,
            payloadJSON: #"{"outcome":"accept"}"#,
            attachmentPaths: []
        )
        _ = try bridge.enqueueOutbox(
            entryID: "outbox-1",
            clientRequestID: "req-q-1",
            environmentID: "env-mbp",
            scopeID: "thr-queued",
            kind: .threadMessage,
            payloadJSON: #"{"text":"still queued"}"#,
            attachmentPaths: []
        )
        // This write goes straight to the bridge, so the test drops the cached "outbox is empty" answer that app code clears itself.
        bridge.triggerWake(with: NativeChangeBatch(changes: [.outboxChanged(environmentID: "env-mbp", scopeID: "")], hasMore: false))
        await client.waitForDrainIdle()

        let ids = ["env-mbp::thr-queued", "env-mbp::thr-unread-1", "env-mbp::thr-woke-2"]
        let lifeBefore = try await client.loadThreadListLifecycle(threadIDs: ids)
        XCTAssertTrue(lifeBefore.lifecycle(for: "env-mbp::thr-queued").hasQueuedSend)
        XCTAssertFalse(lifeBefore.lifecycle(for: "env-mbp::thr-queued").canSnooze, "Local queued send must disable snooze")
        XCTAssertTrue(lifeBefore.lifecycle(for: "env-mbp::thr-queued").settled)
        XCTAssertFalse(lifeBefore.lifecycle(for: "env-mbp::thr-unread-1").hasQueuedSend, ".offlineApproval must NOT set hasQueuedSend")
        XCTAssertTrue(lifeBefore.lifecycle(for: "env-mbp::thr-woke-2").isWoke)

        // Acking outbox clears hasQueuedSend
        try bridge.ackOutboxDelivered(clientRequestID: "req-q-1")
        let lifeAfterAck = try await client.loadThreadListLifecycle(threadIDs: ["env-mbp::thr-queued"])
        XCTAssertFalse(lifeAfterAck.lifecycle(for: "env-mbp::thr-queued").hasQueuedSend)

        // Mark all as read clears both unread and woke threads via mark_read RPCs
        try await client.markAllInboxRead()
        let markedThreadIDs = Set(bridge.recordedRPCs.filter { $0.method == "mark_read" }.compactMap {
            decodeJSON($0.paramsJSON)["threadId"] as? String
        })
        XCTAssertEqual(markedThreadIDs, ["thr-unread-1", "thr-woke-2"])
        let lifeAfterAll = try await client.loadThreadListLifecycle(threadIDs: ids)
        XCTAssertFalse(lifeAfterAll.lifecycle(for: "env-mbp::thr-woke-2").isWoke)
    }

    /// `mark_read_many`: one command for all threads of the host, a missing thread fails alone, an older machine gets
    /// single marks, and an answer without the per-thread result marks nothing.
    func testMarkThreadsReadSendsOneBatchReportsPartialFailureAndFallsBack() async throws {
        let (client, bridge) = try await makeConnectedClient()
        let socketID = bridge.openedSockets.last?.socketID ?? "pen-env-mbp-1"
        let ids = (1 ... 600).map { "env-mbp::thr-\($0)" }
        func sent(_ method: String) -> [[String: Any]] {
            bridge.recordedRPCs.filter { $0.method == method }.map { decodeJSON($0.paramsJSON) }
        }
        func entryCounts() -> [Int] { sent("mark_read_many").compactMap { ($0["entries"] as? [Any])?.count } }
        bridge.rpcResponder = { method, _ in (true, method == "mark_read_many" ? #"{"markReadMany":{"failed":[]}}"# : "{}", nil) }

        // The host has not said it takes the batch: single marks.
        let single = await client.markThreadsRead(threadIDs: Array(ids.prefix(3)), visitedAt: nil)
        XCTAssertTrue(single.isEmpty)
        XCTAssertEqual(sent("mark_read").count, 3)
        XCTAssertEqual(entryCounts(), [])

        bridge.emitInboundFrame(environmentID: "env-mbp", socketID: socketID, rawJSON: #"{"type":"host_status","markReadMany":true}"#)
        await client.waitForDrainIdle()
        let all = await client.markThreadsRead(threadIDs: ids, visitedAt: nil)
        XCTAssertTrue(all.isEmpty)
        XCTAssertEqual(entryCounts(), [500, 100])
        XCTAssertEqual(sent("mark_read").count, 3)

        // One thread is gone: only that one is reported.
        bridge.rpcResponder = { _, _ in
            (true, #"{"markReadMany":{"failed":[{"threadId":"thr-2","code":"not_found","reason":"thread_not_found"}]}}"#, nil)
        }
        let partial = await client.markThreadsRead(threadIDs: Array(ids.prefix(3)), visitedAt: nil)
        XCTAssertEqual(Set(partial.keys), ["env-mbp::thr-2"])

        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let unknown = await client.markThreadsRead(threadIDs: Array(ids.prefix(3)), visitedAt: nil)
        XCTAssertEqual(unknown.count, 3)

        // The outbound queue is full once: the batch goes again.
        client.markReadBackpressureRetryDelaysNs = [1_000_000]
        let beforeRetry = entryCounts().count
        let attempts = NSLock()
        nonisolated(unsafe) var calls = 0
        bridge.rpcResponder = { _, _ in
            let call = attempts.withLock { () -> Int in
                calls += 1
                return calls
            }
            return call == 1 ? (false, nil, "outbound queue full") : (true, #"{"markReadMany":{"failed":[]}}"#, nil)
        }
        let retried = await client.markThreadsRead(threadIDs: Array(ids.prefix(3)), visitedAt: nil)
        XCTAssertTrue(retried.isEmpty)
        XCTAssertEqual(entryCounts().count, beforeRetry + 2)

        // An older machine refuses the batch (the native client passes the code on, never the reason): single marks now,
        // and no further batch there.
        let batches = entryCounts().count
        bridge.rpcStructuredResponder = { method, _ -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) in
            method == "mark_read_many" ? (false, nil, "failed_precondition", "Update GOAT 2 on Studio") : (true, "{}", nil, nil)
        }
        for _ in 0 ..< 2 {
            let fallback = await client.markThreadsRead(threadIDs: Array(ids.prefix(3)), visitedAt: nil)
            XCTAssertTrue(fallback.isEmpty)
        }
        XCTAssertEqual(entryCounts().count, batches + 1)
        XCTAssertEqual(sent("mark_read").count, 9)
    }

    func testProviderDriverBackPatchAndBotOwnershipLineageFields() async throws {
        let (client, bridge) = try await makeConnectedClient()
        let socketID = bridge.openedSockets.last?.socketID ?? "pen-env-mbp-1"

        XCTAssertTrue(
            bridge.subscribedTopics.contains(where: { $0.environmentID == "env-mbp" && $0.topic == "subscribe_providers" })
        )

        // Cards arrive BEFORE providers frame: engine uses custom instanceId "codex-work"
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: """
            {
              "type": "cards_changed",
              "cards": [
                {
                  "id": "thr-user-custom-provider",
                  "kind": "user",
                  "title": "Normal thread with botId tag",
                  "botId": "bot-1",
                  "engine": { "providerInstanceId": "codex-work", "modelSelection": { "instanceId": "codex-work", "model": "gpt-5.4" } },
                  "status": "idle",
                  "updatedAt": "2026-12-19T10:00:00Z",
                  "appliedSeq": 5,
                  "cardSeq": 1
                },
                {
                  "id": "thr-bot-worker",
                  "kind": "bot",
                  "title": "Bot dispatched coding task",
                  "botId": "bot-main",
                  "botWorkKind": "coding",
                  "parent": { "threadId": "thr-parent-1", "byItemId": "item-1" },
                  "launchedBy": { "kind": "bot", "threadId": "thr-parent-1", "environmentId": null, "environmentLabel": null, "threadTitle": null },
                  "sideChatOf": "thr-main-9",
                  "engine": { "providerInstanceId": "claude-team" },
                  "status": "running",
                  "updatedAt": "2026-12-19T10:01:00Z",
                  "appliedSeq": 8,
                  "cardSeq": 2
                }
              ]
            }
            """
        )

        // Now HostFrame::Providers arrives and maps instanceIds -> drivers
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: """
            {
              "type": "providers",
              "subId": "sub-providers",
              "providers": [
                { "instanceId": "codex-work", "driver": "codex", "enabled": true },
                { "instanceId": "claude-team", "driver": "acpRegistry", "acpAgentId": "claudeAgent", "enabled": true }
              ]
            }
            """
        )

        let snap = try await client.loadWorkspaceSnapshot()
        let userRow = try XCTUnwrap(snap.threads.first(where: { $0.id == "env-mbp::thr-user-custom-provider" }))
        XCTAssertEqual(userRow.providerID, "codex", "Late providers frame must back-patch instanceId -> driver")
        XCTAssertNil(userRow.botSession, "Bare botId on kind=user must NOT set botSession=true")

        let botRow = try XCTUnwrap(snap.threads.first(where: { $0.id == "env-mbp::thr-bot-worker" }))
        XCTAssertEqual(botRow.providerID, "claudeAgent", "acpRegistry driver must resolve to acpAgentId")
        XCTAssertEqual(botRow.botSession, true)
        XCTAssertEqual(botRow.botWorkKind, "coding")
        XCTAssertEqual(botRow.launchedBy, "bot")
        XCTAssertEqual(botRow.lineageParentThreadID, "thr-parent-1")
        XCTAssertEqual(botRow.lineageRelationship, "subagent")
        XCTAssertEqual(botRow.sideChatOfThreadID, "thr-main-9")
    }

    func testLifecycleMutationsRemoteCapabilityGatingAndCutoverForwarding() async throws {
        let (client, bridge) = try await makeConnectedClient()
        let socketID = bridge.openedSockets.last?.socketID ?? "pen-env-mbp-1"
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }

        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: """
            {
              "type": "host_status",
              "subId": "sub-status",
              "remoteMarkRead": true,
              "remoteThreadCommands": true,
              "remoteDeleteArchive": false,
              "softDeleteReceipts": true
            }
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-peer-1",
                "kind": "user",
                "title": "Remote Studio Thread",
                "machine": { "nodeId": "node-studio", "name": "Mac Studio" },
                "status": "idle",
                "updatedAt": "2026-12-19T10:00:00Z",
                "appliedSeq": 77,
                "cardSeq": 1
              }
            }
            """
        )

        let remoteScoped = "node-studio::thr-peer-1"
        let snap = try await client.loadThreadListLifecycle(threadIDs: [remoteScoped])
        XCTAssertEqual(snap.softDeleteReceipts["env-mbp"], true)
        XCTAssertTrue(snap.capabilities(forMachine: "node-studio").contains(.remoteThreadCommands), "Relayed remote machineID must carry host capabilities")
        XCTAssertFalse(snap.presets(forMachine: "node-studio").isEmpty, "Relayed remote machineID must carry snooze presets")
        XCTAssertEqual(snap.lifecycle(for: remoteScoped).remoteMachineName, "Mac Studio")

        // Remote lifecycle mutations forward MachineRef { nodeId, name }
        try await client.settleThread(threadID: remoteScoped)
        let settleParams = decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "settle_thread" })?.paramsJSON))
        XCTAssertEqual((settleParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-studio")
        XCTAssertEqual((settleParams["machine"] as? [String: Any])?["name"] as? String, "Mac Studio")

        try await client.unsettleThread(threadID: remoteScoped)
        XCTAssertEqual(bridge.recordedRPCs.last?.method, "unsettle_thread")

        let future = Date().addingTimeInterval(3600)
        try await client.snoozeThread(threadID: remoteScoped, until: future)
        let snoozeParams = decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "snooze_thread" })?.paramsJSON))
        XCTAssertNotNil(LiveGoatCoreClientFrames.parseRFC3339Ms(snoozeParams["snoozedUntil"] as? String))
        XCTAssertEqual((snoozeParams["machine"] as? [String: Any])?["name"] as? String, "Mac Studio")

        try await client.unsnoozeThread(threadID: remoteScoped)
        XCTAssertEqual(bridge.recordedRPCs.last?.method, "unsnooze_thread")

        try await client.renameThread(threadID: remoteScoped, title: "Renamed Studio")
        let renameParams = decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "rename_thread" })?.paramsJSON))
        XCTAssertEqual(renameParams["title"] as? String, "Renamed Studio")

        try await client.setThreadAutoSettle(threadID: remoteScoped, enabled: false)
        let autoSettleParams = decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "set_auto_settle" })?.paramsJSON))
        XCTAssertEqual(autoSettleParams["enabled"] as? Bool, false)

        try await client.regenerateThreadTitle(threadID: remoteScoped)
        XCTAssertEqual(bridge.recordedRPCs.last?.method, "regenerate_thread_title")

        _ = try await client.setThreadPinned(threadID: remoteScoped, isPinned: true)
        let pinParams = decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "pin_thread" })?.paramsJSON))
        XCTAssertEqual((pinParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-studio")

        // Remote delete & archive fail closed when remoteDeleteArchive == false
        do {
            try await client.deleteThread(threadID: remoteScoped)
            XCTFail("Expected remote delete to fail closed without remoteDeleteArchive")
        } catch {}
        do {
            _ = try await client.setThreadArchived(threadID: remoteScoped, isArchived: true)
            XCTFail("Expected remote archive to fail closed without remoteDeleteArchive")
        } catch {}

        // Remote mark_read without observed appliedSeq fails closed
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: #"{"type":"card_changed","card":{"id":"thr-peer-noseq","kind":"user","title":"No Seq","machine":{"nodeId":"node-studio","name":"Mac Studio"},"status":"idle","updatedAt":"2026-12-19T10:00:00Z","appliedSeq":0,"cardSeq":2}}"#
        )
        do {
            try await client.markThreadRead(threadID: "node-studio::thr-peer-noseq")
            XCTFail("Expected remote mark_read with appliedSeq=0 to fail closed")
        } catch {}

        // Snooze/failure/queueHeld contract exactness
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: """
            {
              "type": "cards_changed",
              "cards": [
                {
                  "id": "thr-held-and-failed",
                  "kind": "user",
                  "title": "Held queue without latestRunCompletedAt",
                  "status": "failed",
                  "queueHeld": true,
                  "snoozedAt": "2026-12-19T09:00:00Z",
                  "snoozedUntil": "2099-01-01T00:00:00Z",
                  "updatedAt": "2026-12-19T10:00:00Z",
                  "appliedSeq": 5,
                  "cardSeq": 3
                },
                {
                  "id": "thr-snoozed-decision",
                  "kind": "user",
                  "title": "Existing decision snoozed",
                  "status": "needs_you",
                  "needsYou": { "kind": "decision" },
                  "needsYouAt": "2026-12-19T08:30:00Z",
                  "snoozedAt": "2026-12-19T09:00:00Z",
                  "snoozedUntil": "2099-01-01T00:00:00Z",
                  "updatedAt": "2026-12-19T09:00:00Z",
                  "appliedSeq": 6,
                  "cardSeq": 4
                }
              ]
            }
            """
        )
        let exact = try await client.loadThreadListLifecycle(threadIDs: ["env-mbp::thr-held-and-failed", "env-mbp::thr-snoozed-decision"])
        XCTAssertFalse(exact.lifecycle(for: "env-mbp::thr-held-and-failed").hasQueuedSend, "queueHeld must not set hasQueuedSend")
        XCTAssertFalse(exact.lifecycle(for: "env-mbp::thr-held-and-failed").raisedHandWhileSnoozed, "Absent latestRunCompletedAt must not failure-wake")
        XCTAssertTrue(exact.lifecycle(for: "env-mbp::thr-snoozed-decision").canSnooze, "decision ask is user_input and snoozable")
        XCTAssertFalse(exact.lifecycle(for: "env-mbp::thr-snoozed-decision").raisedHandWhileSnoozed, "Existing decision (needsYouAt <= snoozedAt) must stay snoozed")

        // Locked Keychain cutover (initial: false with legacy metadata) blocks ThreadListActionsClient
        let lockedKeychain = InMemoryKeychainForRealHub()
        let lockedBootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: MutableProtectedDataProvider(initial: false)),
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: lockedKeychain,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/locked.db"),
            cacheDirectoryOverride: FileManager.default.temporaryDirectory.appendingPathComponent("6718-locked-\(UUID().uuidString)"),
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        let lockedList = try XCTUnwrap(ThreadListClientResolver.resolve(lockedBootstrap.coreClient))
        do {
            _ = try await lockedList.loadThreadListLifecycle(threadIDs: [])
            XCTFail("Expected locked protectedDataGate to fail cutover gate")
        } catch {}

        // Unlocked CutoverGatedGoatCoreClient -> DeferredLiveGoatCoreClient -> LiveGoatCoreClient resolution
        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: MutableProtectedDataProvider(initial: true)),
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: InMemoryKeychainForRealHub(),
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/6718.db"),
            cacheDirectoryOverride: FileManager.default.temporaryDirectory.appendingPathComponent("6718-cutover-\(UUID().uuidString)"),
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        let listClient = try XCTUnwrap(ThreadListClientResolver.resolve(bootstrap.coreClient))
        let resolvedSnap = try await listClient.loadThreadListLifecycle(threadIDs: [])
        XCTAssertTrue(resolvedSnap.calls.contains(.markRead))
        XCTAssertTrue(resolvedSnap.calls.contains(.settle))
    }
}

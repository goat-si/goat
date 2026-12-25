import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Focused red-first -> green verification suite for Wave-Wire-iOS-5:
/// - `LANE-RS-6`: `HostRpcClientHandle` (`maxPendingPerEnv: 128`, `replaySubscriptionsForEnvironment` on reconnect,
///   `FfiRpcError.{errorCode, errorReason}` structured mapping & revocation fencing).
/// - `LANE-RS-9`: `mobile_wire_ffi` routing (`resolveWireMachineRef`, `resolveExpectedPoolOwner`,
///   `resolvePenHttpTarget`, `resolvePenRelays`), `classifyLogLine`, `projectBoardReadResult` /
///   `projectBoardUpdate`, and `projectThreadCaughtUp`.
/// - `LANE-RS-8`: `isNoReplySuppressed`, `couldBeNoReplySuppressedPrefix`, `resolveLatestReadUserRowId`,
///   and `joinAssistantTurnSegments`.
final class LiveWaveWireIOS5Tests: XCTestCase {
    private static let hubEnvID = "550e8400-e29b-41d4-a716-446655440000"
    private static let peerEnvID = "660e8400-e29b-41d4-a716-446655440001"
    private static let hubPenNodeID = "gr2q7gf5lh6pzfdnurnkvputhm"

    private func makeClient(
        bridge: FakeNativeClientBridge = FakeNativeClientBridge(),
        relays: [String] = ["https://relay.goat.test"],
        direct: [String] = []
    ) -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge) {
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.wavewire5.\(UUID().uuidString)"
        )
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID,
                nodeID: Self.hubPenNodeID,
                displayName: "Hub Mac",
                remoteNoisePubB64: "bm9pc2VwdWI=",
                relays: relays,
                direct: direct,
                hostAddress: direct.first ?? relays.first ?? Self.hubPenNodeID,
                routeKindRaw: direct.isEmpty ? ConnectionRouteKind.penRelay.rawValue : ConnectionRouteKind.directLAN.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            enableNetworkMonitor: false
        )
        client.botHydrationGraceNanoseconds = 5_000_000
        return (client, bridge)
    }

    // MARK: - RS-6: HostRpcClientHandle Quota, Reconnect Replay & Structured Error Mapping

    func testRS6_MaxPendingPerEnvQuotaEnforces128CapAndFreesOnRelease() throws {
        let coordinator = LiveHostRpcSessionCoordinator(maxPendingPerEnv: 128)
        XCTAssertEqual(coordinator.maxPendingPerEnv, 128)

        let attach = try coordinator.attachSocket(environmentID: Self.hubEnvID, socketID: "sock-1")
        XCTAssertEqual(attach.attachmentEpoch, 1)

        var reqIDs: [String] = []
        for idx in 0..<128 {
            let reqID = try coordinator.beginPendingRequest(
                environmentID: Self.hubEnvID,
                socketID: "sock-1",
                method: "read_page",
                paramsJSON: #"{"threadId":"t-\#(idx)"}"#
            )
            reqIDs.append(reqID)
        }

        // 129th pending request on the same env must fail closed with per-env capacity exceeded.
        XCTAssertThrowsError(
            try coordinator.beginPendingRequest(
                environmentID: Self.hubEnvID,
                socketID: "sock-1",
                method: "read_page",
                paramsJSON: #"{"threadId":"t-overflow"}"#
            )
        ) { error in
            XCTAssertTrue(error.localizedDescription.contains("128") || error.localizedDescription.lowercased().contains("busy") || error.localizedDescription.lowercased().contains("capacity"))
        }

        // Another environment remains unaffected (fair per-env quota).
        _ = try coordinator.attachSocket(environmentID: Self.peerEnvID, socketID: "sock-peer-1")
        let peerReqID = try coordinator.beginPendingRequest(
            environmentID: Self.peerEnvID,
            socketID: "sock-peer-1",
            method: "read_page",
            paramsJSON: "{}"
        )
        XCTAssertFalse(peerReqID.isEmpty)

        // Completing one request frees a slot on hubEnvID.
        coordinator.completePendingRequest(environmentID: Self.hubEnvID, requestID: reqIDs[0])
        let nextReqID = try coordinator.beginPendingRequest(
            environmentID: Self.hubEnvID,
            socketID: "sock-1",
            method: "read_page",
            paramsJSON: #"{"threadId":"t-after-release"}"#
        )
        XCTAssertFalse(nextReqID.isEmpty)
    }

    func testRS6_ReplaySubscriptionsForEnvironmentReplaysHostAndThreadTopicsOnReconnect() async throws {
        let (client, bridge) = makeClient()

        // Connect #1: socket-1 attaches and subscribes initial host topics + a thread topic.
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.hubEnvID, socketID: "sock-1", state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        bridge.sayHello(environmentID: Self.hubEnvID, socketID: "sock-1")
        await client.waitForDrainIdle()
        client.ensureThreadSubscribed(environmentID: Self.hubEnvID, rawThreadID: "thr-replay-1")
        let initialSubs = bridge.subscribedTopics
        XCTAssertTrue(initialSubs.contains(where: { $0.topic == "subscribe_cards" && ($0.paramsJSON?.contains("includeRemote") == true) }))
        XCTAssertTrue(initialSubs.contains(where: { $0.topic == "subscribe_thread" && ($0.paramsJSON?.contains("thr-replay-1") == true) }))

        // Disconnect socket-1 (non-4401) -> retained desired subscriptions stay registered for replay.
        bridge.subscribedTopics = []
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.hubEnvID, socketID: "sock-1", state: "closed", detail: "1006")],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        // Reconnect #2 on socket-2 -> RS-6 `replaySubscriptionsForEnvironment` automatically replays
        // both initial host topics AND retained `subscribe_thread` for `thr-replay-1`!
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.hubEnvID, socketID: "sock-2", state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        bridge.sayHello(environmentID: Self.hubEnvID, socketID: "sock-2")
        await client.waitForDrainIdle()

        let replayedSubs = bridge.subscribedTopics
        XCTAssertTrue(replayedSubs.contains(where: { $0.topic == "subscribe_cards" && ($0.paramsJSON?.contains("includeRemote") == true) }))
        XCTAssertTrue(replayedSubs.contains(where: { $0.topic == "subscribe_projects" }))
        XCTAssertTrue(replayedSubs.contains(where: { $0.topic == "subscribe_thread" && ($0.paramsJSON?.contains("thr-replay-1") == true) }))
    }

    func testRS6_FfiRpcErrorStructuredReasonAndCodeMappingNeverLeaksRawFfiNames() {
        let structured = LiveHostRpcSessionCoordinator.mapRpcError(
            errorCode: "command_refused",
            errorReason: "not_found",
            message: "Project deleted on disk"
        )
        let typed = structured as? LiveStructuredRPCError
        XCTAssertEqual(typed?.reason, "not_found")
        XCTAssertEqual(typed?.message, "Project deleted on disk")

        let codeOnly = LiveHostRpcSessionCoordinator.mapRpcError(
            errorCode: "rate_limited",
            errorReason: nil,
            message: "Too many requests"
        ) as? LiveStructuredRPCError
        XCTAssertEqual(codeOnly?.reason, "rate_limited")

        let numericOnly = LiveHostRpcSessionCoordinator.mapRpcError(
            errorCode: "-32603",
            errorReason: nil,
            message: "Internal error"
        )
        XCTAssertNil(numericOnly as? LiveStructuredRPCError)
        XCTAssertEqual(numericOnly.localizedDescription, "Internal error")

        // Raw FfiRpcError / FfiNativeClientError strings are sanitized into clean user-facing copy.
        let sanitized = LiveHostRpcSessionCoordinator.mapRpcError(
            errorCode: nil,
            errorReason: nil,
            message: #"GoatClientCore.FfiRpcError.CapacityExceeded(resource: "rpc_pending_per_env", limit: 128)"#
        )
        XCTAssertFalse(sanitized.localizedDescription.contains("FfiRpcError"))
        XCTAssertFalse(sanitized.localizedDescription.contains("CapacityExceeded"))
    }

    // MARK: - RS-9: Wire Routing (`resolveWireMachineRef`, `resolveExpectedPoolOwner`, `resolvePenHttpTarget`, `resolvePenRelays`)

    func testRS9_WireRoutingEnforcesIdSpacePoolOwnerPenHttpAndDirectOnlyRelays() throws {
        let hosts = [
            MobileWirePairedHost(
                environmentID: Self.hubEnvID,
                penNodeID: Self.hubPenNodeID,
                displayName: "Hub Mac"
            ),
        ]

        // 1. resolveWireMachineRef: accepts host env UUID, rejects 26-char base32 Pen transport node ID.
        let resolvedRef = try MobileWireRoutingBridge.resolveWireMachineRef(
            targetEnvID: Self.hubEnvID,
            pairedHosts: hosts
        )
        XCTAssertEqual(resolvedRef.nodeID, Self.hubEnvID)
        XCTAssertEqual(resolvedRef.name, "Hub Mac")

        XCTAssertThrowsError(
            try MobileWireRoutingBridge.resolveWireMachineRef(
                targetEnvID: Self.hubPenNodeID,
                pairedHosts: hosts
            )
        ) { error in
            XCTAssertEqual(error as? MobileWireRoutingError, .conflatedPenNodeID)
        }

        // 2. resolveExpectedPoolOwner: emits decimal-string generation & rosterRevision for bot threads,
        //    returns nil for non-bot threads, fails when phase != ready.
        let ownerView = MobileWirePoolOwnerView(
            v: 1,
            clusterID: "cluster-1",
            nodeID: Self.hubEnvID,
            generation: 2,
            rosterRevision: 9,
            phase: "ready",
            hubManaged: true,
            rosterBotIDs: ["goat"]
        )
        let expected = try XCTUnwrap(
            try MobileWireRoutingBridge.resolveExpectedPoolOwner(
                targetEnvID: Self.hubEnvID,
                threadKind: "bot",
                botID: "goat",
                poolOwner: ownerView
            )
        )
        XCTAssertEqual(expected.nodeID, Self.hubEnvID)
        XCTAssertEqual(expected.generation, 2)
        XCTAssertEqual(expected.rosterRevision, 9)
        XCTAssertTrue(expected.wireJSON.contains(#""generation":"2""#))
        XCTAssertTrue(expected.wireJSON.contains(#""rosterRevision":"9""#))

        let nonBot = try MobileWireRoutingBridge.resolveExpectedPoolOwner(
            targetEnvID: Self.hubEnvID,
            threadKind: "user",
            botID: nil,
            poolOwner: ownerView
        )
        XCTAssertNil(nonBot)

        let notReadyOwner = MobileWirePoolOwnerView(
            v: 1,
            clusterID: "cluster-1",
            nodeID: Self.hubEnvID,
            generation: 2,
            rosterRevision: 9,
            phase: "preparing",
            hubManaged: true,
            rosterBotIDs: ["goat"]
        )
        XCTAssertThrowsError(
            try MobileWireRoutingBridge.resolveExpectedPoolOwner(
                targetEnvID: Self.hubEnvID,
                threadKind: "bot",
                botID: "goat",
                poolOwner: notReadyOwner
            )
        )

        // 3. resolvePenHttpTarget: direct paired hit keeps path unchanged; peer hit relays via fleetHub + ?machine=.
        let directHTTP = try MobileWireRoutingBridge.resolvePenHttpTarget(
            targetEnvID: Self.hubEnvID,
            routePath: "/api/bots/avatars/a.png",
            pairedHosts: hosts,
            fleetHub: Self.hubEnvID
        )
        XCTAssertEqual(directHTTP.transportEnvID, Self.hubEnvID)
        XCTAssertEqual(directHTTP.resolvedPath, "/api/bots/avatars/a.png")
        XCTAssertFalse(directHTTP.isRelayed)

        let relayedHTTP = try MobileWireRoutingBridge.resolvePenHttpTarget(
            targetEnvID: Self.peerEnvID,
            routePath: "/api/bots/avatars/a.png?v=1",
            pairedHosts: hosts,
            fleetHub: Self.hubEnvID
        )
        XCTAssertEqual(relayedHTTP.transportEnvID, Self.hubEnvID)
        XCTAssertTrue(relayedHTTP.isRelayed)
        XCTAssertEqual(relayedHTTP.machineQueryNodeID, Self.peerEnvID)
        XCTAssertEqual(relayedHTTP.resolvedPath, "/api/bots/avatars/a.png?v=1&machine=\(Self.peerEnvID)")

        XCTAssertThrowsError(
            try MobileWireRoutingBridge.resolvePenHttpTarget(
                targetEnvID: Self.peerEnvID,
                routePath: "/api/private/unproxyable",
                pairedHosts: hosts,
                fleetHub: Self.hubEnvID
            )
        ) { error in
            XCTAssertEqual(error as? MobileWireRoutingError, .routeNotProxyable)
        }

        // 4. resolvePenRelays: direct-only LAN/Tailscale pairing NEVER injects default relays!
        let directOnly = MobileWireRoutingBridge.resolvePenRelays(
            relays: [],
            directEndpoints: ["10.0.0.2:4433"],
            defaultRelays: ["https://relay.goat.si"]
        )
        XCTAssertEqual(directOnly, [])

        let fallbackRelays = MobileWireRoutingBridge.resolvePenRelays(
            relays: [],
            directEndpoints: [],
            defaultRelays: ["https://relay.goat.si"]
        )
        XCTAssertEqual(fallbackRelays, ["https://relay.goat.si"])
    }

    // MARK: - RS-9: `classifyLogLine`, `projectBoardReadResult` / `projectBoardUpdate`, `projectThreadCaughtUp`

    func testRS9_ClassifyLogLineAndRS8_FeedNoReplyAndReadReceiptRules() throws {
        // classifyLogLine on `user.notified`
        let notifiedLine = #"{"seq":5,"type":"user.notified","runId":"r1","kind":"ack","text":"On it"}"#
        let projected = try MobileWireFeedBridge.classifyLogLine(lineJSON: notifiedLine)
        XCTAssertEqual(projected.eventKind, "user_notified")
        XCTAssertEqual(projected.role, "assistant")
        XCTAssertFalse(projected.isHuman)
        XCTAssertFalse(projected.clearsAssistantStreaming)

        // classifyLogLine on human vs system `input.accepted`
        let humanInput = #"{"seq":6,"type":"input.accepted","inputId":"in-1","from":{"kind":"slack"},"text":"Hello"}"#
        let humanProjected = try MobileWireFeedBridge.classifyLogLine(lineJSON: humanInput)
        XCTAssertTrue(humanProjected.isHuman)
        XCTAssertEqual(humanProjected.role, "human")
        XCTAssertTrue(humanProjected.clearsAssistantStreaming)

        let systemInput = #"{"seq":7,"type":"input.accepted","inputId":"in-2","from":{"kind":"system"},"text":"Wake"}"#
        let sysProjected = try MobileWireFeedBridge.classifyLogLine(lineJSON: systemInput)
        XCTAssertFalse(sysProjected.isHuman)
        XCTAssertEqual(sysProjected.role, "system")

        // RS-8: isNoReplySuppressed & couldBeNoReplySuppressedPrefix & joinAssistantTurnSegments
        XCTAssertTrue(MobileWireFeedBridge.isNoReplySuppressed("NO_REPLY"))
        XCTAssertTrue(MobileWireFeedBridge.isNoReplySuppressed("[SILENT] quiet"))
        XCTAssertTrue(MobileWireFeedBridge.isNoReplySuppressed("`NO_REPLY`"))
        XCTAssertTrue(MobileWireFeedBridge.isNoReplySuppressed("(응답 없음)"))
        XCTAssertFalse(MobileWireFeedBridge.isNoReplySuppressed("Real answer."))
        XCTAssertTrue(MobileWireFeedBridge.couldBeNoReplySuppressedPrefix("NO_REP"))
        XCTAssertFalse(MobileWireFeedBridge.couldBeNoReplySuppressedPrefix("Hello"))

        let joined = MobileWireFeedBridge.joinAssistantTurnSegments([
            "  Part one. ",
            "NO_REPLY",
            "   ",
            "[SILENT] internal",
            "Part two.",
        ])
        XCTAssertEqual(joined, "Part one.\n\nPart two.")

        // RS-8: resolveLatestReadUserRowId returns last user row with `.read`, ignoring newer pending/bot rows.
        let latestRead = LiveGoatCoreClientProjections.resolveLatestReadUserRowID(rows: [
            WireFeedReadReceiptRow(id: "u1", isUser: true, delivery: .read),
            WireFeedReadReceiptRow(id: "a1", isUser: false, delivery: .read),
            WireFeedReadReceiptRow(id: "u2", isUser: true, delivery: .read),
            WireFeedReadReceiptRow(id: "u3", isUser: true, delivery: .sending),
        ])
        XCTAssertEqual(latestRead, "u2")

        // ThreadPageProjection suppresses code-wrapped NO_REPLY and Korean `(응답 없음)` in user.notified.
        let pageJSON = #"""
        {
          "lines": [
            {"seq":1,"type":"user.notified","kind":"ack","text":"`NO_REPLY`"},
            {"seq":2,"type":"user.notified","kind":"ack","text":"(응답 없음)"},
            {"seq":3,"type":"user.notified","kind":"ack","text":"Visible update"}
          ]
        }
        """#
        let page = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        XCTAssertEqual(page.messages.map(\.body), ["Visible update"])
    }

    func testRS9_BoardReadResultUpdateAndThreadCaughtUpProjectors() throws {
        // 1. projectBoardReadResult decodes BoardPrincipal, active/muted members, and resolvedReceipts.
        let readJSON = #"""
        {
          "boardId": "brd_rs9",
          "epoch": "ep-9",
          "highWater": 4,
          "events": [
            {"eventId":"ev_1","seq":1,"author":{"kind":"member","memberId":"m1"},"kind":"blocked","text":"Waiting on QA","urgent":true,"channel":"main"},
            {"eventId":"ev_2","seq":2,"author":{"kind":"person"},"kind":"instruction","text":"Ship it","channel":"main"}
          ],
          "resolvedReceipts": [{"eventId":"ev_1","memberId":"person","state":"resolved"}],
          "members": [
            {"memberId":"m1","alias":"builder","active":true,"muted":false,"status":"working","lastReadSeq":4},
            {"memberId":"m2","alias":"silent","active":true,"muted":true,"status":"waiting","lastReadSeq":2},
            {"memberId":"m3","alias":"gone","active":false,"muted":false,"status":"waiting","lastReadSeq":1}
          ]
        }
        """#
        let projectedRead = try XCTUnwrap(
            MobileWireBoardProjector.projectBoardReadResult(
                rawJSON: readJSON,
                threadID: "thr-board-1",
                fallbackTitle: "RS-9 Board"
            )
        )
        XCTAssertEqual(projectedRead.epoch, "ep-9")
        XCTAssertEqual(projectedRead.snapshot.highWaterSeq, 4)
        XCTAssertEqual(projectedRead.snapshot.members.first(where: { $0.id == "m2" })?.status, .muted)
        XCTAssertEqual(projectedRead.snapshot.members.first(where: { $0.id == "m3" })?.status, .departed)
        let ev1 = try XCTUnwrap(projectedRead.snapshot.posts.first(where: { $0.id == "ev_1" }))
        XCTAssertEqual(ev1.authorName, "@builder")
        XCTAssertTrue(ev1.isResolved)
        XCTAssertEqual(ev1.kind, .urgent)

        // 2. projectBoardUpdate via LiveBoardEventBroker routes plan, event, member, receipt, and resync.
        let broker = LiveBoardEventBroker()
        broker.recordSnapshot(environmentID: Self.hubEnvID, snapshot: projectedRead.snapshot)

        let updateJSON = #"""
        {
          "type": "board_update",
          "boardId": "brd_rs9",
          "update": {
            "type": "event",
            "event": {
              "eventId": "ev_3",
              "seq": 5,
              "author": {"kind": "member", "memberId": "m1"},
              "kind": "done",
              "text": "QA passed",
              "channel": "main"
            }
          }
        }
        """#
        broker.recordBoardUpdate(environmentID: Self.hubEnvID, rawJSON: updateJSON)
        let updatedSnap = try XCTUnwrap(broker.cachedSnapshot(environmentID: Self.hubEnvID, boardID: "brd_rs9"))
        XCTAssertEqual(updatedSnap.highWaterSeq, 5)
        XCTAssertEqual(updatedSnap.posts.last?.id, "ev_3")
        XCTAssertEqual(updatedSnap.posts.last?.authorName, "@builder")

        // 3. projectThreadCaughtUp handles canonical object cursor, string cursor fallback,
        //    and fold.nativeAgents + prompt/progress fields cleanly.
        let caughtUpJSON = #"""
        {
          "type": "thread_caught_up",
          "subId": "sub-1",
          "threadId": "thr-cu-1",
          "cursor": {"epoch": "ep-1", "seq": 12},
          "foldedTurns": [{"turnIndex":0,"runId":"run-1","fromSeq":1,"toSeq":8,"omittedItems":4,"omittedBytes":1024}],
          "nativeAgents": [
            {"subagentId":"sub-a","driver":{"acpRegistry":{"agentId":"neon-reviewer"}},"runId":"run-1","status":"running","title":"Review PR","task":"Check FFI"}
          ]
        }
        """#
        let caughtUp = try XCTUnwrap(MobileWireFeedBridge.projectThreadCaughtUp(rawJSON: caughtUpJSON))
        XCTAssertEqual(caughtUp.threadID, "thr-cu-1")
        XCTAssertEqual(caughtUp.foldedTurns.count, 1)
        XCTAssertEqual(caughtUp.foldedTurns.first?.runID, "run-1")
        XCTAssertEqual(caughtUp.nativeAgents.first?.driverDisplayID, "neon-reviewer")
        XCTAssertEqual(caughtUp.nativeAgents.first?.subagentID, "sub-a")

        // Fallback on legacy string cursor + fold.nativeAgents with prompt/progress.
        let foldAgentsJSON = #"""
        {
          "type": "thread_caught_up",
          "subId": "sub-2",
          "threadId": "thr-cu-2",
          "cursor": "ep-1:7",
          "fold": {
            "activeRunId": "run-fold-1",
            "nativeAgents": [
              {"subagentId":"sub-fold","driver":"codex","runId":"run-fold-1","status":"running","prompt":"Inspect board","progress":"50%"}
            ]
          }
        }
        """#
        let foldCaughtUp = try XCTUnwrap(MobileWireFeedBridge.projectThreadCaughtUp(rawJSON: foldAgentsJSON))
        XCTAssertEqual(foldCaughtUp.activeRunID, "run-fold-1")
        XCTAssertEqual(foldCaughtUp.nativeAgents.first?.subagentID, "sub-fold")
        XCTAssertEqual(foldCaughtUp.nativeAgents.first?.title, "Inspect board")
        XCTAssertEqual(foldCaughtUp.nativeAgents.first?.task, "50%")

        // P0-2: MobileWireBoardProjector decodes Rust snake_case ProjectedBoardUpdateKind fields
        // (`requires_full_reload: false`, `high_water`, `board_id`) and preserves untrusted provenance.
        let snakeResyncJSON = #"{"update":{"updateType":"resync","board_id":"brd_rs9","code":"lag","requires_full_reload":false}}"#
        let parsedResync = try XCTUnwrap(MobileWireBoardProjector.projectBoardUpdate(rawJSON: snakeResyncJSON))
        XCTAssertEqual(parsedResync.boardID, "brd_rs9")
        XCTAssertEqual(parsedResync.update, .resync(boardID: "brd_rs9", requiresFullReload: false))

        let snakeSummaryJSON = #"{"update":{"updateType":"summary","board_id":"brd_rs9","high_water":42}}"#
        let parsedSummary = try XCTUnwrap(MobileWireBoardProjector.projectBoardUpdate(rawJSON: snakeSummaryJSON))
        XCTAssertEqual(parsedSummary.boardID, "brd_rs9")
        XCTAssertEqual(parsedSummary.update, .summary(ownerThreadID: nil, title: nil, highWater: 42))

        let untrustedReadJSON = #"""
        {
          "boardId": "brd_untrusted",
          "epoch": "ep-u1",
          "highWater": 1,
          "events": [
            {"eventId":"ev_u1","seq":1,"author":{"kind":"system"},"kind":"system","text":"Webhook payload","channel":"main","provenance":{"kind":"untrusted_data","source":"webhook"}}
          ]
        }
        """#
        let untrustedRead = try XCTUnwrap(MobileWireBoardProjector.projectBoardReadResult(rawJSON: untrustedReadJSON, threadID: "thr-u"))
        XCTAssertEqual(untrustedRead.snapshot.posts.first?.isExternalUntrusted, true)
    }

    func testRS6_Close4401RevokesRetainedSubscriptionsAndRS9_DirectOnlyDialKeepsEmptyRelays() async throws {
        let coordinator = LiveHostRpcSessionCoordinator(maxPendingPerEnv: 128)
        _ = try coordinator.attachSocket(environmentID: Self.hubEnvID, socketID: "sock-a")
        _ = try coordinator.registerSubscription(
            scopeID: "host-init::\(Self.hubEnvID)",
            environmentID: Self.hubEnvID,
            socketID: "sock-a",
            topic: "subscribe_cards",
            paramsJSON: #"{"includeRemote":true}"#
        )
        XCTAssertTrue(coordinator.hasRetainedSubscriptions(for: Self.hubEnvID))

        // Close with 4401 revokes session and drops retained desired subscriptions.
        coordinator.onSocketClosed(environmentID: Self.hubEnvID, socketID: "sock-a", closeCode: 4401)
        XCTAssertFalse(coordinator.hasRetainedSubscriptions(for: Self.hubEnvID))
        XCTAssertThrowsError(
            try coordinator.beginPendingRequest(
                environmentID: Self.hubEnvID,
                socketID: "sock-a",
                method: "read_page",
                paramsJSON: "{}"
            )
        )

        // P1-1: Re-attaching a fresh authenticated socket clears revocation and restores RPC capability.
        _ = try coordinator.attachSocket(environmentID: Self.hubEnvID, socketID: "sock-b")
        _ = try coordinator.registerSubscription(
            scopeID: "host-init::\(Self.hubEnvID)",
            environmentID: Self.hubEnvID,
            socketID: "sock-b",
            topic: "subscribe_cards",
            paramsJSON: #"{"includeRemote":true}"#
        )

        // P1-2: Stale superseded 4401 close from sock-a must NOT revoke sock-b or wipe its subscriptions!
        coordinator.onSocketClosed(environmentID: Self.hubEnvID, socketID: "sock-a", closeCode: 4401)
        XCTAssertTrue(coordinator.hasRetainedSubscriptions(for: Self.hubEnvID))
        let reqID = try coordinator.beginPendingRequest(
            environmentID: Self.hubEnvID,
            socketID: "sock-b",
            method: "read_page",
            paramsJSON: "{}"
        )
        XCTAssertFalse(reqID.isEmpty)

        // P1-3: Retained `subscribe_thread` scopes stay bounded to `maxRetainedThreadSubscriptionsPerEnv` (4).
        for idx in 1...6 {
            _ = try coordinator.registerSubscription(
                scopeID: "\(LiveHostRpcSessionCoordinator.threadScopePrefix)\(Self.hubEnvID)::thr-\(idx)",
                environmentID: Self.hubEnvID,
                socketID: "sock-b",
                topic: "subscribe_thread",
                paramsJSON: #"{"threadId":"thr-\#(idx)"}"#
            )
        }
        let replayed = try coordinator.replaySubscriptionsForEnvironment(environmentID: Self.hubEnvID, socketID: "sock-c")
        let threadSubs = replayed.filter { $0.topic == "subscribe_thread" }
        XCTAssertEqual(threadSubs.count, LiveHostRpcSessionCoordinator.maxRetainedThreadSubscriptionsPerEnv)
        XCTAssertFalse(threadSubs.contains(where: { $0.paramsJSON?.contains(#""thr-1""#) == true }))
        XCTAssertTrue(threadSubs.contains(where: { $0.paramsJSON?.contains(#""thr-6""#) == true }))

        // P1-4 & RS-9: Direct-only LAN/Tailscale machine dials with empty relays and records host envID (never Pen nodeID).
        let (directClient, directBridge) = makeClient(relays: [], direct: ["10.0.0.2:4433"])
        _ = try await directClient.loadWorkspaceSnapshot()
        let opened = try XCTUnwrap(directBridge.openedSockets.first)
        XCTAssertEqual(opened.relays, [], "Direct-only LAN pairing must never inject default relays")
        XCTAssertEqual(
            directClient.frames.catalog.localNodeID(forTransport: Self.hubEnvID),
            Self.hubEnvID,
            "connectMachineSocket must record host environmentID, never 26-char Pen nodeID"
        )
    }
}

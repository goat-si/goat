import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Focused Build 20 FFI Wire Lane 5 verification suite covering:
/// - R-17B: `ThreadSessionHandle` latest-first `replayGap` & bounded `history_backfill`
/// - R-17C: `wire_project_thread_page_json` & `parse_pairing_link_json` + `wire_parse_remote_thread_id`
/// - R-19D: `normalize_push_payload_json` push normalization & `PendingNotificationDeepLinkStore`
/// - RS-9: `wire_resolve_pen_relays` via `LiveGoatCoreClientPairing`
final class Build20FfiWire5ThreadPagePushPairingTests: XCTestCase {
    private static let hubEnvID = "550e8400-e29b-41d4-a716-446655440000"
    private static let hubPenNodeID = "gr2q7gf5lh6pzfdnurnkvputhm"

    private static var mobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
    }

    private func makeClient(
        bridge: FakeNativeClientBridge = FakeNativeClientBridge(),
        relays: [String] = ["wss://158-180-76-7.sslip.io"],
        direct: [String] = []
    ) -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, store: NativePairedMachineStore) {
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.b20.wire5.\(UUID().uuidString)"
        )
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID,
                nodeID: Self.hubPenNodeID,
                displayName: "Hub Studio",
                remoteNoisePubB64: "bm9pc2VwdWI=",
                relays: relays,
                direct: direct,
                hostAddress: direct.first ?? relays.first ?? Self.hubPenNodeID,
                routeKindRaw: direct.isEmpty ? ConnectionRouteKind.penRelay.rawValue : ConnectionRouteKind.directLAN.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        client.botHydrationGraceNanoseconds = 5_000_000
        return (client, bridge, store)
    }

    private func makeValidPenQrV2Base64URL(
        relay: String = "wss://158-180-76-7.sslip.io",
        directIPv4: (UInt8, UInt8, UInt8, UInt8, UInt16)? = (100, 64, 1, 9, 4433),
        expiresAt: UInt32 = UInt32(Date().timeIntervalSince1970) + 600
    ) -> String {
        var bytes: [UInt8] = [2] // version 2
        bytes.append(contentsOf: Array(repeating: 0x35, count: 16)) // 16-byte node ID
        bytes.append(contentsOf: Array(repeating: 0x42, count: 32)) // serverNoisePub (non-zero)
        bytes.append(contentsOf: Array(repeating: 0x99, count: 32)) // secret
        bytes.append(UInt8((expiresAt >> 24) & 0xFF))
        bytes.append(UInt8((expiresAt >> 16) & 0xFF))
        bytes.append(UInt8((expiresAt >> 8) & 0xFF))
        bytes.append(UInt8(expiresAt & 0xFF))
        let relayBytes = Array(relay.utf8)
        bytes.append(relayBytes.isEmpty ? 0 : 1)
        if !relayBytes.isEmpty {
            bytes.append(UInt8(relayBytes.count))
            bytes.append(contentsOf: relayBytes)
        }
        if let ip = directIPv4 {
            bytes.append(1) // direct count
            bytes.append(4) // IPv4
            bytes.append(contentsOf: [ip.0, ip.1, ip.2, ip.3, UInt8((ip.4 >> 8) & 0xFF), UInt8(ip.4 & 0xFF)])
        } else {
            bytes.append(0)
        }
        return PairingLinkParser.encodeBase64URL(Data(bytes))
    }

    // MARK: - R-17B: ReplayGap & Bounded HistoryBackfill State Machine

    func testR17B_ReplayGapLifecycleBeginApplyFailReconcileEvictAndClear() throws {
        let coord = WireThreadBackfillCoordinator()

        // 1. Apply ThreadCaughtUp with replayGap [10..25] in epoch "ep-1".
        let caughtUp1 = #"""
        {
          "type": "thread_caught_up",
          "threadId": "thr-gap",
          "cursor": {"epoch": "ep-1", "seq": 40},
          "replayGap": {"fromSeq": 10, "toSeq": 25, "omittedCount": 16, "cursor": {"epoch": "ep-1", "seq": 25}}
        }
        """#
        let state1 = try coord.applyThreadCaughtUpJSON(environmentID: Self.hubEnvID, caughtUpJSON: caughtUp1)
        XCTAssertEqual(state1.cursorEpoch, "ep-1")
        XCTAssertEqual(state1.cursorSeq, 40)
        XCTAssertEqual(state1.replayGap?.fromSeq, 10)
        XCTAssertEqual(state1.replayGap?.toSeq, 25)
        XCTAssertTrue(state1.hasOlder)

        // 2. Same-epoch overlap widens gap [5..30] without blanking.
        let caughtUp2 = #"""
        {
          "type": "thread_caught_up",
          "threadId": "thr-gap",
          "cursor": {"epoch": "ep-1", "seq": 45},
          "replayGap": {"fromSeq": 5, "toSeq": 30, "omittedCount": 26, "cursor": {"epoch": "ep-1", "seq": 30}}
        }
        """#
        let state2 = try coord.applyThreadCaughtUpJSON(environmentID: Self.hubEnvID, caughtUpJSON: caughtUp2)
        XCTAssertEqual(state2.replayGap?.fromSeq, 5)
        XCTAssertEqual(state2.replayGap?.toSeq, 30)

        // 3. Begin bounded backfill emits canonical ClientFrame::HistoryBackfill JSON and locks in-flight.
        let cmd = try coord.beginHistoryBackfill(
            environmentID: Self.hubEnvID,
            threadID: "thr-gap",
            reqID: "req-bf-1",
            machine: (nodeID: "peer-1", name: "Mac Mini"),
            limit: 999,
            maxBytes: 65_536
        )
        XCTAssertEqual(cmd.fromSeq, 5)
        XCTAssertEqual(cmd.beforeSeq, 31)
        XCTAssertEqual(cmd.limit, 500) // clamped at HISTORY_BACKFILL_MAX_LIMIT
        XCTAssertTrue(cmd.wireJSON.contains(#""type":"history_backfill""#))
        XCTAssertTrue(cmd.wireJSON.contains(#""reqId":"req-bf-1""#))

        // Concurrent backfill for the same thread must fail closed.
        XCTAssertThrowsError(try coord.beginHistoryBackfill(environmentID: Self.hubEnvID, threadID: "thr-gap", reqID: "req-bf-2"))

        // 4. Stale/mismatched reqId response is safely ignored (`applied: false`).
        let staleResp = #"{"type":"history_backfill","reqId":"req-wrong","threadId":"thr-gap","lines":[{"seq":20}],"hasMore":true,"nextBeforeSeq":20}"#
        let staleApply = try coord.applyHistoryBackfillJSON(environmentID: Self.hubEnvID, backfillJSON: staleResp)
        XCTAssertFalse(staleApply.applied)
        XCTAssertEqual(try coord.replayGapState(environmentID: Self.hubEnvID, threadID: "thr-gap")?.inFlightReqID, "req-bf-1")

        // 5. Fail clears in-flight lock while preserving active gap for retry.
        XCTAssertTrue(try coord.failHistoryBackfill(environmentID: Self.hubEnvID, threadID: "thr-gap", reqID: "req-bf-1", errorMessage: "timeout"))
        let afterFail = try XCTUnwrap(try coord.replayGapState(environmentID: Self.hubEnvID, threadID: "thr-gap"))
        XCTAssertNil(afterFail.inFlightReqID)
        XCTAssertEqual(afterFail.lastError, "timeout")
        XCTAssertEqual(afterFail.replayGap?.toSeq, 30)

        // 6. Retry and apply partial slice advances gap upper bound [5..19].
        let cmd2 = try coord.beginHistoryBackfill(environmentID: Self.hubEnvID, threadID: "thr-gap", reqID: "req-bf-retry", limit: 50)
        XCTAssertEqual(cmd2.beforeSeq, 31)
        let partialResp = #"{"type":"history_backfill","reqId":"req-bf-retry","threadId":"thr-gap","lines":[{"seq":20},{"seq":25}],"hasMore":true,"nextBeforeSeq":20}"#
        let partialApply = try coord.applyHistoryBackfillJSON(environmentID: Self.hubEnvID, backfillJSON: partialResp)
        XCTAssertTrue(partialApply.applied)
        XCTAssertEqual(partialApply.replayGap?.fromSeq, 5)
        XCTAssertEqual(partialApply.replayGap?.toSeq, 19)

        // 7. Reconciling legacy read_page that reaches seq 4 clears the gap.
        let reconciled = try XCTUnwrap(try coord.reconcilePageReadWithReplayGap(
            environmentID: Self.hubEnvID, threadID: "thr-gap", requestedBeforeSeq: 20,
            lineSeqs: [4, 10, 19], hasMore: false, isInternal: false
        ))
        XCTAssertNil(reconciled.replayGap)

        // 8. Window eviction past gap.toSeq drops the gap while keeping hasOlder = true.
        _ = try coord.applyThreadCaughtUpJSON(environmentID: Self.hubEnvID, caughtUpJSON: caughtUp1)
        let evicted = try XCTUnwrap(try coord.noteThreadWindowEvicted(environmentID: Self.hubEnvID, threadID: "thr-gap", oldestRetainedSeq: 26))
        XCTAssertNil(evicted.replayGap)
        XCTAssertTrue(evicted.hasOlder)

        // 9. Clear removes tracked session completely.
        XCTAssertTrue(try coord.clearReplayGap(environmentID: Self.hubEnvID, threadID: "thr-gap"))
        XCTAssertNil(try coord.replayGapState(environmentID: Self.hubEnvID, threadID: "thr-gap"))
    }

    func testR17B_LiveClientLoadBackfillHistoryAndReconcileOnLoadOlderHistory() async throws {
        let bridge = FakeNativeClientBridge()
        let (client, _, _) = makeClient(bridge: bridge)

        // Mark socket online so RPCs can dispatch.
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.hubEnvID, socketID: "sock-bf", state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        let caughtUp = #"{"type":"thread_caught_up","threadId":"thr-live-bf","cursor":{"epoch":"ep-live","seq":30},"replayGap":{"fromSeq":10,"toSeq":20,"omittedCount":11,"cursor":{"epoch":"ep-live","seq":20}}}"#
        _ = try client.recordThreadCaughtUpForBackfill(environmentID: Self.hubEnvID, caughtUpJSON: caughtUp)

        // Real host echoes its transport wire reqId (not cmd.reqID) and returns lines that MUST be merged into historyPages.
        bridge.rpcResponder = { method, _ in
            if method == "history_backfill" {
                return (true, #"{"type":"history_backfill","reqId":"wire-host-req-77","threadId":"thr-live-bf","lines":[{"seq":15,"type":"item.completed","item":{"id":"bf-15","type":"assistant_message","text":"Backfilled 15"}},{"seq":20,"type":"item.completed","item":{"id":"bf-20","type":"assistant_message","text":"Backfilled 20"}}],"hasMore":true,"nextBeforeSeq":15}"#, nil)
            }
            if method == "read_page" {
                return (true, #"{"type":"page","threadId":"thr-live-bf","lines":[{"seq":13,"type":"input.accepted","inputId":"in-13","text":"middle"}],"hasMore":true}"#, nil)
            }
            return (true, "{}", nil)
        }
        let applied = try await client.loadBackfillHistory(threadID: "\(Self.hubEnvID)::thr-live-bf", machineID: Self.hubEnvID, limit: 50)
        XCTAssertTrue(applied.applied)
        XCTAssertEqual(applied.replayGap?.fromSeq, 10)
        XCTAssertEqual(applied.replayGap?.toSeq, 14)
        XCTAssertEqual(applied.replayGap?.cursorSeq, 14)
        let cachedAfterBackfill = client.historyPages.cachedParsedPage(scopedThreadID: "\(Self.hubEnvID)::thr-live-bf")
        XCTAssertTrue(cachedAfterBackfill?.lines.contains(where: { LiveGoatCoreClientProjections.uint64Value($0["seq"]) == 15 }) == true)

        // Malformed non-object backfill reply must throw and run failHistoryBackfill without clearing replayGap.
        bridge.rpcResponder = { method, _ in
            if method == "history_backfill" { return (true, "not-json-at-all", nil) }
            return (true, "{}", nil)
        }
        do {
            _ = try await client.loadBackfillHistory(threadID: "\(Self.hubEnvID)::thr-live-bf", machineID: Self.hubEnvID, limit: 50)
            XCTFail("Expected malformed backfill response to fail closed")
        } catch {
            let afterMalformed = try XCTUnwrap(try client.replayGapState(environmentID: Self.hubEnvID, threadID: "thr-live-bf"))
            XCTAssertNil(afterMalformed.inFlightReqID)
            XCTAssertEqual(afterMalformed.replayGap?.toSeq, 14)
        }

        // Seed an earlier cached line (seq 5 <= gap.fromSeq 10) into historyPages; a read_page fetching only seq 13
        // MUST NOT use cached seq 5 to prematurely clear the [10..14] replayGap (C-Gate R1 P1 #6).
        _ = client.historyPages.prependOlderPageParsed(
            scopedThreadID: "\(Self.hubEnvID)::thr-live-bf",
            requestedBeforeSeq: 10,
            olderPageJSON: #"{"type":"page","threadId":"thr-live-bf","lines":[{"seq":5,"type":"input.accepted","inputId":"in-5","text":"cached old"}],"hasMore":true}"#,
            includedInherited: false
        )
        bridge.rpcResponder = { method, _ in
            if method == "read_page" {
                return (true, #"{"type":"page","threadId":"thr-live-bf","lines":[{"seq":13,"type":"input.accepted","inputId":"in-13","text":"middle"}],"hasMore":true}"#, nil)
            }
            return (true, "{}", nil)
        }
        _ = try await client.loadOlderThreadHistory(threadID: "\(Self.hubEnvID)::thr-live-bf", machineID: Self.hubEnvID, beforeSeq: 15, limit: 50)
        let afterMidRead = try XCTUnwrap(try client.replayGapState(environmentID: Self.hubEnvID, threadID: "thr-live-bf"))
        XCTAssertEqual(afterMidRead.replayGap?.fromSeq, 10)
        XCTAssertEqual(afterMidRead.replayGap?.toSeq, 12)

        // Legacy `loadOlderThreadHistory` fetching seq 8 (<= 10) with hasMore: false clears the remaining gap.
        bridge.rpcResponder = { method, _ in
            if method == "read_page" {
                return (true, #"{"type":"page","threadId":"thr-live-bf","lines":[{"seq":8,"type":"input.accepted","inputId":"in-8","text":"earlier"}],"hasMore":false}"#, nil)
            }
            return (true, "{}", nil)
        }
        let older = try await client.loadOlderThreadHistory(threadID: "\(Self.hubEnvID)::thr-live-bf", machineID: Self.hubEnvID, beforeSeq: 13, limit: 50)
        XCTAssertTrue(older.detail.messages.contains(where: { $0.body == "earlier" }))
        XCTAssertNil(try client.replayGapState(environmentID: Self.hubEnvID, threadID: "thr-live-bf")?.replayGap)

        // parseRemoteThreadPrefix parses canonical & percent-encoded remote thread IDs and rejects malformed ones.
        let parsed = LiveGoatCoreClient.parseRemoteThreadPrefix("goat2-remote:node%20a:thr-9")
        XCTAssertEqual(parsed?.nodeID, "node a")
        XCTAssertEqual(parsed?.rawThreadID, "thr-9")
        XCTAssertNil(LiveGoatCoreClient.parseRemoteThreadPrefix("goat2-remote::thr-9"))
        XCTAssertNil(LiveGoatCoreClient.parseRemoteThreadPrefix("thr-local-1"))
    }

    // MARK: - R-17C: ThreadPage Projection Parity

    func testR17C_ThreadPageProjectionLifecycleRequestsAndSuppressionParity() {
        let rawPageJSON = #"""
        {
          "threadId": "thr-proj-1",
          "slashCommands": [{"name": "/compact", "description": "Compact context"}, {"name": "compact", "description": "dup"}],
          "inheritedHistory": {
            "status": "resolved",
            "segments": [{
              "lines": [
                {"seq": 1, "type": "run.started", "runId": "parent-open-run"},
                {"seq": 2, "type": "item.completed", "item": {"id": "p-msg", "type": "user_message", "text": "Inherited prompt"}}
              ]
            }]
          },
          "lines": [
            {"seq": 10, "type": "run.started", "runId": "child-run-1"},
            {"seq": 11, "type": "input.accepted", "inputId": "in-1", "from": {"kind": "user"}, "text": "Hello"},
            {"seq": 12, "type": "item.completed", "runId": "child-run-1", "item": {"id": "u-1", "type": "user_message", "messageId": "in-1", "text": "Hello"}},
            {"seq": 13, "type": "item.completed", "runId": "child-run-1", "item": {"id": "a-1", "type": "assistant_message", "text": "Done!"}},
            {"seq": 14, "type": "user.notified", "runId": "child-run-1", "kind": "ack", "text": "Done!"},
            {"seq": 15, "type": "user.notified", "kind": "notice", "text": "Watchdog heartbeat"},
            {"seq": 16, "type": "request.opened", "requestId": "req-hook", "kind": "approval", "summary": "Trust notice", "item": {"type": "approval_request", "requestId": "req-hook", "requestKind": "codex-hooks", "prompt": "Trust notice"}},
            {"seq": 17, "type": "request.opened", "requestId": "req-appr-1", "kind": "approval", "requestKind": "command", "summary": "Run tests"},
            {"seq": 18, "type": "request.resolved", "requestId": "req-appr-1", "outcome": "accept"},
            {"seq": 19, "type": "run.finished", "runId": "child-run-1", "outcome": "completed"}
          ]
        }
        """#

        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: rawPageJSON, activeMarkdownOverride: "Stale streaming tail")
        XCTAssertEqual(projected.maxSeq, 19)
        XCTAssertFalse(projected.hasOpenRun)
        XCTAssertTrue(projected.sawRunLifecycle)
        // Inherited prompt + deduplicated Hello + Done! (user.notified duplicate suppressed) + Watchdog notice.
        // Active markdown override suppressed because run finished; codex-hooks is a notice; req-appr-1 resolved to "Approved".
        XCTAssertEqual(projected.messages.map(\.body), ["Inherited prompt", "Hello", "Done!", "Watchdog heartbeat", ThreadDetailCopy.hooksUntrusted()])
        XCTAssertEqual(projected.messages.last?.role, .system)
        let approval = projected.messages.compactMap(\.inlineApproval).first
        XCTAssertEqual(approval?.decisionID, "req-appr-1")
        XCTAssertEqual(approval?.resolutionLabel, "Approved")

        let root = LiveGoatCoreClientProjections.parseJSONObject(rawPageJSON)
        let cmds = LiveGoatCoreClientProjections.extractProviderSlashCommands(from: root)
        XCTAssertEqual(cmds.map(\.name), ["compact"])
    }

    // MARK: - R-19D: Push Normalization & Cold-Start Store

    func testR19D_PushNormalizationAndPendingDeepLinkStoreIngest() {
        let store = PendingNotificationDeepLinkStore()

        // Silent dismiss and blocked external approval URL fail closed and never enter pending queue.
        XCTAssertNil(store.ingestNotificationUserInfo(["type": "dismiss", "threadId": "thr-1", "aps": ["badge": 0]]))
        XCTAssertNil(store.ingestNotificationUserInfo(["url": "goat2://approve/mesh?c=secret", "threadId": "thr-1"]))
        XCTAssertEqual(store.pendingCount, 0)

        // Valid bot_reply push ingests cleanly and drains once via takePending().
        let ingested = store.ingestNotificationUserInfo(["kind": "bot_reply", "botId": "ops", "machineId": "mac-studio"])
        XCTAssertEqual(ingested, .detail(.goatBot(botId: "ops", rosterEnvironmentId: "mac-studio")))
        XCTAssertEqual(store.pendingCount, 1)
        XCTAssertEqual(store.takePending(), .detail(.goatBot(botId: "ops", rosterEnvironmentId: "mac-studio")))
        XCTAssertNil(store.takePending())

        // Silent dismiss with explicit URL and invalid sibling field still fails closed (C-Gate R1 P1 #5).
        let dismissWithUrl: [AnyHashable: Any] = ["type": "dismiss", "url": "goat2://threads/env-1/t1", "number": "N/A"]
        XCTAssertTrue(GoatDeepLink.isSilentNotificationDismiss(dismissWithUrl))
        XCTAssertNil(GoatDeepLink.fromNotificationUserInfo(dismissWithUrl))

        // Overwriting a stored Rust-target link with a non-Rust-target route (.decisions) returns the newer link (C-Gate R1 P2 #12).
        store.store(.detail(.thread(.existing(GoatThreadRef(environmentId: "env-1", threadId: "env-1::t1")))))
        store.store(.route(.decisions))
        XCTAssertEqual(store.takePending(), .route(.decisions))
        XCTAssertNil(store.takePending())

        // Silent dismiss identifiers clamp negative badges and read nested aps.badge.
        let ids = GoatDeepLink.notificationDismissIdentifiers(from: ["type": "dismiss", "thread_id": "t-9", "request_id": "r-2", "aps": ["badge": -3]])
        XCTAssertEqual(ids.threadID, "t-9")
        XCTAssertEqual(ids.requestID, "r-2")
        XCTAssertEqual(ids.badgeCount, 0)
    }

    // MARK: - R-17C & RS-9: PairingLink Parsing, Relay Resolution & Cloud TOFU Pinning

    func testR17C_PairingLinkParsingRelaysSanitizationAndCloudTofuPinning() throws {
        let qrB64 = makeValidPenQrV2Base64URL()
        let qrLink = "goat2://pair?pen=\(qrB64)"

        // Valid Pen QR v2 link parses relays + Tailscale direct endpoint.
        let parsedQR = try LiveGoatCoreClientPairing.parsePairingLink(qrLink)
        guard case .penQR(let qr) = parsedQR else {
            return XCTFail("Expected .penQR, got \(parsedQR)")
        }
        XCTAssertEqual(qr.version, 2)
        XCTAssertEqual(qr.relays, ["wss://158-180-76-7.sslip.io"])
        XCTAssertEqual(qr.direct, ["100.64.1.9:4433"])
        XCTAssertEqual(qr.inferredRouteKind, .tailscaleDirect)

        // Fail closed on empty relay allowlist, scheme smuggling, public cleartext HTTP, and control chars.
        XCTAssertThrowsError(try LiveGoatCoreClientPairing.parsePairingLink(qrLink, compiledRelays: []))
        XCTAssertThrowsError(try LiveGoatCoreClientPairing.parsePairingLink("goat2://pair?url=javascript:alert(1)"))
        XCTAssertThrowsError(try LiveGoatCoreClientPairing.parsePairingLink("http://example.com/pair"))
        XCTAssertThrowsError(try LiveGoatCoreClientPairing.parsePairingLink("goat2://pair?token=abc\ndef"))

        // Direct Tailscale HTTP & manual code parse cleanly.
        let parsedDirect = try LiveGoatCoreClientPairing.parsePairingLink("http://100.64.1.9:8787/pair#token=tok_123")
        XCTAssertEqual(parsedDirect, .pairingURI(targetURL: "http://100.64.1.9:8787/pair#token=tok_123", token: "tok_123"))
        XCTAssertEqual(try LiveGoatCoreClientPairing.parsePairingLink("ABCD-1234"), .manualCode(code: "ABCD-1234"))

        // Direct-only pairing (including whitespace-only relays) never injects default public relays (C-Gate R1 P2 #11).
        let directOnly = LiveGoatCoreClientPairing.resolvedRelays(
            relays: ["  "], direct: ["10.0.0.5:4433"], compiledRelays: PairingLinkParser.defaultPenRelays
        )
        XCTAssertEqual(directOnly.relays, [])
        XCTAssertEqual(directOnly.fallbackRelays, [])
        let whitespaceDirect = LiveGoatCoreClientPairing.resolvedRelays(
            relays: [], direct: ["   "], compiledRelays: PairingLinkParser.defaultPenRelays
        )
        XCTAssertEqual(whitespaceDirect.relays, PairingLinkParser.defaultPenRelays)

        // Custom acceptedSchemes rejects disallowed schemes and allowRawQrBase64 rejects truncated QR attempts.
        XCTAssertThrowsError(try LiveGoatCoreClientPairing.parsePairingLink(qrLink, acceptedSchemes: ["goat2-dev"]))
        XCTAssertThrowsError(try LiveGoatCoreClientPairing.parsePairingLink(String(repeating: "A", count: 112), allowRawQrBase64: true))

        // Device name strips control characters and clamps to 64 chars.
        XCTAssertEqual(LiveGoatCoreClientPairing.sanitizedDeviceName("Jun\u{0000}\nPhone"), "JunPhone")
        XCTAssertEqual(LiveGoatCoreClientPairing.sanitizedDeviceName(String(repeating: "x", count: 90)).count, 64)

        // Cloud TOFU pinning refuses mismatched remoteNoisePubB64 without mutating existing machine record.
        let (client, _, _) = makeClient(relays: ["wss://158-180-76-7.sslip.io"], direct: ["10.0.0.2:4433"])
        XCTAssertThrowsError(try client.admitCloudAccountMachine(
            environmentID: Self.hubEnvID, nodeID: Self.hubPenNodeID, displayName: "Spoofed",
            remoteNoisePubB64: "ZGlmZmVyZW50a2V5", relays: ["wss://158-180-76-7.sslip.io"],
            phoneKey: "cGhvbmVrZXk=", keyRef: "goat.native.cloud.identity.test"
        ))
        XCTAssertEqual(client.directPairedMachinesSnapshot().first?.label, "Hub Studio")
    }

    // MARK: - Static FFI Wiring & Discipline Contract Verification

    func testStaticOwnedFilesWireAllCanonicalWave17To19RFfiExportsUnder800Lines() throws {
        let expectations: [(path: String, markers: [String])] = [
            ("Sources/Features/Threads/MobileWireFeedBridge.swift", [
                "GoatClientCore.wireProjectThreadPageJson",
                "handle.applyThreadCaughtUpJson",
                "handle.replayGapState",
                "handle.beginHistoryBackfill",
                "handle.applyHistoryBackfillJson",
                "handle.failHistoryBackfill",
                "handle.reconcilePageReadWithReplayGap",
                "handle.noteThreadWindowEvicted",
                "handle.clearReplayGap",
            ]),
            ("Sources/Features/Threads/LiveGoatCoreClientThreadPageProjection.swift", [
                "#if canImport(GoatClientCore)",
                "MobileWireFeedBridge.projectThreadPageJSON",
            ]),
            ("Sources/Features/Threads/LiveGoatCoreClientThreadPageProjection+Helpers.swift", [
                "GoatClientCore.wireExtractInheritedInputRoleJson",
            ]),
            ("Sources/Features/Threads/LiveGoatCoreClient+ThreadHistoryPagination.swift", [
                "GoatClientCore.wireParseRemoteThreadId",
                "backfillCoordinator.beginHistoryBackfill",
                "backfillCoordinator.applyHistoryBackfillJSON",
                "backfillCoordinator.failHistoryBackfill",
                "backfillCoordinator.reconcilePageReadWithReplayGap",
            ]),
            ("Sources/Navigation/GoatDeepLink.swift", [
                "GoatClientCore.normalizePushPayloadJson",
                "GoatClientCore.parseDeepLinkUrl",
            ]),
            ("Sources/Core/Push/LiveGoatCoreClient+PresenceAndPush.swift", [
                "GoatDeepLink.fromNotificationUserInfo",
                "GoatClientCore.DeepLinkRouterHandle",
            ]),
            ("Sources/Core/Transport/LiveGoatCoreClientPairing.swift", [
                "GoatClientCore.parsePairingLinkJson",
                "MobileWireRoutingBridge.resolvePenRelays",
            ]),
        ]

        for entry in expectations {
            let url = Self.mobileIOSRoot.appendingPathComponent(entry.path)
            let contents = try String(contentsOf: url, encoding: .utf8)
            let lineCount = contents.split(separator: "\n", omittingEmptySubsequences: false).count
            XCTAssertLessThan(lineCount, 800, "\(entry.path) must stay strictly < 800L (got \(lineCount))")
            XCTAssertFalse(contents.contains("as!"), "\(entry.path) must not contain force-casts")
            for marker in entry.markers {
                XCTAssertTrue(contents.contains(marker), "\(entry.path) must wire canonical FFI export '\(marker)'")
            }
        }
    }
}

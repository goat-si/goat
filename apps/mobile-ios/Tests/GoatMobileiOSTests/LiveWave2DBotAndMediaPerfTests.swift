import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import WebKit
import XCTest
@testable import GoatMobileiOSCore

/// Deterministic verification suite for combined lane iOS-Wave2-D:
/// - Deliverable 1: iOS-TF5-D parity vs RN (GOAT Bot Full, Create Bot, Routines History, Proactive Briefings, BotSettings)
/// - Deliverable 2: iOS-Perf-E (incremental `.appendText` killing per-delta `read_page` RPCs, cached pin store,
///   hoisted regexes, deferred `reloadHome()`, workspace seeding, pagination/row cap, `onDisappear` cancel, parallel 21-host list)
/// - Deliverable 3: Remaining iOS-Perf-F image/media surfaces (off-main `GoatImageCache` + disk cache,
///   `AVAssetImageGenerator.maximumSize`, `FileWebPreview` `WKWebView` pooling, `PenHttpConcurrencyLimiter`)
/// - Real-iPhone Build 5 QA Bugs #1–#5 regression coverage.
final class LiveWave2DBotAndMediaPerfTests: XCTestCase {
    // MARK: - Helpers

    private static func buildSamplePenQrV2Base64URL(
        nodeByte: UInt8,
        pubByte: UInt8,
        relay: String = "wss://158-180-76-7.sslip.io",
        directIPv4: [UInt8] = [100, 64, 1, 9],
        directPort: UInt16 = 47021,
        expiresAt: UInt32 = UInt32(Date().timeIntervalSince1970) + 600
    ) -> String {
        var bytes: [UInt8] = [2]
        bytes.append(contentsOf: Array(repeating: nodeByte, count: 16))
        bytes.append(contentsOf: Array(repeating: pubByte, count: 32))
        bytes.append(contentsOf: Array(repeating: 0x33, count: 32))
        bytes.append(UInt8((expiresAt >> 24) & 0xFF))
        bytes.append(UInt8((expiresAt >> 16) & 0xFF))
        bytes.append(UInt8((expiresAt >> 8) & 0xFF))
        bytes.append(UInt8(expiresAt & 0xFF))
        let relayASCII = Array(relay.utf8)
        bytes.append(1)
        bytes.append(UInt8(relayASCII.count))
        bytes.append(contentsOf: relayASCII)
        bytes.append(1)
        bytes.append(4)
        bytes.append(contentsOf: directIPv4)
        bytes.append(UInt8((directPort >> 8) & 0xFF))
        bytes.append(UInt8(directPort & 0xFF))
        return Data(bytes).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    private func pairAndConnect(
        client: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge,
        environmentID: String,
        label: String,
        nodeByte: UInt8 = 0x11,
        pubByte: UInt8 = 0x21
    ) async throws -> String {
        bridge.pairHttpResponder = { method, _, _ in
            if method == "POST" {
                return PenPairingHttpResponse(status: 202, bodyText: #"{"pending":true}"#)
            }
            return PenPairingHttpResponse(
                status: 200,
                bodyText: #"{"deviceId":"dev-\#(environmentID)","environmentId":"\#(environmentID)","label":"\#(label)"}"#
            )
        }
        let qr = "goat2://pair?pen=\(Self.buildSamplePenQrV2Base64URL(nodeByte: nodeByte, pubByte: pubByte))"
        _ = try await client.pairMachine(input: .pairingURI(qr))
        await client.waitForDrainIdle()
        let sock = try XCTUnwrap(bridge.openedSockets.last(where: { $0.socketID.contains(environmentID) })?.socketID)
        bridge.emitInboundFrame(
            environmentID: environmentID,
            socketID: sock,
            rawJSON: #"{"type":"phone_hello","environmentId":"\#(environmentID)","label":"\#(label)","trustLevel":"owner","scopes":["orchestration:read","orchestration:operate","settings:write","account:manage"]}"#
        )
        bridge.emitInboundFrame(
            environmentID: environmentID,
            socketID: sock,
            rawJSON: #"{"type":"host_status","subId":"hs","botChatTabs":true,"mobileRoutineCrud":true,"botModelPolicy":true}"#
        )
        await client.waitForDrainIdle()
        return sock
    }

    private func makeLiveClient() -> (LiveGoatCoreClient, FakeNativeClientBridge, NativePairedMachineStore) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend())
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        return (client, bridge, store)
    }

    private func emitMainBot(
        bridge: FakeNativeClientBridge,
        environmentID: String,
        socketID: String,
        botID: String = "goat",
        name: String = "GOAT",
        role: String = "main",
        sessionThreadID: String = "thr-bot-main",
        shape: String = "goat",
        color: String = "#64748B",
        goat: Bool = true,
        imageURL: String? = nil,
        imageCrop: String? = nil
    ) {
        var face: [String: Any] = ["shape": shape, "color": color, "goat": goat]
        if let imageURL { face["imageUrl"] = imageURL }
        if let imageCrop { face["imageCrop"] = imageCrop }
        let frame: [String: Any] = [
            "type": "bot_changed",
            "subId": "c",
            "bot": [
                "botId": botID,
                "role": role,
                "name": name,
                "purpose": "Main",
                "sessionThreadId": sessionThreadID,
                "face": face,
                "defaultModelSelection": [
                    "instanceId": "codex",
                    "model": "gpt-5.4",
                ],
            ],
        ]
        let raw = LiveGoatCoreClientProjections.encodeJSON(frame)
        bridge.emitInboundFrame(environmentID: environmentID, socketID: socketID, rawJSON: raw)
    }

    private static func makeSampleTIFFData(width: Int = 32, height: Int = 24) -> Data? {
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        ctx.setFillColor(red: 0.2, green: 0.5, blue: 0.9, alpha: 1)
        ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
        guard let cg = ctx.makeImage() else { return nil }
        let out = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(out, UTType.tiff.identifier as CFString, 1, nil) else {
            return nil
        }
        CGImageDestinationAddImage(dest, cg, nil)
        guard CGImageDestinationFinalize(dest) else { return nil }
        return out as Data
    }

    // MARK: - Deliverable 1 (TF5-D) Tests

    func testCreateBotProfileRPCAndCutoverForwardingAndRoutes() async throws {
        let (client, bridge, _) = makeLiveClient()
        let sock = try await pairAndConnect(client: client, bridge: bridge, environmentID: "env-studio", label: "Studio")
        emitMainBot(bridge: bridge, environmentID: "env-studio", socketID: sock)
        await client.waitForDrainIdle()

        bridge.rpcResponder = { method, _ in
            if method == "create_bot" {
                return (
                    true,
                    ##"{"bot":{"botId":"bot-irene","role":"member","name":"아이린","purpose":"Design reviewer","sessionThreadId":"thr-irene","face":{"shape":"cat","color":"#2563EB","goat":false}}}"##,
                    nil
                )
            }
            return (true, "{}", nil)
        }

        let pdGate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let gate = BootstrapCutoverGate(
            migrator: LegacyExpoSecureStoreMigrator(
                reader: LegacyExpoSecureStoreReader(backend: InMemoryKeychainBackend(), protectedDataGate: pdGate),
                protectedDataGate: pdGate,
                localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/create.db")
            )
        )
        _ = await gate.awaitMigration(waitForUnlock: false)
        let gated = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)

        let req = NewBotRequest(
            machineID: "env-studio",
            name: "아이린",
            purpose: "Design reviewer",
            shapeID: "cat",
            colorHex: "#2563EB"
        )
        let created = try await gated.createBotProfile(req)
        XCTAssertEqual(created.botID, "env-studio::bot-irene")
        XCTAssertEqual(created.machineID, "env-studio")
        XCTAssertEqual(created.sessionThreadID, "thr-irene")

        let rpc = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "create_bot" }))
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON))
        XCTAssertEqual(params["name"] as? String, "아이린")
        let face = try XCTUnwrap(params["face"] as? [String: Any])
        XCTAssertEqual(face["shape"] as? String, "cat")
        XCTAssertEqual(face["goat"] as? Bool, false)
        let modelSel = try XCTUnwrap(params["modelSelection"] as? [String: Any])
        XCTAssertEqual(modelSel["model"] as? String, "gpt-5.4", "New bot must inherit main bot defaultModelSelection")

        await MainActor.run {
            let liveWorkspace = WorkspaceViewModel(client: gated, identity: .preview)
            XCTAssertNotNil(BotsTabRoutes.attached(to: liveWorkspace).createBot, "Live clients must enable Create Bot")
            let previewWorkspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
            XCTAssertNil(BotsTabRoutes.attached(to: previewWorkspace).createBot, "Preview client keeps createBot nil")
        }
    }

    func testRunSettingsBotProactiveUsesForceIncludeRecentTrue() async throws {
        let (client, bridge, _) = makeLiveClient()
        _ = try await pairAndConnect(client: client, bridge: bridge, environmentID: "env-studio", label: "Studio")
        bridge.rpcResponder = { method, _ in
            guard method == "proactive_action" else { return (true, "{}", nil) }
            return (true, #"{"proactive":{"message":"Briefing ready"}}"#, nil)
        }

        _ = try await client.runSettingsBotProactive(environmentID: "env-studio")
        let rpc = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "proactive_action" }))
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON))
        let action = try XCTUnwrap(params["action"] as? [String: Any])
        XCTAssertEqual(action["action"] as? String, "run_now")
        XCTAssertEqual(action["forceIncludeRecent"] as? Bool, true)
    }

    func testSaveSettingsBotProfileUpdatesGoatFlagAndClearsImageCropAndColor() async throws {
        let (client, bridge, _) = makeLiveClient()
        let sock = try await pairAndConnect(client: client, bridge: bridge, environmentID: "env-studio", label: "Studio")
        emitMainBot(
            bridge: bridge,
            environmentID: "env-studio",
            socketID: sock,
            shape: "goat",
            color: "#2563EB",
            goat: true,
            imageURL: "/api/bots/avatars/old.png",
            imageCrop: "50,50,100"
        )
        await client.waitForDrainIdle()
        bridge.rpcResponder = { method, _ in
            if method == "update_bot" {
                return (true, #"{"bot":{"botId":"goat"}}"#, nil)
            }
            return (true, "{}", nil)
        }

        try await client.saveSettingsBotProfile(
            environmentID: "env-studio",
            botID: "goat",
            update: SettingsBotProfileUpdate(
                name: nil,
                avatarImageURL: nil,
                colorChanged: true,
                color: nil,
                avatarImageChanged: true,
                avatar: "cat"
            )
        )

        let rpc = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "update_bot" }))
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON))
        let face = try XCTUnwrap(params["face"] as? [String: Any])
        XCTAssertEqual(face["shape"] as? String, "cat")
        XCTAssertEqual(face["goat"] as? Bool, false, "Switching avatar away from goat must set goat=false")
        XCTAssertEqual(face["color"] as? String, "#64748B", "Clearing color must reset to default hex #64748B")
        XCTAssertNil(face["imageUrl"], "Clearing avatar image must omit imageUrl")
        XCTAssertNil(face["imageCrop"], "Clearing avatar image must also omit stale imageCrop")
    }

    func testProactiveBriefingLoadDismissSnoozeMuteAndForwarding() async throws {
        let (client, bridge, _) = makeLiveClient()
        let sock = try await pairAndConnect(client: client, bridge: bridge, environmentID: "env-studio", label: "Studio")
        emitMainBot(bridge: bridge, environmentID: "env-studio", socketID: sock)
        await client.waitForDrainIdle()

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "read_page":
                return (true, #"{"lines":[],"hasMore":false}"#, nil)
            case "proactive_action":
                let action = (params["action"] as? [String: Any])?["action"] as? String
                if action == "list_briefings" {
                    return (true, #"""
                    {
                      "proactive": {
                        "briefings": [
                          {
                            "id": "br-42",
                            "botId": "goat",
                            "kind": "morning_briefing",
                            "trigger": "schedule",
                            "title": "Morning check",
                            "summary": "2 items need attention",
                            "readAtMs": null,
                            "dismissedAtMs": null,
                            "sourcesScanned": ["github", "threads"],
                            "incompleteSources": [],
                            "items": [
                              {
                                "causeKey": "github:goat-si/goat#123",
                                "sourceKind": "github",
                                "muteSourceId": "goat-si/goat",
                                "sourceLabel": "GitHub",
                                "title": "PR #123 needs review",
                                "summary": "CI passed",
                                "whySurfaced": "Assigned to you",
                                "externalUrl": "https://github.com/goat-si/goat/pull/123"
                              }
                            ]
                          }
                        ]
                      }
                    }
                    """#, nil)
                }
                return (true, #"{"proactive":{"ok":true}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let scopedBotID = HostScopedThreadID.format(environmentID: "env-studio", threadID: "goat")
        let snap = try await client.goatBotLoadChat(botID: scopedBotID, chatID: "thr-bot-main")
        let briefing = try XCTUnwrap(snap.briefing, "Main bot chat load must attach unread proactive briefing")
        XCTAssertEqual(briefing.id, "br-42")
        XCTAssertEqual(briefing.items.count, 1)

        try await client.goatBotSnoozeBriefingItem(
            botID: scopedBotID,
            briefingID: "br-42",
            causeKey: "github:goat-si/goat#123",
            duration: .oneHour
        )
        try await client.goatBotMuteBriefingItem(
            botID: scopedBotID,
            briefingID: "br-42",
            causeKey: "github:goat-si/goat#123"
        )
        try await client.goatBotDismissBriefing(botID: scopedBotID, briefingID: "br-42")

        let actions = bridge.recordedRPCs
            .filter { $0.method == "proactive_action" }
            .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON)?["action"] as? [String: Any] }
        XCTAssertTrue(actions.contains(where: { ($0["action"] as? String) == "snooze_item" && ($0["causeKey"] as? String) == "github:goat-si/goat#123" }))
        XCTAssertTrue(actions.contains(where: { ($0["action"] as? String) == "mute_source" && ($0["kind"] as? String) == "github" && ($0["sourceId"] as? String) == "goat-si/goat" && ($0["muted"] as? Bool) == true }))
        XCTAssertTrue(actions.contains(where: { ($0["action"] as? String) == "dismiss_briefing" && ($0["briefingId"] as? String) == "br-42" }))

        let pdGate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let gate = BootstrapCutoverGate(
            migrator: LegacyExpoSecureStoreMigrator(
                reader: LegacyExpoSecureStoreReader(backend: InMemoryKeychainBackend(), protectedDataGate: pdGate),
                protectedDataGate: pdGate,
                localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/wave2d.db")
            )
        )
        _ = await gate.awaitMigration(waitForUnlock: false)
        let gated = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)
        try await gated.goatBotDismissBriefing(botID: scopedBotID, briefingID: "br-42")
    }

    func testRoutinesHistoryDecodingSucceededNormalizationAndBotThreadFilter() async throws {
        let (client, bridge, _) = makeLiveClient()
        let sock = try await pairAndConnect(client: client, bridge: bridge, environmentID: "env-studio", label: "Studio")
        emitMainBot(bridge: bridge, environmentID: "env-studio", socketID: sock, sessionThreadID: "thr-bot-main")
        await client.waitForDrainIdle()

        bridge.rpcResponder = { method, _ in
            if method == "list_scheduled_tasks" {
                return (true, #"""
                {
                  "scheduledTasks": [
                    {
                      "scheduledTaskId": "rt-mine",
                      "projectId": "goat2-folder:/",
                      "boundThreadId": "thr-bot-main",
                      "title": "Morning check-in",
                      "prompt": "Check overnight runs",
                      "enabled": true,
                      "schedule": { "type": "interval", "everyMs": 3600000 },
                      "lastRunAt": "2026-12-20T09:00:00Z",
                      "lastRun": { "status": "succeeded", "dispatchStatus": "dispatched", "firingId": "f-2" },
                      "recentRuns": [
                        {
                          "firingId": "f-1",
                          "status": "failed",
                          "dispatchStatus": "failed",
                          "origin": "manual",
                          "requestedAt": "2026-12-19T09:00:00Z",
                          "completedAt": "2026-12-19T09:01:00Z",
                          "error": "Host busy"
                        },
                        {
                          "firingId": "f-2",
                          "status": "succeeded",
                          "notificationSuppressed": true,
                          "origin": "schedule",
                          "requestedAt": "2026-12-20T09:00:00Z",
                          "completedAt": "2026-12-20T09:00:12Z"
                        }
                      ]
                    },
                    {
                      "scheduledTaskId": "rt-other-bot",
                      "projectId": "goat2-folder:/",
                      "boundThreadId": "thr-other-bot",
                      "title": "Unrelated bot routine",
                      "prompt": "Do not leak",
                      "enabled": true,
                      "schedule": { "type": "interval", "everyMs": 3600000 }
                    }
                  ]
                }
                """#, nil)
            }
            return (true, "{}", nil)
        }

        let scopedBotID = HostScopedThreadID.format(environmentID: "env-studio", threadID: "goat")
        let home = try await client.goatBotLoadHome(botID: scopedBotID)
        XCTAssertEqual(home.routines.map(\.id), ["rt-mine"], "Must filter routines to target bot boundThreadId")
        let routine = try XCTUnwrap(home.routines.first)
        XCTAssertEqual(routine.lastRun?.status, "completed", "succeeded must normalize to completed")
        XCTAssertEqual(routine.recentRuns.count, 2, "recentRuns must be decoded for routine history strip")
        XCTAssertEqual(routine.recentRuns.last?.status, "completed")
        XCTAssertEqual(routine.recentRuns.last?.quiet, true)
        XCTAssertEqual(routine.recentRuns.first?.dispatchFailed, true)
        XCTAssertEqual(routine.recentRuns.first?.replyText, "Host busy")
    }

    // MARK: - Real-iPhone Build 5 QA Bug #1–#5 Regression Tests

    func testBuild5Bug1_HubSendIncludesExpectedPoolOwnerWhenPoolOwnerNodeIDMatchesEnvironmentID() async throws {
        let (client, bridge, store) = makeLiveClient()
        let sock = try await pairAndConnect(client: client, bridge: bridge, environmentID: "env-mbp-hub", label: "MBP Hub")
        let penTransportNodeID = try XCTUnwrap(store.loadPairedMachines().first?.nodeID)
        XCTAssertNotEqual(penTransportNodeID, "env-mbp-hub", "Real paired hosts have distinct Pen transport nodeID vs MachineRef environmentID")

        // Real host puts MachineRef.nodeId (== phone_hello.environmentId == "env-mbp-hub") into poolOwner.nodeId.
        bridge.emitInboundFrame(
            environmentID: "env-mbp-hub",
            socketID: sock,
            rawJSON: #"""
            {
              "type": "host_status",
              "subId": "hs",
              "botChatTabs": true,
              "poolOwner": {
                "v": 1,
                "phase": "ready",
                "clusterId": "cluster-real",
                "nodeId": "env-mbp-hub",
                "generation": "12",
                "rosterRevision": "5",
                "roster": { "origin/goat": "goat" }
              }
            }
            """#
        )
        emitMainBot(bridge: bridge, environmentID: "env-mbp-hub", socketID: sock)
        bridge.emitInboundFrame(environmentID: "env-mbp-hub", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        bridge.rpcResponder = { method, _ in
            if method == "send_input" { return (true, #"{"inputId":"in-real-1"}"#, nil) }
            return (true, "{}", nil)
        }

        let scopedBotID = HostScopedThreadID.format(environmentID: "env-mbp-hub", threadID: "goat")
        try await client.goatBotSend(
            botID: scopedBotID,
            chatID: "thr-bot-main",
            text: "ㅎㅇ",
            attachments: [],
            clientKey: "key-1"
        )

        let sendRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "send_input" }))
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sendRPC.paramsJSON))
        let expected = try XCTUnwrap(
            params["expectedPoolOwner"] as? [String: Any],
            "Build 5 Bug #1: send_input MUST carry expectedPoolOwner when poolOwner.nodeId == environmentID"
        )
        XCTAssertEqual(expected["nodeId"] as? String, "env-mbp-hub")
        XCTAssertEqual(expected["generation"] as? String, "12")
    }

    func testBuild5Bug2_ProjectionDropsProviderEchoesProjectsCheckpointsArtifactsAndRendersKoreanBold() throws {
        let pageJSON = #"""
        {
          "hasMore": true,
          "lines": [
            {
              "seq": 10,
              "type": "checkpoint",
              "fold": {
                "openApprovals": [
                  {
                    "requestId": "req-cp-1",
                    "kind": "command",
                    "title": "Run build",
                    "approval": { "kind": "command", "command": "swift test" }
                  }
                ]
              }
            },
            {
              "seq": 11,
              "type": "item.completed",
              "item": {
                "id": "echo-1",
                "type": "user_message",
                "createdBy": "user",
                "creationSource": "provider",
                "text": "[GOAT: the agent in GOAT thread \"t1\" sent this message, not the user.]\n**결론: 괜찮음**"
              }
            },
            {
              "seq": 12,
              "type": "item.completed",
              "item": {
                "id": "echo-mcp",
                "type": "user_message",
                "createdBy": "user",
                "creationSource": "mcp",
                "text": "Internal MCP handoff"
              }
            },
            {
              "seq": 13,
              "type": "item.completed",
              "item": {
                "id": "bot-kr-1",
                "type": "assistant_message",
                "text": "**오히려 괜찮은 점**: 어떻게 **하느냐**가 중요해.\n**결론: 바로 진행**"
              }
            },
            {
              "seq": 14,
              "type": "artifact.created",
              "artifact": {
                "artifactId": "art-7",
                "title": "Architecture Plan",
                "version": 2
              }
            },
            {
              "seq": 15,
              "type": "turn.failed",
              "message": "Provider rate limit reached"
            }
          ]
        }
        """#

        let snap = GoatBotPageProjection.project(
            pageJSON: pageJSON,
            activeMarkdownOverride: nil,
            botID: "env-studio::goat",
            chatID: "thr-bot-main",
            canOperate: true
        )

        XCTAssertTrue(snap.hasMoreHistory)
        XCTAssertEqual(snap.oldestSeq, 10)
        XCTAssertEqual(snap.approvals.map(\.requestID), ["req-cp-1"], "Checkpoint open approvals must be recovered")
        XCTAssertFalse(snap.rows.contains(where: { $0.kind == .user }), "Provider/MCP echoed notices must NOT render as .user bubbles")

        let krReply = try XCTUnwrap(snap.rows.first(where: { $0.id == "bot-kr-1" }))
        XCTAssertEqual(krReply.kind, .bot)
        let rendered = ThreadInlineMarkdownRenderer.attributedString(
            for: krReply.text,
            palette: .light,
            baseFont: .callout,
            baseColor: .primary
        )
        XCTAssertFalse(String(rendered.characters).contains("**"), "Korean bold adjacent to particle must strip raw ** markers")

        XCTAssertTrue(snap.rows.contains(where: {
            if case .artifact(let ref) = $0.kind { return ref.artifactID == "art-7" && ref.version == 2 }
            return false
        }), "Artifacts must project as .artifact rows")
        XCTAssertTrue(snap.rows.contains(where: { $0.kind == .bot && $0.isFailure }), "turn.failed must project with isFailure=true")
    }

    func testBuild5Bug3_PinnedRowChunkingAndMemberBotFaceNeverFallsBackToGoatMark() {
        let entries = [
            BotRosterEntry(id: "goat", kind: .main),
            BotRosterEntry(id: "shuffle", kind: .member),
            BotRosterEntry(id: "irene", kind: .member),
            BotRosterEntry(id: "new", kind: .member),
        ]
        XCTAssertEqual(BotsRosterColumn.chunkedPinnedEntries(Array(entries.prefix(1)), rowSize: 3).map(\.count), [1])
        XCTAssertEqual(BotsRosterColumn.chunkedPinnedEntries(Array(entries.prefix(2)), rowSize: 3).map(\.count), [2])
        XCTAssertEqual(BotsRosterColumn.chunkedPinnedEntries(entries, rowSize: 3).map(\.count), [3, 1])

        // Member bot carrying legacy `isGoat: true` must NEVER fall back to generic black goat mark.
        let legacyMemberFace = BotFaceDescriptor(shape: "square", color: "#2563EB", isGoat: true, imageURL: nil, imageCrop: nil)
        let memberFallback = BotFaceResolvedPresentation.resolveFallback(
            face: legacyMemberFace,
            botID: "env-1::shuffle",
            isMain: false
        )
        if case .preset(let preset, let colorHex) = memberFallback {
            XCTAssertEqual(preset.id, "squircle", "\"square\" alias must resolve to squircle preset")
            XCTAssertEqual(colorHex, "#2563EB")
        } else {
            XCTFail("Member bot must resolve to colored preset, got \(memberFallback)")
        }

        // Main bot with `isGoat: true` still keeps `.goatMark`.
        let mainFallback = BotFaceResolvedPresentation.resolveFallback(
            face: BotFaceDescriptor(shape: "goat", color: "#64748B", isGoat: true),
            botID: "env-1::goat",
            isMain: true
        )
        XCTAssertEqual(mainFallback, .goatMark)
    }

    @MainActor
    func testBuild5Bug4_BotRosterDiskCacheHydratesOfflineSanitizedRosterAndRespectsTTL() {
        let suiteName = "goat.wave2d.rostercache.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let baseNow = Date(timeIntervalSince1970: 1_766_200_000)
        let machine = MachineSummary(
            id: "env-mbp",
            name: "jun's MacBook Pro",
            transportLabel: "Pen",
            status: .offline,
            activeThreadCount: 0
        )
        let liveBots = [
            BotRosterItem(
                id: "env-mbp::goat",
                name: "GOAT",
                roleSummary: "Main assistant",
                machineID: "env-mbp",
                activityState: .working,
                needsYou: true,
                unreadCount: 3,
                activeThreadID: "thr-main",
                isOwnedAgent: true,
                ownedAskCount: 2,
                workingStartedAt: baseNow,
                latestAnswerExcerpt: "Working on build",
                face: BotFaceDescriptor(shape: "goat", color: "#18181B", isGoat: true)
            ),
        ]

        let vm1 = BotsViewModel(rosterCache: BotRosterDiskCache(defaults: defaults), computerID: "env-mbp")
        vm1.recordLiveRoster(liveBots, now: baseNow)

        // Fresh cold-start ViewModel hydrates cached bots immediately with offline-sanitized runtime flags.
        let vm2 = BotsViewModel(rosterCache: BotRosterDiskCache(defaults: defaults), computerID: "env-mbp")
        let hydrated = vm2.cachedOfflineBots(for: [machine], now: baseNow.addingTimeInterval(3_600))
        XCTAssertEqual(hydrated.count, 1)
        XCTAssertEqual(hydrated[0].name, "GOAT")
        XCTAssertEqual(hydrated[0].activityState, BotActivityState.offline)
        XCTAssertFalse(hydrated[0].needsYou)
        XCTAssertEqual(hydrated[0].unreadCount, 0)
        XCTAssertEqual(hydrated[0].ownedAskCount, 0)
        XCTAssertNil(hydrated[0].latestAnswerExcerpt)

        // Past 7-day TTL returns empty.
        let expired = BotRosterDiskCache(defaults: defaults).loadOfflineBots(
            scopeKey: "env-mbp",
            machines: [machine],
            now: baseNow.addingTimeInterval(BotRosterDiskCache.ttlSeconds + 60)
        )
        XCTAssertTrue(expired.isEmpty)

        // C-Gate R1 P1 #6: unpaired machines are strictly filtered out and scopes never bleed.
        let otherMachine = MachineSummary(
            id: "env-other",
            name: "Other Mac",
            transportLabel: "Pen",
            status: .offline,
            activeThreadCount: 0
        )
        let unpairedFiltered = BotRosterDiskCache(defaults: defaults).loadOfflineBots(
            scopeKey: "env-mbp",
            machines: [otherMachine],
            now: baseNow.addingTimeInterval(60)
        )
        XCTAssertTrue(unpairedFiltered.isEmpty, "Unpaired machine bots must be filtered out")
        let crossScope = BotRosterDiskCache(defaults: defaults).loadOfflineBots(
            scopeKey: "env-other",
            machines: [machine, otherMachine],
            now: baseNow.addingTimeInterval(60)
        )
        XCTAssertTrue(crossScope.isEmpty, "Different scope must not bleed env-mbp cached bots")
    }

    func testBuild5Bug5_SentAttachmentRemotePrefixAutoRetryDedupDiskCacheAndConcurrencyCap() async throws {
        // 1. LiveGoatCoreClient.resolveSentMediaTarget parses `goat2-remote:<node>:<thread>`.
        let (client, bridge, _) = makeLiveClient()
        _ = try await pairAndConnect(client: client, bridge: bridge, environmentID: "env-hub", label: "Hub")
        let remoteTarget = try client.resolveSentMediaTarget(
            thread: GoatThreadRef(environmentId: "env-hub", threadId: "goat2-remote:node-remote-9:thr-inner-77")
        )
        XCTAssertEqual(remoteTarget.transportEnvironmentID, "env-hub")
        XCTAssertEqual(remoteTarget.threadEnvironmentID, "node-remote-9")
        XCTAssertEqual(remoteTarget.rawThreadID, "thr-inner-77")
        XCTAssertEqual(remoteTarget.remoteMachine?.nodeID, "node-remote-9")

        // 2. SentAttachmentImageModel auto-retries transient failure and persists through SentAttachmentByteCache.
        final class FlakyAttachmentLoader: SentAttachmentLoading, @unchecked Sendable {
            private let lock = NSLock()
            private var attempts = 0
            private let failCount: Int
            let payload: Data

            init(failCount: Int, payload: Data) {
                self.failCount = failCount
                self.payload = payload
            }

            var callCount: Int { lock.withLock { attempts } }

            func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data {
                let current = lock.withLock { () -> Int in
                    attempts += 1
                    return attempts
                }
                if current <= failCount {
                    throw GoatCoreError.rpcFailure(message: "Transient cold Pen dial failure")
                }
                return payload
            }
        }

        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("wave2d-sent-cache-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let payload = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        let threadRef = GoatThreadRef(environmentId: "env-hub", threadId: "thr-1")
        let attachment = ThreadMessageAttachment(id: "att-1", kind: .image, name: "photo.png", mimeType: "image/png", sizeBytes: payload.count)
        let flakyLoader = FlakyAttachmentLoader(failCount: 2, payload: payload)
        let cache1 = SentAttachmentByteCache(diskDirectory: tempDir)

        let model = await MainActor.run {
            SentAttachmentImageModel(cache: cache1, retryDelaysNanoseconds: [0, 0, 0])
        }
        await model.load(loader: flakyLoader, thread: threadRef, attachment: attachment)
        let stateAfterRetry = await MainActor.run { model.state }
        XCTAssertEqual(stateAfterRetry, .loaded(payload), "Auto-retry must recover after 2 transient failures")
        XCTAssertEqual(flakyLoader.callCount, 3)

        // Fresh cache pointing at same disk dir serves from L2 disk cache with ZERO network calls.
        let cache2 = SentAttachmentByteCache(diskDirectory: tempDir)
        let zeroCallLoader = FlakyAttachmentLoader(failCount: 99, payload: Data())
        let diskBytes = try await cache2.load(thread: threadRef, attachment: attachment) {
            try await zeroCallLoader.loadSentAttachment(thread: threadRef, attachment: attachment)
        }
        XCTAssertEqual(diskBytes, payload)
        XCTAssertEqual(zeroCallLoader.callCount, 0)

        // 3. PenHttpConcurrencyLimiter strictly caps peak concurrency at 2.
        let limiter = PenHttpConcurrencyLimiter(maxConcurrent: 2)
        final class PeakCounter: @unchecked Sendable {
            private let lock = NSLock()
            private var current = 0
            private var peak = 0
            func enter() {
                lock.withLock {
                    current += 1
                    peak = max(peak, current)
                }
            }
            func leave() { lock.withLock { current -= 1 } }
            var maxObserved: Int { lock.withLock { peak } }
        }
        let peak = PeakCounter()
        try await withThrowingTaskGroup(of: Void.self) { group in
            for _ in 0..<6 {
                group.addTask {
                    try await limiter.withPermit {
                        peak.enter()
                        await Task.yield()
                        await Task.yield()
                        peak.leave()
                    }
                }
            }
            try await group.waitForAll()
        }
        XCTAssertLessThanOrEqual(peak.maxObserved, 2, "PenHttpConcurrencyLimiter must never exceed maxConcurrent=2")
    }

    // MARK: - Deliverable 2 (Perf-E) Tests

    func testGoatBotChatEventsEmitsIncrementalAppendTextWithoutPerDeltaReadPage() async throws {
        let (client, bridge, _) = makeLiveClient()
        let sock = try await pairAndConnect(client: client, bridge: bridge, environmentID: "env-studio", label: "Studio")
        emitMainBot(bridge: bridge, environmentID: "env-studio", socketID: sock, sessionThreadID: "thr-bot-main")
        await client.waitForDrainIdle()

        bridge.rpcResponder = { method, _ in
            if method == "read_page" {
                return (true, #"{"lines":[],"hasMore":false}"#, nil)
            }
            return (true, "{}", nil)
        }

        let scopedBotID = HostScopedThreadID.format(environmentID: "env-studio", threadID: "goat")
        let scopedThreadID = HostScopedThreadID.format(environmentID: "env-studio", threadID: "thr-bot-main")
        let stream = client.goatBotChatEvents(botID: scopedBotID, chatID: "thr-bot-main")

        let collector = Task {
            var events: [GoatBotStreamEvent] = []
            for try await event in stream {
                events.append(event)
                if case .finishRow = event { break }
            }
            return events
        }

        // Let the stream's async task attach its NotificationCenter observer before emitting deltas.
        for _ in 0..<8 { await Task.yield() }

        let chunks = ["Hello", " ", "world", "!", ""]
        var offset: UInt64 = 0
        for (idx, chunk) in chunks.enumerated() {
            let isFinal = idx == chunks.count - 1
            NotificationCenter.default.post(
                name: .goatLiveThreadDidChange,
                object: client,
                userInfo: [
                    "threadId": scopedThreadID,
                    "rawThreadId": "thr-bot-main",
                    "environmentId": "env-studio",
                    "deltaItemId": "item-stream-1",
                    "deltaOffsetUtf16": offset,
                    "deltaText": chunk,
                    "deltaIsFinal": isFinal,
                    "deltaRevision": UInt64(idx + 1),
                ]
            )
            offset += UInt64(chunk.utf16.count)
            await Task.yield()
        }

        let collected = try await collector.value
        let appendCount = collected.filter {
            if case .appendText = $0 { return true }
            return false
        }.count
        let readPageCount = bridge.recordedRPCs.filter { $0.method == "read_page" }.count
        XCTAssertEqual(appendCount, 3, "Must emit 3 incremental .appendText events after initial .insertRow")
        XCTAssertEqual(readPageCount, 0, "Streaming deltas must NOT trigger per-delta read_page RPCs")
    }

    func testGoatBotListAfterPairing21HostsServesConnectedHostsWithoutListBots() async throws {
        let (client, bridge, _) = makeLiveClient()
        for idx in 1...21 {
            let envID = "env-\(idx)"
            let sock = try await pairAndConnect(
                client: client,
                bridge: bridge,
                environmentID: envID,
                label: "Mac \(idx)",
                nodeByte: UInt8(idx),
                pubByte: UInt8(idx + 40)
            )
            emitMainBot(
                bridge: bridge,
                environmentID: envID,
                socketID: sock,
                botID: idx == 1 ? "goat" : "bot-\(idx)",
                name: idx == 1 ? "GOAT" : "Bot \(idx)",
                role: idx == 1 ? "main" : "member",
                sessionThreadID: "thr-\(idx)"
            )
        }
        await client.waitForDrainIdle()
        let listBotsBefore = bridge.recordedRPCs.filter { $0.method == "list_bots" }.count

        let bots = try await client.goatBotList()
        // The phone holds two sockets: the home machine and the one paired last. The other 19 were released.
        XCTAssertEqual(client.connectedEnvironmentIDs(), ["env-1", "env-21"])
        XCTAssertEqual(bridge.closedSockets.count, 19)
        XCTAssertEqual(bots.map(\.id), ["env-1::goat", "env-21::bot-21"])
        XCTAssertEqual(
            bridge.recordedRPCs.filter { $0.method == "list_bots" }.count,
            listBotsBefore,
            "Pairing 21 hosts must not fire a serial list_bots RPC waterfall"
        )
    }

    func testUserDefaultsBotPinStoreCachesInMemoryWithoutReDecodingEveryRead() {
        let suiteName = "goat.wave2d.pinstore.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let store = UserDefaultsBotPinStore(defaults: defaults)
        store.setPinnedIDs(["bot-a", "bot-b"], for: "mac-1")
        XCTAssertEqual(store.pinnedIDs(for: "mac-1"), ["bot-a", "bot-b"])

        // Overwrite raw UserDefaults behind the store's back: cached store serves from memory.
        defaults.set(Data("{}".utf8), forKey: UserDefaultsBotPinStore.storageKey)
        XCTAssertEqual(store.pinnedIDs(for: "mac-1"), ["bot-a", "bot-b"])

        // Write-through persists to UserDefaults for freshly constructed stores.
        store.setPinnedIDs(["bot-c"], for: "mac-1")
        let freshStore = UserDefaultsBotPinStore(defaults: defaults)
        XCTAssertEqual(freshStore.pinnedIDs(for: "mac-1"), ["bot-c"])
    }

    @MainActor
    func testGoatBotFullViewModelDeferHomeSeedCapsRowsAndCancelsTasks() async {
        let service = ScriptedGoatBotService()
        let vm = GoatBotFullViewModel(service: service, clock: GoatBotFullFixtures.clock, now: { GoatBotFullFixtures.referenceDate })
        vm.deferHomeLoad = true

        let studio = MachineSummary(
            id: "mac-studio",
            name: "mac-studio",
            transportLabel: "Pen",
            status: .online,
            activeThreadCount: 1
        )
        let snapshot = WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: studio,
            machines: [studio],
            bots: [
                BotRosterItem(
                    id: "bot-goat",
                    name: "GOAT",
                    roleSummary: "Main",
                    machineID: "mac-studio",
                    activityState: .idle,
                    needsYou: false,
                    unreadCount: 0,
                    activeThreadID: "chat-main",
                    isOwnedAgent: true
                ),
            ],
            threads: [],
            inboxItems: [],
            librarySections: []
        )
        vm.seed(from: snapshot)
        XCTAssertEqual(vm.bot?.id, "mac-studio::bot-goat", "Seed must populate initial bot synchronously with canonical scoped ID")
        XCTAssertEqual(vm.chatID, "chat-main")

        await vm.start()
        await vm.loadTask?.value
        let homeLoads = await service.count("loadHome")
        XCTAssertEqual(homeLoads, 0, "deferHomeLoad=true must defer reloadHome() until Home sheet opens")
        XCTAssertEqual(vm.homePhase, .idle)

        // Row cap trims oldest rows past maxCachedRows (400).
        let hugeRows = (0..<450).map { i in
            GoatBotChatRow(id: "r-\(i)", kind: .bot, text: "Message \(i)", createdAt: GoatBotFullFixtures.referenceDate)
        }
        vm.replaceRows(hugeRows)
        XCTAssertEqual(vm.rows.count, GoatBotChatSnapshot.maxCachedRows)
        XCTAssertEqual(vm.rows.first?.id, "r-50")
        XCTAssertEqual(vm.rows.last?.id, "r-449")

        // cancelAllTasks cancels active stream & load tasks cleanly and resume recovers from loading.
        vm.cancelAllTasks()
        XCTAssertNil(vm.streamTask)
        XCTAssertNil(vm.loadTask)
        XCTAssertNil(vm.homeTask)
        XCTAssertTrue(vm.needsResumeRefresh)

        // C-Gate R1 P1 #2: cancelling during initial loading resets to .idle so returning never wedges in .loading.
        let vmLoading = GoatBotFullViewModel(service: service, clock: GoatBotFullFixtures.clock, now: { GoatBotFullFixtures.referenceDate })
        await service.hold("listBots")
        let startTask = Task { await vmLoading.start() }
        await service.arrived("listBots")
        vmLoading.cancelAllTasks()
        startTask.cancel()
        await service.release("listBots")
        await startTask.value
        XCTAssertEqual(vmLoading.loadPhase, .idle, "Cancelling during initial load must reset to .idle instead of wedging in .loading or .failed")

        // C-Gate R2 P1: seeded ViewModel must NOT race initial onAppear and must NOT self-cancel start() on resume.
        let vmSeededResume = GoatBotFullViewModel(service: service, clock: GoatBotFullFixtures.clock, now: { GoatBotFullFixtures.referenceDate })
        vmSeededResume.deferHomeLoad = true
        vmSeededResume.seed(from: snapshot)
        // Initial onAppear before .task when needsResumeRefresh == false must be a no-op.
        vmSeededResume.resumeStreamingIfNeeded()
        XCTAssertNil(vmSeededResume.startTask, "Initial onAppear must not race .task when needsResumeRefresh is false")
        XCTAssertEqual(vmSeededResume.loadPhase, .idle)

        // Simulate disappear before first load finished, then re-appear via resumeStreamingIfNeeded().
        vmSeededResume.cancelAllTasks()
        XCTAssertTrue(vmSeededResume.needsResumeRefresh)
        vmSeededResume.resumeStreamingIfNeeded()
        await vmSeededResume.startTask?.value
        await vmSeededResume.loadTask?.value
        XCTAssertEqual(vmSeededResume.loadPhase, .loaded, "Seeded resume must complete start() + loadChat() without self-cancelling")
        XCTAssertEqual(vmSeededResume.bots.count, GoatBotFullFixtures.bots.count, "listBots() must complete and reconcile full roster")
        XCTAssertEqual(vmSeededResume.chats.count, GoatBotFullFixtures.bots.first?.chats.count ?? 0, "Multi-chat tabs must reconcile after seeded resume")

        // C-Gate R2 P2: cold-joining an already-streaming chat drops stale "streaming-tail" when concrete row inserts.
        vmSeededResume.replaceRows([
            GoatBotChatRow(id: "streaming-tail", kind: .bot, text: "Partial", createdAt: GoatBotFullFixtures.referenceDate, isStreaming: true),
        ])
        vmSeededResume.apply(.insertRow(
            GoatBotChatRow(id: "item-real-99", kind: .bot, text: "Partial more", createdAt: GoatBotFullFixtures.referenceDate, isStreaming: true)
        ))
        XCTAssertEqual(vmSeededResume.rows.map(\.id), ["item-real-99"], "Concrete streaming bot row must replace stale streaming-tail")
    }

    // MARK: - Deliverable 3 (Perf-F) Tests

    @MainActor
    func testFileWebViewPoolAndMediaStudioImageIOAndNoSyncDecodes() throws {
        // 1. FileWebViewPool prewarms, checks out clean non-persistent web views, releases, and drains.
        let pool = FileWebViewPool(maxIdleCount: 2)
        pool.prewarm(count: 2)
        XCTAssertEqual(pool.idleCount, 2)
        let checkedOut = pool.checkout()
        XCTAssertFalse(checkedOut.configuration.websiteDataStore.isPersistent)
        XCTAssertEqual(pool.idleCount, 1)
        pool.release(checkedOut)
        pool.drain()
        XCTAssertEqual(pool.idleCount, 0)

        // 2. MediaStudioPromptCapsule ImageIO normalization works cross-platform on macOS SwiftPM.
        let tiff = try XCTUnwrap(Self.makeSampleTIFFData(width: 64, height: 48))
        let normalized = try XCTUnwrap(MediaStudioPromptCapsule.normalizeImageData(tiff, maxPixelDimension: 32))
        XCTAssertEqual(normalized.mimeType, "image/jpeg")
        let size = try XCTUnwrap(GoatImageCache.imagePixelSize(in: normalized.data))
        XCTAssertLessThanOrEqual(max(size.width, size.height), 32)

        // 3. FileVideoPoster sets bounded maximumSize.
        XCTAssertLessThanOrEqual(FileVideoPoster.defaultMaximumSize.width, 960)
        XCTAssertLessThanOrEqual(FileVideoPoster.defaultMaximumSize.height, 960)

        // 4. Regression guard: zero synchronous UIImage(data:), NSImage(data:), or Data(contentsOf:) in Perf-F views.
        let sourcesRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features")

        let filesToAudit = [
            "DevTools/Files/FileScreen.swift",
            "Threads/Detail/SentAttachmentDestination.swift",
            "Threads/Detail/PhotoAttachmentPickerView.swift",
            "Media/Studio/MediaStudioViewer.swift",
            "Media/Studio/MediaStudioPromptCapsule.swift",
            "LiveView/RemoteBrowser/RemoteBrowserThreadFloat.swift",
        ]

        for relative in filesToAudit {
            let content = try String(contentsOf: sourcesRoot.appendingPathComponent(relative), encoding: .utf8)
            XCTAssertFalse(content.contains("UIImage(data:"), "\(relative) must not synchronously call UIImage(data:)")
            XCTAssertFalse(content.contains("NSImage(data:"), "\(relative) must not synchronously call NSImage(data:)")
            XCTAssertFalse(content.contains("Data(contentsOf:"), "\(relative) must not synchronously call Data(contentsOf:)")
        }

        let posterSource = try String(
            contentsOf: sourcesRoot.appendingPathComponent("DevTools/Files/FileVideoPoster.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(posterSource.contains("maximumSize"), "FileVideoPoster must set AVAssetImageGenerator.maximumSize")

        // C-Gate R1 P0 #1: iOS Swift 6 actor deinit safety guard.
        let sentModelSource = try String(
            contentsOf: sourcesRoot.appendingPathComponent("Threads/Detail/SentAttachmentImageModel.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(
            sentModelSource.contains("nonisolated(unsafe) private var memoryObserver"),
            "SentAttachmentByteCache actor deinit requires nonisolated(unsafe) memoryObserver for Swift 6 iOS builds"
        )
    }
}

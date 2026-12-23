import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class LiveTF3GoatBotParityTests: XCTestCase {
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

    private static func pairAndConnect(
        client: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge,
        environmentID: String,
        label: String,
        nodeByte: UInt8,
        pubByte: UInt8
    ) async throws -> (machine: MachineSummary, socketID: String) {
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
        let machine = try await client.pairMachine(input: .pairingURI(qr))
        await client.waitForDrainIdle()
        let sock = try XCTUnwrap(bridge.openedSockets.last(where: { $0.socketID.contains(environmentID) })?.socketID)
        bridge.emitInboundFrame(
            environmentID: environmentID,
            socketID: sock,
            rawJSON: #"{"type":"phone_hello","environmentId":"\#(environmentID)","label":"\#(label)","trustLevel":"owner","scopes":["orchestration:read","orchestration:operate","settings:write"]}"#
        )
        await client.waitForDrainIdle()
        return (machine, sock)
    }

    // MARK: - Bug 1: Model/Provider pill opens Model Picker (not Routines) & shows real provider glyph

    func testBug1_ComposerModelPillDoesNotOpenHomeOrHardcodeNilProvider() throws {
        let file = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Bots/Chat/GoatBotComposerViews.swift")
        let source = try String(contentsOf: file, encoding: .utf8)
        XCTAssertFalse(
            source.contains("viewModel.navigation.openHome()"),
            "Model/provider pill must NEVER open Bot Home / Routines"
        )
        XCTAssertFalse(
            source.contains("GoatProviderGlyph(\n                    provider: nil"),
            "Model/provider pill must NOT hardcode provider: nil"
        )
    }

    // MARK: - Bug 2: Bot send on Pool Hub (local & remote) includes expectedPoolOwner + machine & accepts attachments

    func testBug2_LocalHubManagedBotSendIncludesExpectedPoolOwnerAndAcceptsAttachments() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { method, _ in
            if method == "send_input" {
                return (true, #"{"inputId":"in-server-1"}"#, nil)
            }
            if method == "read_page" {
                return (true, #"{"lines":[]}"#, nil)
            }
            return (false, nil, "local_ui_only")
        }

        let (_, sock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-hub", label: "Hub MBP", nodeByte: 0x11, pubByte: 0x21
        )
        let hubNodeID = try XCTUnwrap(store.loadPairedMachines().first?.nodeID)

        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: sock,
            rawJSON: """
            {"type":"host_status","subId":"hs","botChatTabs":true,
             "poolOwner":{"v":1,"phase":"ready","clusterId":"cluster-alpha","nodeId":"\(hubNodeID)","generation":"7","rosterRevision":"4","roster":{"origin/goat":"goat"}}}
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: sock,
            rawJSON: """
            {"type":"bot_changed","subId":"c","bot":{
              "botId":"goat","role":"main","name":"GOAT","purpose":"Main",
              "sessionThreadId":"thr-goat-main",
              "defaultModelSelection":{"instanceId":"claude-main","model":"claude-opus-4-6"},
              "face":{"shape":"classic","color":"#18181B","goat":true}
            }}
            """
        )
        bridge.emitInboundFrame(environmentID: "env-hub", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        let bots = try await client.goatBotList()
        let goat = try XCTUnwrap(bots.first)
        XCTAssertTrue(goat.acceptsAttachments, "Connected GOAT Bot must accept attachments")
        XCTAssertNotNil(goat.maxUploadBytes, "Connected GOAT Bot must advertise maxUploadBytes")

        try await client.goatBotSend(
            botID: goat.id,
            chatID: "thr-goat-main",
            text: "ㅎㅇ",
            attachments: [],
            clientKey: "local-1"
        )

        let sendRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "send_input" }))
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sendRPC.paramsJSON))
        XCTAssertEqual(params["threadId"] as? String, "thr-goat-main")
        XCTAssertEqual(params["text"] as? String, "ㅎㅇ")
        let expected = try XCTUnwrap(params["expectedPoolOwner"] as? [String: Any], "Hub-managed send_input MUST carry expectedPoolOwner")
        XCTAssertEqual(expected["clusterId"] as? String, "cluster-alpha")
        XCTAssertEqual(expected["nodeId"] as? String, hubNodeID)
        XCTAssertEqual(expected["generation"] as? String, "7")
        XCTAssertEqual(expected["rosterRevision"] as? String, "4")
    }

    func testBug2_RemotePoolHubBotListAndSendViaSecondaryIncludesMachineAndExpectedPoolOwner() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { method, paramsJSON in
            let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
            if method == "list_bots",
               let machine = obj?["machine"] as? [String: Any],
               (machine["nodeId"] as? String) == "node-remote-hub" {
                return (
                    true,
                    ##"{"bots":[{"botId":"goat","role":"main","name":"GOAT","purpose":"Hub Bot","sessionThreadId":"thr-hub-1","defaultModelSelection":{"instanceId":"codex","model":"gpt-5.4"},"face":{"shape":"classic","color":"#18181B","goat":true}}]}"##,
                    nil
                )
            }
            if method == "send_input" {
                return (true, #"{"inputId":"in-remote-1"}"#, nil)
            }
            if method == "read_page" {
                return (true, #"{"lines":[]}"#, nil)
            }
            return (false, nil, "local_ui_only")
        }

        let (_, sock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-sec", label: "Secondary", nodeByte: 0x31, pubByte: 0x41
        )
        bridge.emitInboundFrame(environmentID: "env-sec", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        bridge.emitInboundFrame(
            environmentID: "env-sec",
            socketID: sock,
            rawJSON: """
            {"type":"host_status","subId":"hs","botChatTabs":true,
             "poolOwner":{"v":1,"phase":"ready","clusterId":"cluster-pool","nodeId":"node-remote-hub","generation":"9","rosterRevision":"2","roster":{"origin/goat":"goat"}},
             "poolMain":{"nodeId":"node-remote-hub","botId":"goat"}}
            """
        )
        await client.waitForDrainIdle()

        let bots = try await client.goatBotList()
        let goat = try XCTUnwrap(bots.first, "Remote Pool Hub bot must appear in goatBotList()")
        XCTAssertEqual(goat.machineID, "node-remote-hub")

        try await client.goatBotSend(
            botID: goat.id,
            chatID: "thr-hub-1",
            text: "hello hub",
            attachments: [],
            clientKey: "local-1"
        )
        let sendRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "send_input" }))
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sendRPC.paramsJSON))
        let machine = try XCTUnwrap(params["machine"] as? [String: Any], "Remote Pool Hub send_input MUST include machine")
        XCTAssertEqual(machine["nodeId"] as? String, "node-remote-hub")
        let expected = try XCTUnwrap(params["expectedPoolOwner"] as? [String: Any], "Remote Pool Hub send_input MUST include expectedPoolOwner")
        XCTAssertEqual(expected["clusterId"] as? String, "cluster-pool")
        XCTAssertEqual(expected["nodeId"] as? String, "node-remote-hub")
        XCTAssertEqual(expected["generation"] as? String, "9")
        XCTAssertEqual(expected["rosterRevision"] as? String, "2")
    }

    // MARK: - Bug 3: Bot replies via user.notified classify as .bot (left-aligned Markdown), not .user

    func testBug3_BotChatClassifiesUserNotifiedRepliesAsBotAndDedupesMirrors() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        let koreanReply = "**어떻게 하느냐**가 훨씬 중요해. 시간 바꾸려고 폼 다시 건드려서 중복 응답·배정 꼬임 리스크 만드는 것보다, **12시 첫 타임 그대로 가서 제일 먼저 깔끔하게 끝내는 게 나아.**"
        bridge.rpcResponder = { method, _ in
            if method == "read_page" {
                let page: [String: Any] = [
                    "lines": [
                        [
                            "v": 1, "seq": 1, "at": "2026-12-20T05:15:00Z",
                            "type": "input.accepted", "inputId": "in-1",
                            "from": ["kind": "user"], "mode": "followup",
                            "text": "12시 첫 타임 그대로 갈까?"
                        ],
                        [
                            "v": 1, "seq": 2, "at": "2026-12-20T05:15:01Z",
                            "type": "run.started", "runId": "run-1", "inputIds": ["in-1"]
                        ],
                        [
                            "v": 1, "seq": 3, "at": "2026-12-20T05:16:00Z",
                            "type": "user.notified", "runId": "run-1",
                            "kind": "result", "source": "session",
                            "text": koreanReply
                        ],
                        [
                            "v": 1, "seq": 4, "at": "2026-12-20T05:16:01Z",
                            "type": "item.completed", "runId": "run-1",
                            "item": [
                                "id": "msg-closing", "type": "assistant_message",
                                "text": "전송했습니다.", "streaming": false
                            ]
                        ],
                        [
                            "v": 1, "seq": 5, "at": "2026-12-20T05:16:02Z",
                            "type": "run.finished", "runId": "run-1", "outcome": "completed"
                        ],
                    ],
                    "hasMore": false,
                ]
                return (true, LiveGoatCoreClientProjections.encodeJSON(page), nil)
            }
            return (false, nil, "local_ui_only")
        }

        let (_, sock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-bot", label: "MBP", nodeByte: 0x51, pubByte: 0x61
        )
        bridge.emitInboundFrame(
            environmentID: "env-bot",
            socketID: sock,
            rawJSON: ##"{"type":"bot_changed","subId":"c","bot":{"botId":"goat","role":"main","name":"GOAT","purpose":"Main","sessionThreadId":"thr-goat","face":{"shape":"classic","color":"#18181B","goat":true}}}"##
        )
        bridge.emitInboundFrame(environmentID: "env-bot", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        let snapshot = try await client.goatBotLoadChat(botID: "env-bot::goat", chatID: "thr-goat")
        let replyRow = try XCTUnwrap(snapshot.rows.first(where: { $0.text == koreanReply }))
        XCTAssertEqual(replyRow.kind, .bot, "user.notified bot reply MUST be classified as .bot, NEVER .user")
        XCTAssertFalse(
            snapshot.rows.contains(where: { $0.text == "전송했습니다." }),
            "Post-result closing chatter after session user.notified result must be suppressed"
        )
    }

    func testBug3_GoatBotChatViewUsesToolbarWhenLiveInsteadOfDoubleHeaderRow() throws {
        let file = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Bots/Chat/GoatBotChatView.swift")
        let source = try String(contentsOf: file, encoding: .utf8)
        XCTAssertTrue(
            source.contains(".toolbar {"),
            "Live GoatBotChatView must host its header controls in the native navigation bar toolbar (no double row below Back)"
        )
    }

    // MARK: - Bug 4: BotsComponents renders real BotFaceAvatarView instead of hardcoded GoatBotGlyphView

    func testBug4_BotsComponentsDoesNotHardcodeGoatGlyphForAllBots() throws {
        let file = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Bots/Tab/BotsComponents.swift")
        let source = try String(contentsOf: file, encoding: .utf8)
        XCTAssertFalse(
            source.contains("Roster profiles have no face shape on BotRosterItem, so the shared goat glyph stands in."),
            "BotsComponents must render real custom bot faces/avatars instead of hardcoded GoatBotGlyphView"
        )
    }

    @MainActor
    func testBug1_ModelPickerStateRealProviderAndUpdateModelRPCs() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { method, _ in
            if method == "read_page" { return (true, #"{"lines":[]}"#, nil) }
            if method == "update_bot" {
                return (
                    true,
                    ##"{"bot":{"botId":"goat","role":"main","name":"GOAT","purpose":"Main","sessionThreadId":"thr-main","chatTabs":[{"threadId":"thr-tab-2"}],"defaultModelSelection":{"instanceId":"codex-main","model":"gpt-5.4"},"face":{"shape":"classic","color":"#18181B","goat":true}}}"##,
                    nil
                )
            }
            if method == "change_thread" { return (true, #"{"ok":true}"#, nil) }
            return (false, nil, "local_ui_only")
        }

        let (_, sock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-model", label: "Model Mac", nodeByte: 0x71, pubByte: 0x81
        )
        bridge.emitInboundFrame(
            environmentID: "env-model",
            socketID: sock,
            rawJSON: """
            {"type":"providers","subId":"p","providers":[
              {"instanceId":"claude-main","driver":"claude","label":"Claude","models":[{"id":"claude-opus-4-6","label":"Claude Opus 4.6"}]},
              {"instanceId":"codex-main","driver":"codex","label":"OpenAI","models":[{"id":"gpt-5.4","label":"GPT-5.4"}]}
            ]}
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-model",
            socketID: sock,
            rawJSON: ##"{"type":"bot_changed","subId":"c","bot":{"botId":"goat","role":"main","name":"GOAT","purpose":"Main","sessionThreadId":"thr-main","chatTabs":[{"threadId":"thr-tab-2"}],"defaultModelSelection":{"instanceId":"claude-main","model":"claude-opus-4-6","options":[{"id":"reasoningEffort","value":"high"}]},"face":{"shape":"classic","color":"#18181B","goat":true}}}"##
        )
        bridge.emitInboundFrame(environmentID: "env-model", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        var homeOpened = false
        let vm = GoatBotFullViewModel(
            service: ClientGoatBotFullService(client: client),
            navigation: GoatBotFullNavigation(openHome: { homeOpened = true })
        )
        await vm.start()
        await vm.loadTask?.value

        XCTAssertEqual(GoatProviderKind.resolve(vm.activeProviderID), .claude)
        XCTAssertEqual(vm.activeModelState?.configuration.modelID, "claude-opus-4-6")
        XCTAssertEqual(vm.activeModelState?.configuration.effort, .high)
        XCTAssertTrue(vm.canOpenModelPicker)

        vm.presentModelPicker()
        XCTAssertTrue(vm.isModelPickerPresented, "Model pill must open the model picker sheet")
        XCTAssertFalse(homeOpened, "Model pill must NEVER open Bot Home / Routines")

        // Main session thread model update calls update_bot.
        let updated = try await client.goatBotUpdateModel(
            botID: "env-model::goat",
            chatID: "thr-main",
            configuration: ComposerConfiguration(modelID: "gpt-5.4", modelLabel: "GPT-5.4", effort: .max)
        )
        XCTAssertEqual(GoatProviderKind.resolve(updated.providerID), .codex)
        let updateBotRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "update_bot" }))
        let updateParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(updateBotRPC.paramsJSON))
        XCTAssertEqual(updateParams["botId"] as? String, "goat")
        let sel = try XCTUnwrap(updateParams["defaultModelSelection"] as? [String: Any])
        XCTAssertEqual(sel["model"] as? String, "gpt-5.4")

        // Secondary chat tab model update calls change_thread.
        _ = try await client.goatBotUpdateModel(
            botID: "env-model::goat",
            chatID: "thr-tab-2",
            configuration: ComposerConfiguration(modelID: "claude-opus-4-6", modelLabel: "Claude Opus 4.6", effort: .medium)
        )
        let changeThreadRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let changeParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(changeThreadRPC.paramsJSON))
        XCTAssertEqual(changeParams["threadId"] as? String, "thr-tab-2")
    }

    func testBug2_SecondPairedMachineBotWorksAndRemotePoolHubModelUpdateCarriesExpectedPoolOwner() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { method, paramsJSON in
            let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
            if method == "send_input" { return (true, #"{"inputId":"in-2nd"}"#, nil) }
            if method == "read_page" { return (true, #"{"lines":[]}"#, nil) }
            if method == "list_bots",
               let machine = obj?["machine"] as? [String: Any],
               (machine["nodeId"] as? String) == "node-hub-r" {
                return (
                    true,
                    ##"{"bots":[{"botId":"goat","role":"main","name":"Hub GOAT","purpose":"Hub","sessionThreadId":"thr-hub","defaultModelSelection":{"instanceId":"codex","model":"gpt-5.4"}}]}"##,
                    nil
                )
            }
            if method == "update_bot" {
                return (
                    true,
                    ##"{"bot":{"botId":"goat","role":"main","name":"Hub GOAT","purpose":"Hub","sessionThreadId":"thr-hub","defaultModelSelection":{"instanceId":"claude","model":"claude-opus-4-6"}}}"##,
                    nil
                )
            }
            return (false, nil, "local_ui_only")
        }

        let (_, sock1) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-1", label: "Mac 1", nodeByte: 0x21, pubByte: 0x31
        )
        let (_, sock2) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-2", label: "Mac 2", nodeByte: 0x22, pubByte: 0x32
        )

        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: sock1,
            rawJSON: """
            {"type":"host_status","subId":"hs",
             "poolOwner":{"v":1,"phase":"ready","clusterId":"cls-r","nodeId":"node-hub-r","generation":"3","rosterRevision":"8","roster":{"origin/goat":"goat"}},
             "poolMain":{"nodeId":"node-hub-r","botId":"goat"}}
            """
        )
        bridge.emitInboundFrame(environmentID: "env-1", socketID: sock1, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        bridge.emitInboundFrame(
            environmentID: "env-2",
            socketID: sock2,
            rawJSON: ##"{"type":"bot_changed","subId":"c","bot":{"botId":"helper","role":"member","name":"Helper","purpose":"2nd Mac","sessionThreadId":"thr-helper","face":{"shape":"bean","color":"#5C9A57","goat":false}}}"##
        )
        bridge.emitInboundFrame(environmentID: "env-2", socketID: sock2, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        let bots = try await client.goatBotList()
        XCTAssertTrue(bots.contains(where: { $0.id == "env-2::helper" }), "Member bot on 2nd paired machine must be listed")
        try await client.goatBotSend(botID: "env-2::helper", chatID: "thr-helper", text: "ping 2nd", attachments: [], clientKey: "local-2")
        let helperSend = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "send_input" }))
        XCTAssertEqual(helperSend.environmentID, "env-2")

        // Remote Pool Hub update_bot must carry BOTH machine and expectedPoolOwner.
        _ = try await client.goatBotUpdateModel(
            botID: "node-hub-r::goat",
            chatID: "thr-hub",
            configuration: ComposerConfiguration(modelID: "claude-opus-4-6", modelLabel: "Claude Opus 4.6")
        )
        let remoteUpdate = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "update_bot" }))
        let remoteParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(remoteUpdate.paramsJSON))
        XCTAssertEqual((remoteParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-hub-r")
        XCTAssertEqual((remoteParams["expectedPoolOwner"] as? [String: Any])?["clusterId"] as? String, "cls-r")
        XCTAssertEqual((remoteParams["expectedPoolOwner"] as? [String: Any])?["generation"] as? String, "3")
        XCTAssertEqual((remoteParams["expectedPoolOwner"] as? [String: Any])?["rosterRevision"] as? String, "8")
    }

    @MainActor
    func testBug2_OptimisticRowReconciliationAndFailureReasonClassification() async throws {
        let service = ScriptedGoatBotService()
        let vm = await GoatBotFullTestHarness.loaded(service)
        vm.apply(.turnRunning(false))

        // Failed send gets classified reason and survives a server snapshot refresh.
        await service.setError("send", GoatCoreError.environmentOffline(environmentID: "mac-studio"))
        vm.composerText = "offline test"
        vm.send()
        await service.arrived("send")
        for _ in 0..<100 {
            if let row = vm.rows.last(where: { $0.text == "offline test" }),
               case .failed = row.delivery {
                break
            }
            await Task.yield()
        }
        let failedRow = try XCTUnwrap(vm.rows.last(where: { $0.text == "offline test" }))
        XCTAssertEqual(failedRow.delivery, .failed(rejection: nil, reason: .connection))

        vm.apply(.snapshot(GoatBotChatSnapshot(botID: "bot-goat", chatID: "chat-main", rows: [
            GoatBotChatRow(id: "srv-1", kind: .user, text: "older", createdAt: GoatBotFullFixtures.referenceDate)
        ])))
        XCTAssertTrue(vm.rows.contains(where: { $0.id == failedRow.id }), "Failed optimistic row must survive snapshot updates")

        // Successful send transitions to .sent and dedupes cleanly once server echoes it.
        await service.setError("send", nil)
        vm.composerText = "live ok"
        vm.send()
        await service.arrived("send", times: 2)
        for _ in 0..<100 {
            if vm.rows.last(where: { $0.text == "live ok" })?.delivery == .sent {
                break
            }
            await Task.yield()
        }
        let sentLocal = try XCTUnwrap(vm.rows.last(where: { $0.text == "live ok" }))
        XCTAssertEqual(sentLocal.delivery, .sent)

        vm.apply(.snapshot(GoatBotChatSnapshot(botID: "bot-goat", chatID: "chat-main", rows: [
            GoatBotChatRow(id: "srv-2", kind: .user, text: "live ok", createdAt: GoatBotFullFixtures.referenceDate)
        ])))
        XCTAssertEqual(vm.rows.filter { $0.text == "live ok" }.count, 1, "Echoed server row must replace local optimistic row without duplicating")
    }

    func testBug3_MirrorDedupSystemInputFilteringAndKoreanBoldMarkdown() throws {
        let page: [String: Any] = [
            "lines": [
                [
                    "v": 1, "seq": 1, "at": "2026-12-20T05:10:00Z",
                    "type": "input.accepted", "inputId": "in-sys",
                    "from": ["kind": "system"], "createdBy": "system",
                    "text": "[GOAT: internal system wake]"
                ],
                [
                    "v": 1, "seq": 2, "at": "2026-12-20T05:11:00Z",
                    "type": "input.accepted", "inputId": "in-u",
                    "from": ["kind": "user"], "mode": "followup",
                    "text": "상태 알려줘"
                ],
                [
                    "v": 1, "seq": 3, "at": "2026-12-20T05:11:01Z",
                    "type": "run.started", "runId": "run-m", "inputIds": ["in-u"]
                ],
                [
                    "v": 1, "seq": 4, "at": "2026-12-20T05:11:05Z",
                    "type": "item.completed", "runId": "run-m",
                    "item": ["id": "a-1", "type": "assistant_message", "text": "확인 중. 모든 테스트 통과!", "streaming": false]
                ],
                [
                    "v": 1, "seq": 5, "at": "2026-12-20T05:11:06Z",
                    "type": "user.notified", "runId": "run-m",
                    "kind": "result", "source": "session",
                    "text": "모든 테스트 통과!"
                ],
                [
                    "v": 1, "seq": 6, "at": "2026-12-20T05:11:07Z",
                    "type": "run.finished", "runId": "run-m", "outcome": "completed"
                ],
            ]
        ]
        let snap = GoatBotPageProjection.project(
            pageJSON: LiveGoatCoreClientProjections.encodeJSON(page),
            activeMarkdownOverride: nil,
            botID: "env::goat",
            chatID: "thr-1",
            canOperate: true
        )
        XCTAssertFalse(snap.rows.contains(where: { $0.text.contains("internal system wake") }), "System wake must not appear as user bubble")
        XCTAssertEqual(snap.rows.filter { $0.kind == .user }.count, 1)
        XCTAssertEqual(snap.rows.filter { $0.kind == .bot }.count, 1, "Stripped-ack user.notified mirror must not duplicate assistant_message")

        // Korean bold markdown must parse without leaving raw ** asterisks.
        let korean = "**어떻게 하느냐**가 훨씬 중요해. **12시 첫 타임 그대로 가서 제일 먼저 깔끔하게 끝내는 게 나아.**"
        let rendered = ThreadInlineMarkdownRenderer.attributedString(for: korean, palette: .light)
        let plain = String(rendered.characters)
        XCTAssertFalse(plain.contains("**"), "Rendered Korean bold markdown must not show raw ** asterisks: \(plain)")
        XCTAssertTrue(plain.contains("어떻게 하느냐가 훨씬 중요해"))
        XCTAssertTrue(plain.contains("12시 첫 타임 그대로 가서 제일 먼저 깔끔하게 끝내는 게 나아."))
    }

    func testBug4_CustomFacesPresetsColorsEmojiAndAvatarCache() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { _, _ in (false, nil, "local_ui_only") }

        let (_, sock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-faces", label: "MBP", nodeByte: 0x61, pubByte: 0x71
        )
        let avatarPath = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png"
        bridge.emitInboundFrame(
            environmentID: "env-faces",
            socketID: sock,
            rawJSON: ##"{"type":"bot_changed","subId":"c","bot":{"botId":"goat","role":"main","name":"GOAT","purpose":"Main","sessionThreadId":"thr-g","face":{"shape":"classic","color":"#18181B","goat":true}}}"##
        )
        bridge.emitInboundFrame(
            environmentID: "env-faces",
            socketID: sock,
            rawJSON: ##"{"type":"bot_changed","subId":"c","bot":{"botId":"shuffle","role":"member","name":"셔플","purpose":"Shuffle","sessionThreadId":"thr-s","face":{"shape":"cat","color":"#7259D6","goat":false}}}"##
        )
        bridge.emitInboundFrame(
            environmentID: "env-faces",
            socketID: sock,
            rawJSON: """
            {"type":"bot_changed","subId":"c","bot":{"botId":"irene","role":"member","name":"아이린","purpose":"Irene","sessionThreadId":"thr-i","face":{"shape":"round","color":"#BE5A97","goat":false,"imageUrl":"\(avatarPath)","imageCrop":"rounded"}}}
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-faces",
            socketID: sock,
            rawJSON: ##"{"type":"bot_changed","subId":"c","bot":{"botId":"fox","role":"member","name":"New bot","purpose":"Emoji","sessionThreadId":"thr-f","face":{"shape":"🦊","color":"#E9782F","goat":false}}}"##
        )
        bridge.emitInboundFrame(
            environmentID: "env-faces",
            socketID: sock,
            rawJSON: ##"{"type":"bot_changed","subId":"c","bot":{"botId":"plain-member","role":"member","name":"New bot 2","purpose":"Default","sessionThreadId":"thr-p","face":{"shape":"classic","color":"slate","goat":false}}}"##
        )
        bridge.emitInboundFrame(environmentID: "env-faces", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        // 1. WorkspaceSnapshot (BotsTab) preserves face descriptors on BotRosterItem.
        let snap = try await client.loadWorkspaceSnapshot()
        let ireneRoster = try XCTUnwrap(snap.bots.first(where: { $0.id == "irene" }))
        XCTAssertEqual(ireneRoster.face?.imageURL, avatarPath)
        XCTAssertEqual(ireneRoster.face?.imageCrop, "rounded")
        let shuffleRoster = try XCTUnwrap(snap.bots.first(where: { $0.id == "shuffle" }))
        XCTAssertEqual(shuffleRoster.face?.shape, "cat")
        XCTAssertEqual(shuffleRoster.face?.color, "#7259D6")

        // 2. goatBotList (Bot Chat) preserves the same face descriptors on GoatBotFullBot.
        let fullBots = try await client.goatBotList()
        let ireneFull = try XCTUnwrap(fullBots.first(where: { $0.id == "env-faces::irene" }))
        XCTAssertEqual(ireneFull.face?.imageURL, avatarPath)
        let shuffleFull = try XCTUnwrap(fullBots.first(where: { $0.id == "env-faces::shuffle" }))
        XCTAssertEqual(shuffleFull.face?.shape, "cat")

        // 3. Pure face resolution covers goatMark, custom image + crop, preset + color, emoji, and member fallback.
        XCTAssertEqual(
            BotFaceResolvedPresentation.resolve(face: snap.bots.first(where: { $0.id == "goat" })?.face, botID: "goat", isMain: true),
            .goatMark
        )
        if case let .image(path, crop, fallback) = BotFaceResolvedPresentation.resolve(face: ireneRoster.face, botID: "irene", isMain: false) {
            XCTAssertEqual(path, avatarPath)
            XCTAssertEqual(crop, .rounded)
            if case let .preset(preset, colorHex) = fallback {
                XCTAssertEqual(preset.id, "round")
                XCTAssertEqual(colorHex, "#BE5A97")
            } else {
                XCTFail("Expected round preset fallback for irene")
            }
        } else {
            XCTFail("Expected custom image presentation for irene")
        }
        if case let .preset(preset, colorHex) = BotFaceResolvedPresentation.resolve(face: shuffleRoster.face, botID: "shuffle", isMain: false) {
            XCTAssertEqual(preset.id, "cat")
            XCTAssertEqual(colorHex, "#7259D6")
        } else {
            XCTFail("Expected cat preset for shuffle")
        }
        let foxRoster = try XCTUnwrap(snap.bots.first(where: { $0.id == "fox" }))
        XCTAssertEqual(
            BotFaceResolvedPresentation.resolve(face: foxRoster.face, botID: "fox", isMain: false),
            .emoji(text: "🦊", colorHex: "#E9782F")
        )
        let plainMember = try XCTUnwrap(snap.bots.first(where: { $0.id == "plain-member" }))
        if case let .preset(_, colorHex) = BotFaceResolvedPresentation.resolve(face: plainMember.face, botID: "plain-member", isMain: false) {
            XCTAssertEqual(colorHex, "#5F6672", "Named palette color 'slate' must resolve to #5F6672, never generic black goat")
        } else {
            XCTFail("Member bot with classic/non-goat face must render deterministic preset, NOT generic goat mark")
        }

        // 4. BotAvatarImageCache fetches once and serves cached data on repeat loads.
        let cache = BotAvatarImageCache(maxEntries: 8)
        final class Counter: @unchecked Sendable {
            private let lock = NSLock()
            var count = 0
            func bump() -> Int { lock.withLock { count += 1; return count } }
        }
        let counter = Counter()
        let fakePNG = Data([0x89, 0x50, 0x4E, 0x47])
        let first = await cache.load(environmentID: "env-faces", path: avatarPath) { _, _ in
            _ = counter.bump()
            return fakePNG
        }
        let second = await cache.load(environmentID: "env-faces", path: avatarPath) { _, _ in
            _ = counter.bump()
            return Data([0x00])
        }
        XCTAssertEqual(first, fakePNG)
        XCTAssertEqual(second, fakePNG)
        XCTAssertEqual(counter.count, 1, "Cached avatar image must not trigger duplicate Pen HTTP fetches")
    }

    // MARK: - C-Gate R1 Regression Tests (P0 + P1s)

    @MainActor
    func testCGateR1_P0_UniqueUUIDClientKeyAcrossVisitsAndAttachmentRetryReuse() async throws {
        // 1. Two independent ViewModels (simulating re-entering chat or switching bots) never collide on "local-1".
        let service = ScriptedGoatBotService()
        let vm1 = await GoatBotFullTestHarness.loaded(service)
        vm1.apply(.turnRunning(false))
        vm1.composerText = "first visit"
        vm1.send()
        await service.arrived("send", times: 1)

        let vm2 = await GoatBotFullTestHarness.loaded(service)
        vm2.apply(.turnRunning(false))
        vm2.composerText = "second visit"
        vm2.send()
        await service.arrived("send", times: 2)

        let sent = await service.sent
        XCTAssertEqual(sent.count, 2)
        let key1 = sent[0].2
        let key2 = sent[1].2
        XCTAssertNotEqual(key1, key2, "Separate ViewModels must NEVER collide on sequential local-1 clientRequestId")
        XCTAssertTrue(key1.hasPrefix("local-"))
        XCTAssertNotNil(UUID(uuidString: String(key1.dropFirst("local-".count))))
        XCTAssertNotNil(UUID(uuidString: String(key2.dropFirst("local-".count))))

        // 2. Retrying a failed bot send with attachments reuses the uploaded attachment IDs without re-uploading.
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        final class UploadState: @unchecked Sendable {
            private let lock = NSLock()
            var uploads = 0
            var sends = 0
            func nextUpload() -> Int { lock.withLock { uploads += 1; return uploads } }
            func nextSend() -> Int { lock.withLock { sends += 1; return sends } }
            var uploadCount: Int { lock.withLock { uploads } }
        }
        let uploadState = UploadState()
        bridge.penHttpUploadHandler = { _ in
            _ = uploadState.nextUpload()
            return PenHttpUploadResponse(status: 200, body: #"{"ok":true}"#)
        }
        bridge.rpcResponder = { method, _ in
            if method == "create_attachment_upload_url" {
                let n = uploadState.uploadCount + 1
                return (
                    true,
                    #"{"attachmentUpload":{"attachmentId":"att-srv-\#(n)","relativeUrl":"/api/attachments/upload/att-srv-\#(n)"}}"#,
                    nil
                )
            }
            if method == "send_input" {
                if uploadState.nextSend() == 1 {
                    return (false, nil, "transient_network_drop")
                }
                return (true, #"{"inputId":"in-retry-ok"}"#, nil)
            }
            return (false, nil, "local_ui_only")
        }

        let (_, sock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-att", label: "MBP", nodeByte: 0x41, pubByte: 0x51
        )
        bridge.emitInboundFrame(
            environmentID: "env-att",
            socketID: sock,
            rawJSON: ##"{"type":"bot_changed","subId":"c","bot":{"botId":"goat","role":"main","name":"GOAT","purpose":"Main","sessionThreadId":"thr-att","face":{"shape":"classic","color":"#18181B","goat":true}}}"##
        )
        bridge.emitInboundFrame(environmentID: "env-att", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        let tmpFile = FileManager.default.temporaryDirectory.appendingPathComponent("tf3b-retry-\(UUID().uuidString).txt")
        try Data("hello".utf8).write(to: tmpFile)
        defer { try? FileManager.default.removeItem(at: tmpFile) }

        let attachment = ComposerAttachmentItem(
            id: "att-1",
            fileName: "note.txt",
            mimeType: "text/plain",
            sizeLabel: "5 B",
            localURI: tmpFile.absoluteString
        )
        let retryKey = "local-\(UUID().uuidString)"
        do {
            try await client.goatBotSend(
                botID: "env-att::goat",
                chatID: "thr-att",
                text: "see file",
                attachments: [attachment],
                clientKey: retryKey
            )
            XCTFail("Expected first send_input to fail")
        } catch {
            // Expected transient failure.
        }
        try await client.goatBotSend(
            botID: "env-att::goat",
            chatID: "thr-att",
            text: "see file",
            attachments: [attachment],
            clientKey: retryKey
        )

        XCTAssertEqual(uploadState.uploadCount, 1, "Retry with same clientKey must reuse cached uploaded attachment IDs")
        let sends = bridge.recordedRPCs.filter { $0.method == "send_input" }
        XCTAssertEqual(sends.count, 2)
        let p1 = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sends[0].paramsJSON))
        let p2 = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sends[1].paramsJSON))
        let a1 = try XCTUnwrap((p1["attachments"] as? [[String: Any]])?.first?["id"] as? String)
        let a2 = try XCTUnwrap((p2["attachments"] as? [[String: Any]])?.first?["id"] as? String)
        XCTAssertEqual(a1, "att-srv-1")
        XCTAssertEqual(a2, "att-srv-1")
    }

    func testCGateR1_P1_RemotePoolHubAvatarProxyAndScopedBotIDHashParity() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        final class FetchRecorder: @unchecked Sendable {
            private let lock = NSLock()
            var paths: [String] = []
            func record(_ path: String) { lock.withLock { paths.append(path) } }
            var recorded: [String] { lock.withLock { paths } }
        }
        let recorder = FetchRecorder()
        let expectedPNG = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A])
        bridge.penHttpFetchHandler = { req, _ in
            recorder.record(req.path)
            return PenHttpBinaryResponse(status: 200, data: expectedPNG)
        }

        let (_, sock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-sec-av", label: "Secondary", nodeByte: 0x33, pubByte: 0x43
        )
        bridge.emitInboundFrame(environmentID: "env-sec-av", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        bridge.emitInboundFrame(
            environmentID: "env-sec-av",
            socketID: sock,
            rawJSON: """
            {"type":"host_status","subId":"hs",
             "poolOwner":{"v":1,"phase":"ready","clusterId":"cls-av","nodeId":"node-hub-av","generation":"2","rosterRevision":"1","roster":{"origin/goat":"goat"}},
             "poolMain":{"nodeId":"node-hub-av","botId":"goat"}}
            """
        )
        await client.waitForDrainIdle()

        let avatarPath = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png"
        let fetched = try await client.goatBotLoadAvatar(environmentID: "node-hub-av", path: avatarPath)
        XCTAssertEqual(fetched, expectedPNG)
        XCTAssertEqual(
            recorder.recorded,
            ["\(avatarPath)?machine=node-hub-av"],
            "Remote Pool Hub avatar must proxy over secondary Pen HTTP with ?machine=<hubNodeID>"
        )

        // Roster unscoped botID and Chat host-scoped botID must resolve to the exact same face presentation.
        let rosterFace = BotFaceResolvedPresentation.resolve(face: nil, botID: "shuffle", isMain: false)
        let chatFace = BotFaceResolvedPresentation.resolve(face: nil, botID: "env-sec-av::shuffle", isMain: false)
        XCTAssertEqual(rosterFace, chatFace, "Scoped and unscoped bot IDs must hash identically")
    }

    func testCGateR1_P1_RemotePoolHubChatSubscribesWithMachineAndRuntimeFlagParity() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { method, paramsJSON in
            let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
            if method == "list_bots",
               let machine = obj?["machine"] as? [String: Any],
               (machine["nodeId"] as? String) == "node-hub-sub" {
                return (
                    true,
                    ##"{"bots":[{"botId":"goat","role":"main","name":"Hub GOAT","purpose":"Hub","sessionThreadId":"thr-hub-sub","defaultModelSelection":{"instanceId":"codex","model":"gpt-5.4"},"runtimeMode":"full-access"}]}"##,
                    nil
                )
            }
            if method == "read_page" { return (true, #"{"lines":[]}"#, nil) }
            if method == "update_bot" {
                return (
                    true,
                    ##"{"bot":{"botId":"goat","role":"main","name":"Hub GOAT","purpose":"Hub","sessionThreadId":"thr-hub-sub","defaultModelSelection":{"instanceId":"claude","model":"claude-opus-4-6"}}}"##,
                    nil
                )
            }
            return (false, nil, "local_ui_only")
        }

        let (_, sock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-sec-sub", label: "Secondary", nodeByte: 0x34, pubByte: 0x44
        )
        bridge.emitInboundFrame(environmentID: "env-sec-sub", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        bridge.emitInboundFrame(
            environmentID: "env-sec-sub",
            socketID: sock,
            rawJSON: """
            {"type":"host_status","subId":"hs","botChatTabs":true,
             "poolOwner":{"v":1,"phase":"ready","clusterId":"cls-sub","nodeId":"node-hub-sub","generation":"5","rosterRevision":"3","roster":{"origin/goat":"goat"}},
             "poolMain":{"nodeId":"node-hub-sub","botId":"goat"}}
            """
        )
        await client.waitForDrainIdle()

        let bots = try await client.goatBotList()
        let hubBot = try XCTUnwrap(bots.first(where: { $0.id == "node-hub-sub::goat" }))
        XCTAssertEqual(hubBot.modelState?.canUpdateRuntime, false, "Remote Pool Hub bot must advertise canUpdateRuntime == false")

        let snap = try await client.goatBotLoadChat(botID: hubBot.id, chatID: "thr-hub-sub")
        XCTAssertEqual(snap.modelState?.canUpdateRuntime, false)

        let remoteSub = bridge.subscribedTopics.first { sub in
            sub.environmentID == "env-sec-sub"
                && sub.topic == "subscribe_thread"
                && (sub.paramsJSON?.contains("\"thr-hub-sub\"") == true)
                && (sub.paramsJSON?.contains("\"node-hub-sub\"") == true)
        }
        XCTAssertNotNil(remoteSub, "Remote Pool Hub bot chat MUST subscribe_thread with machine: {nodeId, name}")

        _ = try await client.goatBotUpdateModel(
            botID: hubBot.id,
            chatID: "thr-hub-sub",
            configuration: ComposerConfiguration(modelID: "claude-opus-4-6", modelLabel: "Claude Opus 4.6", runtimeMode: .approvalRequired)
        )
        let remoteUpdate = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "update_bot" }))
        let remoteParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(remoteUpdate.paramsJSON))
        XCTAssertNil(remoteParams["runtimeMode"], "Remote Pool Hub update_bot must NOT send runtimeMode")
    }

    @MainActor
    func testCGateR1_P1_LocalBotRuntimeUpdateAndPerChatTabModelStateRefresh() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { method, _ in
            if method == "read_page" { return (true, #"{"lines":[]}"#, nil) }
            if method == "update_bot" {
                return (
                    true,
                    ##"{"bot":{"botId":"goat","role":"main","name":"GOAT","purpose":"Main","sessionThreadId":"thr-main","chatTabs":[{"threadId":"thr-tab-2","title":"Tab 2"}],"defaultModelSelection":{"instanceId":"claude-main","model":"claude-opus-4-6"},"runtimeMode":"approval-required"}}"##,
                    nil
                )
            }
            return (false, nil, "local_ui_only")
        }

        let (_, sock) = try await Self.pairAndConnect(
            client: client, bridge: bridge, environmentID: "env-tab", label: "Local Mac", nodeByte: 0x35, pubByte: 0x45
        )
        bridge.emitInboundFrame(
            environmentID: "env-tab",
            socketID: sock,
            rawJSON: """
            {"type":"providers","subId":"p","providers":[
              {"instanceId":"claude-main","driver":"claude","label":"Claude","models":[{"id":"claude-opus-4-6","label":"Claude Opus 4.6"}]},
              {"instanceId":"codex-main","driver":"codex","label":"OpenAI","models":[{"id":"gpt-5.4","label":"GPT-5.4"}]}
            ]}
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-tab",
            socketID: sock,
            rawJSON: """
            {"type":"card_changed","subId":"c","card":{
              "id":"thr-tab-2","title":"Tab 2","updatedAt":"2026-12-20T05:00:00Z",
              "engine":{"providerInstanceId":"codex-main","modelSelection":{"instanceId":"codex-main","model":"gpt-5.4"},"runtimeMode":"full-access"}
            }}
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-tab",
            socketID: sock,
            rawJSON: ##"{"type":"bot_changed","subId":"c","bot":{"botId":"goat","role":"main","name":"GOAT","purpose":"Main","sessionThreadId":"thr-main","chatTabs":[{"threadId":"thr-tab-2","title":"Tab 2"}],"defaultModelSelection":{"instanceId":"claude-main","model":"claude-opus-4-6"},"runtimeMode":"full-access"}}"##
        )
        bridge.emitInboundFrame(environmentID: "env-tab", socketID: sock, rawJSON: #"{"type":"host_status","subId":"hs","botChatTabs":true}"#)
        bridge.emitInboundFrame(environmentID: "env-tab", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        let vm = GoatBotFullViewModel(service: ClientGoatBotFullService(client: client))
        await vm.start()
        await vm.loadTask?.value
        XCTAssertEqual(vm.activeModelState?.canUpdateRuntime, true, "Local bot must allow runtimeMode updates")
        XCTAssertEqual(vm.activeModelState?.configuration.modelID, "claude-opus-4-6")

        // Local update_bot sends runtimeMode when changed.
        _ = try await client.goatBotUpdateModel(
            botID: "env-tab::goat",
            chatID: "thr-main",
            configuration: ComposerConfiguration(modelID: "claude-opus-4-6", modelLabel: "Claude Opus 4.6", runtimeMode: .approvalRequired)
        )
        let localUpdate = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "update_bot" }))
        let localParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(localUpdate.paramsJSON))
        XCTAssertEqual(localParams["runtimeMode"] as? String, "approval-required")

        // Switching to secondary chat tab must refresh activeModelState from the tab's engine (gpt-5.4).
        vm.selectChat("thr-tab-2")
        await vm.loadTask?.value
        XCTAssertEqual(vm.activeModelState?.configuration.modelID, "gpt-5.4")
        XCTAssertEqual(GoatProviderKind.resolve(vm.activeProviderID), .codex)
    }

    @MainActor
    func testCGateR1_P1_RepeatedTextOptimisticReconciliationPreservesPendingAndFailedRows() async throws {
        let service = ScriptedGoatBotService()
        await service.setChat(GoatBotChatSnapshot(botID: "bot-goat", chatID: "chat-main", rows: [
            GoatBotChatRow(id: "srv-existing-ok", kind: .user, text: "ok", createdAt: GoatBotFullFixtures.referenceDate)
        ]))
        let vm = await GoatBotFullTestHarness.loaded(service)
        vm.apply(.turnRunning(false))

        // Hold send so row stays .sending while a background snapshot arrives with the OLD single "ok".
        await service.hold("send")
        vm.composerText = "ok"
        vm.send()
        await service.arrived("send", times: 1)

        vm.apply(.snapshot(GoatBotChatSnapshot(botID: "bot-goat", chatID: "chat-main", rows: [
            GoatBotChatRow(id: "srv-existing-ok", kind: .user, text: "ok", createdAt: GoatBotFullFixtures.referenceDate)
        ])))
        XCTAssertEqual(
            vm.rows.filter { $0.kind == .user && $0.text == "ok" }.count,
            2,
            "Background snapshot with pre-existing 'ok' MUST NOT drop the newly enqueued .sending 'ok'"
        )

        // Fail the in-flight send: row must become .failed and remain visible.
        await service.setError("send", GoatCoreError.environmentOffline(environmentID: "mac-studio"))
        await service.release("send")
        for _ in 0..<100 {
            if vm.rows.last(where: { $0.text == "ok" })?.delivery != .sending { break }
            await Task.yield()
        }
        let failedLocal = try XCTUnwrap(vm.rows.last(where: { $0.text == "ok" }))
        XCTAssertEqual(failedLocal.delivery, .failed(rejection: nil, reason: .connection))

        // Retry succeeds, then server echoes TWO "ok" rows -> local row reconciles away cleanly.
        await service.setError("send", nil)
        vm.retry(rowID: failedLocal.id)
        await service.arrived("send", times: 2)
        for _ in 0..<100 {
            if vm.rows.last(where: { $0.text == "ok" })?.delivery == .sent { break }
            await Task.yield()
        }
        vm.apply(.snapshot(GoatBotChatSnapshot(botID: "bot-goat", chatID: "chat-main", rows: [
            GoatBotChatRow(id: "srv-existing-ok", kind: .user, text: "ok", createdAt: GoatBotFullFixtures.referenceDate),
            GoatBotChatRow(id: "srv-second-ok", kind: .user, text: "ok", createdAt: GoatBotFullFixtures.referenceDate),
        ])))
        XCTAssertEqual(vm.rows.filter { $0.kind == .user && $0.text == "ok" }.count, 2)
        XCTAssertFalse(vm.rows.contains(where: { $0.id.hasPrefix("local-") }), "Echoed server row must reconcile local .sent row")
    }

    @MainActor
    func testCGateR1_P1_CheckpointFoldWatermarkAttachmentOnlyUserAndDuplicateItemIDs() async throws {
        let page: [String: Any] = [
            "lines": [
                [
                    "v": 1, "seq": 9, "at": "2026-12-20T05:19:00Z",
                    "type": "checkpoint",
                    "fold": [
                        "activeRunId": "run-folded",
                        "activeRunInputIds": ["in-before-page"],
                        "queuedInputs": [],
                        "steeredInputs": []
                    ]
                ],
                [
                    "v": 1, "seq": 10, "at": "2026-12-20T05:19:30Z",
                    "type": "user.notified", "runId": "run-folded",
                    "kind": "result", "source": "session",
                    "text": "체크포인트 이후 결과입니다."
                ],
                [
                    "v": 1, "seq": 11, "at": "2026-12-20T05:20:00Z",
                    "type": "item.completed", "runId": "run-folded",
                    "item": ["id": "dup-id", "type": "assistant_message", "text": "전송 완료했습니다.", "streaming": false]
                ],
                [
                    "v": 1, "seq": 12, "at": "2026-12-20T05:21:00Z",
                    "type": "input.accepted", "inputId": "in-att-only",
                    "from": ["kind": "user"], "mode": "followup",
                    "text": "",
                    "attachments": [[
                        "id": "att-r1", "type": "image", "name": "receipt.png",
                        "mimeType": "image/png", "sizeBytes": 128
                    ]]
                ],
                [
                    "v": 1, "seq": 13, "at": "2026-12-20T05:22:00Z",
                    "type": "item.completed", "runId": "run-live",
                    "item": ["id": "same-id", "type": "assistant_message", "text": "첫 번째 응답", "streaming": false]
                ],
                [
                    "v": 1, "seq": 14, "at": "2026-12-20T05:22:01Z",
                    "type": "item.completed", "runId": "run-live",
                    "item": ["id": "same-id", "type": "assistant_message", "text": "두 번째 응답", "streaming": false]
                ],
            ]
        ]
        let snap = GoatBotPageProjection.project(
            pageJSON: LiveGoatCoreClientProjections.encodeJSON(page),
            activeMarkdownOverride: nil,
            botID: "env::goat",
            chatID: "thr-fold",
            canOperate: true
        )
        XCTAssertFalse(
            snap.rows.contains(where: { $0.text == "전송 완료했습니다." }),
            "checkpoint.fold.lastResultByRun watermark must suppress post-result closing chatter"
        )
        XCTAssertTrue(
            snap.rows.contains(where: { $0.kind == .user && $0.text.isEmpty && $0.attachments.map(\.id) == ["att-r1"] }),
            "A photo without words stays visible as its attachment, without its file name as text"
        )
        let ids = snap.rows.map(\.id)
        XCTAssertEqual(Set(ids).count, ids.count, "Projected rows must always carry unique IDs")

        // GoatBotFullViewModel must also survive duplicate row IDs in a raw snapshot without crashing.
        let service = ScriptedGoatBotService()
        let vm = await GoatBotFullTestHarness.loaded(service)
        vm.apply(.snapshot(GoatBotChatSnapshot(botID: "bot-goat", chatID: "chat-main", rows: [
            GoatBotChatRow(id: "dup", kind: .bot, text: "one", createdAt: GoatBotFullFixtures.referenceDate),
            GoatBotChatRow(id: "dup", kind: .bot, text: "two", createdAt: GoatBotFullFixtures.referenceDate),
        ])))
        XCTAssertEqual(vm.rows.count, 2)
    }
}

import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class LiveBlindSpot4WireAndOutboxTests: XCTestCase {
    private static let hostEnvID = "11111111-2222-3333-4444-555555555555"
    private static let penNodeID = "pennode26charbase32ident01"
    private static let peerEnvID = "66666666-7777-8888-9999-aaaaaaaaaaaa"

    private func makeConnectedClient(
        scopes: [String] = [
            "orchestration:read",
            "orchestration:operate",
            "settings:write",
            "terminal:operate",
            "source-control:write",
            "providers:manage",
        ],
        includeHelloEnvelope: Bool = true,
        capabilities: [String] = ["pool_brain"],
        connected: Bool = true
    ) -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.blindspot4.\(UUID().uuidString)"
        )
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hostEnvID,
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
                client.socketIDByEnv[Self.hostEnvID] = "sock-1"
                client.connectionStatusByEnv[Self.hostEnvID] = .online
            }
            var helloPayload: [String: Any] = [
                "type": "phone_hello",
                "environmentId": Self.hostEnvID,
                "label": "Studio Mac",
                "trustLevel": "owner",
                "scopes": scopes,
            ]
            if includeHelloEnvelope {
                helloPayload["hello"] = ["capabilities": capabilities]
            }
            bridge.emitInboundFrame(
                environmentID: Self.hostEnvID,
                socketID: "sock-1",
                rawJSON: LiveGoatCoreClientProjections.encodeJSON(helloPayload)
            )
        }
        return (client, bridge)
    }

    // MARK: - 1. ID-Space & LocalUiOnly Policy (P0-04, P0-23, P1-14, P2-07)

    func testIdSpaceUsesHostEnvIdNotPenNodeId() async throws {
        let (client, bridge) = makeConnectedClient()
        bridge.rpcResponder = { method, _ in
            if method == "pool_primary_set" {
                return (true, #"{"poolPrimary":{"primarySet":"\#(Self.hostEnvID)"}}"#, nil)
            }
            return (true, "{}", nil)
        }

        // P2-07: catalog local node ID must be host environmentID, never Pen QR nodeID.
        XCTAssertEqual(
            client.frames.catalog.localNodeID(forTransport: Self.hostEnvID),
            Self.hostEnvID
        )

        // P0-04: pool_primary_set must send host envID (never Pen QR nodeID).
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"host_status","poolBrain":{"primary":"\#(Self.hostEnvID)"}}"#
        )
        try await client.changeBotSettingsHome(environmentID: Self.hostEnvID)
        let poolRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "pool_primary_set" }))
        let poolParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(poolRPC.paramsJSON))
        XCTAssertEqual(poolParams["primary"] as? String, Self.hostEnvID)
        XCTAssertNotEqual(poolParams["primary"] as? String, Self.penNodeID)

        // P0-04: non-pool host must NOT send dead v1 `update_settings.goatBotHome`.
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"phone_hello","environmentId":"\#(Self.hostEnvID)","scopes":["settings:write"],"hello":{"capabilities":["goatBotHome","channel_ledger"]}}"#
        )
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"host_status"}"#
        )
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"settings","settings":{}}"#
        )
        do {
            try await client.changeBotSettingsHome(environmentID: Self.hostEnvID)
            XCTFail("Expected non-Pool goatBotHome update_settings to be rejected locally")
        } catch {
            // Expected fail-closed rejection.
        }
        XCTAssertFalse(bridge.recordedRPCs.contains(where: { $0.method == "update_settings" }))

        // P1-14: defaultExecutionMachine choices use host envID (never Pen QR nodeID).
        let execSnap = try await client.loadHostExecutionSnapshot(environmentID: Self.hostEnvID)
        XCTAssertTrue(execSnap.choices.contains(where: { $0.id == Self.hostEnvID }))
        XCTAssertFalse(execSnap.choices.contains(where: { $0.id == Self.penNodeID }))

        // P1-14: TerminalLauncherSnapshot uses host envID (never Pen QR nodeID).
        let termSnap = try await client.loadTerminalLauncherSnapshot()
        let localMachine = try XCTUnwrap(termSnap.machines.first(where: { $0.id == Self.hostEnvID }))
        XCTAssertEqual(localMachine.nodeId, Self.hostEnvID)
        XCTAssertEqual(termSnap.executionConfig.localNodeId, Self.hostEnvID)
    }

    func testLocalUiOnlyGatesBlockDesktopOnlyRPCsAndLocalListBots() async throws {
        let (client, bridge) = makeConnectedClient(includeHelloEnvelope: false)
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }

        // P0-23: loadWorkspaceSnapshot must NOT send local `list_bots {}`.
        _ = try await client.loadWorkspaceSnapshot()
        XCTAssertFalse(
            bridge.recordedRPCs.contains(where: { $0.method == "list_bots" }),
            "Local list_bots {} is LocalUiOnly on paired phone sockets"
        )

        // P0-23: HubNodes LocalUiOnly RPCs must be gated locally without transmitting frames.
        let hubService = await MainActor.run {
            LiveSettingsHubNodesService(client: client, machines: { [] })
        }
        for op: () async throws -> Void in [
            { try await hubService.refreshDisposableMachines(hubID: Self.hostEnvID) },
            { try await hubService.setConnectProxy(hubID: Self.hostEnvID, enabled: true) },
            { try await hubService.checkNode(hubID: Self.hostEnvID, nodeID: Self.peerEnvID) },
            { try await hubService.removeNode(hubID: Self.hostEnvID, nodeID: Self.peerEnvID) },
            { try await hubService.setChildOptIn(hubID: Self.hostEnvID, nodeID: Self.peerEnvID, enabled: false) },
        ] {
            do {
                try await op()
                XCTFail("Expected LocalUiOnly HubNodes operation to throw")
            } catch {}
        }

        // P0-23: clone_project must be gated locally.
        let projectsClient = LiveProjectsManagerClient(client: client)
        do {
            _ = try await projectsClient.startProjectClone(
                environmentID: Self.hostEnvID,
                projectID: "proj-1",
                title: "Repo",
                remoteURL: "https://github.com/org/repo.git",
                destinationPath: "/Users/dev/repo"
            )
            XCTFail("Expected clone_project to throw locally")
        } catch {}

        // P0-23: manual PR link/unlink must be gated locally.
        let threadRef = GoatThreadRef(environmentId: Self.hostEnvID, threadId: "thr-1")
        do {
            _ = try await client.linkThreadPullRequest(thread: threadRef, reference: "org/repo#42")
            XCTFail("Expected link_thread_pull_request to throw locally")
        } catch {}
        do {
            _ = try await client.unlinkThreadPullRequest(thread: threadRef, url: "org/repo#42")
            XCTFail("Expected unlink_thread_pull_request to throw locally")
        } catch {}

        // P0-23: provider_auth_* must be gated even when phone_hello omits hello envelope.
        let providersJSON = #"""
        {"type":"providers","subId":"p","providers":[{"instanceId":"work","driver":"codex","displayName":"Work","enabled":true,"setup":{"canAuthenticate":true},"probe":{"installed":true,"status":"ready","catalogFreshness":"live","auth":{"status":"authenticated","canLogout":true}}}]}
        """#
        bridge.emitInboundFrame(environmentID: Self.hostEnvID, socketID: "sock-1", rawJSON: providersJSON)
        let provEnv = try await client.loadProviderAccounts(environmentID: Self.hostEnvID)
        XCTAssertFalse(provEnv.canManageProviders)
        do {
            _ = try await client.startProviderAuth(environmentID: Self.hostEnvID, instanceID: "work", methodID: nil)
            XCTFail("Expected provider_auth_start to be gated on paired phone")
        } catch {}

        let forbidden: Set<String> = [
            "list_bots", "opencodex_sync", "fleet_routing", "retry_machine",
            "forget_machine", "set_machine_enabled", "clone_project",
            "link_thread_pull_request", "unlink_thread_pull_request",
            "provider_auth_start", "provider_auth_respond",
            "provider_auth_complete", "provider_auth_cancel", "provider_auth_logout",
        ]
        let sentForbidden = bridge.recordedRPCs.map(\.method).filter { forbidden.contains($0) }
        XCTAssertEqual(sentForbidden, [])
    }

    // MARK: - 2. Feed / ThreadPage / GoatBot Projection (P0-09, P1-07, P1-08, P1-10)

    func testMissingTurnItemBodiesOutputMetaPartialAnswerAndRequestKinds() throws {
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "thr-1",
          "lines": [
            {"seq":1,"type":"run.started","runId":"r1","at":"2026-12-20T10:00:00Z"},
            {"seq":2,"type":"item.completed","runId":"r1","item":{"type":"error","id":"e1","status":"failed","failure":{"class":"rate_limit","message":"Quota exceeded","code":"429"}}},
            {"seq":3,"type":"item.completed","runId":"r1","item":{"type":"system_notice","id":"sn1","message":"Model switched","severity":"warning"}},
            {"seq":4,"type":"item.completed","runId":"r1","item":{"type":"workspace_preparation","id":"wp1","error":"Worktree hook rejected","canRetry":true,"log":"hook exit 1"}},
            {"seq":5,"type":"item.completed","runId":"r1","item":{"type":"todo_list","id":"td1","planId":"p1","steps":[{"id":"s1","text":"Write tests","status":"completed"},{"id":"s2","text":"Fix bug","status":"running"}]}},
            {"seq":6,"type":"item.completed","runId":"r1","item":{"type":"screen_cell","id":"sc1","cellStatus":"deadline","action":"click","engine":"chromium","durationMs":120,"images":[]}},
            {"seq":7,"type":"item.completed","runId":"r1","item":{"type":"thread_created","id":"tc1","targetThreadId":"child-9","targetProviderInstanceId":"codex","targetModel":"gpt-6","targetMachine":{"nodeId":"peer-1","name":"Mac Studio"}}},
            {"seq":8,"type":"item.completed","runId":"r1","item":{"type":"dynamic_tool","id":"dt1","toolName":"artifact.create","input":{},"outputOmitted":true,"toolSummary":"Saved architecture doc","outputMeta":{"artifact":{"artifactId":"art-1","version":2,"kind":"markdown","title":"Architecture"},"htmlRender":{"attachmentId":"att-html-1","title":"Preview Chart","height":240},"goatMcpApp":{"attachmentId":"att-mcp-1","server":"figma","tool":"inspect","resourceUri":"ui://figma/1"}}}},
            {"seq":9,"type":"item.completed","runId":"r1","item":{"type":"assistant_message","id":"am1","messageId":"am1","phase":"partial_answer","text":"Working through it...","streaming":false}},
            {"seq":10,"type":"request.opened","runId":"r1","requestId":"req-secret","kind":"secret","summary":"Enter API key"},
            {"seq":11,"type":"request.opened","runId":"r1","requestId":"req-handoff","kind":"handoff","summary":"Complete login"},
            {"seq":12,"type":"request.opened","runId":"r1","requestId":"req-hooks","kind":"approval","summary":"Hook trust","item":{"type":"approval_request","id":"it-hooks","requestId":"req-hooks","requestKind":"codex-hooks","prompt":"Trust hook"}},
            {"seq":13,"type":"request.opened","runId":"r1","requestId":"req-file","kind":"approval","summary":"Write Cargo.toml","item":{"type":"approval_request","id":"it-file","requestId":"req-file","requestKind":"file-change","prompt":"Edit Cargo.toml"}},
            {"seq":14,"type":"run.finished","runId":"r1","outcome":"completed"}
          ]
        }
        """#

        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        let feed = try XCTUnwrap(LiveGoatCoreClientFeedProjection.projectFeedSource(
            json: pageJSON,
            messages: projected.messages,
            isStreamingActive: false
        ))

        let activities = feed.entries.compactMap { entry -> ThreadFeedActivity? in
            if case .activity(let act) = entry { return act }
            return nil
        }
        let retained = feed.entries.compactMap { entry -> ThreadFeedRetainedItem? in
            if case .item(let item) = entry { return item }
            return nil
        }

        // P0-09: all 6 missing TurnItemBody variants must be projected.
        let errAct = try XCTUnwrap(activities.first(where: { $0.id == "e1" }))
        XCTAssertEqual(errAct.kind, .error)
        XCTAssertEqual(errAct.lifecycle, .failed)
        XCTAssertTrue(errAct.isUsageLimit)

        let noticeAct = try XCTUnwrap(activities.first(where: { $0.id == "sn1" }))
        XCTAssertEqual(noticeAct.kind, .systemNotice)
        XCTAssertTrue(noticeAct.isProminentItem)

        let wpAct = try XCTUnwrap(activities.first(where: { $0.id == "wp1" }))
        XCTAssertEqual(wpAct.lifecycle, .failed)
        XCTAssertTrue(wpAct.indicatesFailure)

        let todoAct = try XCTUnwrap(activities.first(where: { $0.id == "td1" }))
        XCTAssertEqual(todoAct.lifecycle, .inProgress)

        let screenAct = try XCTUnwrap(activities.first(where: { $0.id == "sc1" }))
        XCTAssertEqual(screenAct.action, .browser)
        XCTAssertEqual(screenAct.lifecycle, .failed)

        let createdAct = try XCTUnwrap(activities.first(where: { $0.id == "tc1" }))
        XCTAssertEqual(createdAct.kind, .threadCreated)
        XCTAssertEqual(createdAct.notifiedChildThreadID, "child-9")

        // P1-10: DynamicTool outputMeta populates savedArtifact, detail fallback, and retained htmlRender/mcpApp.
        let toolAct = try XCTUnwrap(activities.first(where: { $0.id == "dt1" }))
        XCTAssertEqual(toolAct.savedArtifact?.artifactID, "art-1")
        XCTAssertEqual(toolAct.savedArtifact?.version, 2)
        XCTAssertNotNil(toolAct.detail)
        XCTAssertTrue(retained.contains(where: {
            if case .htmlRender(let att, _, _) = $0.content { return att == "att-html-1" }
            return false
        }))
        XCTAssertTrue(retained.contains(where: {
            if case .mcpApp(let att, _, _) = $0.content { return att == "att-mcp-1" }
            return false
        }))

        // P1-07: partial_answer maps to .commentary.
        let partialMsg = feed.entries.compactMap { entry -> ThreadFeedMessage? in
            if case .message(let msg) = entry, msg.item.id == "am1" { return msg }
            return nil
        }.first
        XCTAssertEqual(partialMsg?.phase, .commentary)

        // P1-07: secret, handoff, and codex-hooks must NOT become inline approval cards; file-change must map cleanly.
        let approvals = projected.messages.compactMap(\.inlineApproval)
        XCTAssertFalse(approvals.contains(where: { $0.decisionID == "req-secret" }))
        XCTAssertFalse(approvals.contains(where: { $0.decisionID == "req-handoff" }))
        XCTAssertFalse(approvals.contains(where: { $0.decisionID == "req-hooks" }))
        let fileApproval = try XCTUnwrap(approvals.first(where: { $0.decisionID == "req-file" }))
        XCTAssertEqual(fileApproval.title, "Edit files")
        XCTAssertEqual(fileApproval.summary, "Edit Cargo.toml")
    }

    func testGoatBotPageProjectionHumanSourcesSenderThreadSilentAndKebabKinds() throws {
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "bot-thr-1",
          "lines": [
            {"seq":1,"type":"input.accepted","inputId":"in-slack","from":{"kind":"slack"},"text":"Hi from Slack"},
            {"seq":2,"type":"input.accepted","inputId":"in-discord","from":{"kind":"discord"},"text":"Hi from Discord"},
            {"seq":3,"type":"input.accepted","inputId":"in-tg","from":{"kind":"telegram"},"text":"Hi from Telegram"},
            {"seq":4,"type":"input.accepted","inputId":"in-sidecar","from":{"kind":"sidecar"},"text":"Hi from Sidecar"},
            {"seq":5,"type":"input.accepted","inputId":"in-sys","from":{"kind":"system"},"text":"Wake doorbell"},
            {"seq":6,"type":"item.completed","item":{"type":"user_message","id":"in-sys","messageId":"m-sys-echo","text":"Wake doorbell"}},
            {"seq":7,"type":"item.completed","item":{"type":"user_message","id":"m-child","messageId":"m-child","senderThreadId":"thr-parent","text":"Relayed from child"}},
            {"seq":8,"type":"item.completed","item":{"type":"assistant_message","id":"a-silent","text":"[SILENT]","streaming":false}},
            {"seq":9,"type":"request.opened","requestId":"req-fc","kind":"approval","summary":"Edit file","item":{"type":"approval_request","requestKind":"file-change","prompt":"Patch main.swift","reason":"Update"}},
            {"seq":10,"type":"request.opened","requestId":"req-fr","kind":"approval","summary":"Read file","item":{"type":"approval_request","requestKind":"file-read","prompt":"Read .env"}},
            {"seq":11,"type":"request.opened","requestId":"req-mcp","kind":"approval","summary":"MCP call","item":{"type":"approval_request","requestKind":"mcp-elicitation","prompt":"Run tool"}},
            {"seq":12,"type":"request.opened","requestId":"req-hooks","kind":"approval","summary":"Hooks","item":{"type":"approval_request","requestKind":"codex-hooks","prompt":"Trust hook"}},
            {"seq":13,"type":"request.opened","requestId":"req-sec","kind":"secret","summary":"API key"}
          ]
        }
        """#

        let snap = GoatBotPageProjection.project(
            pageJSON: pageJSON,
            activeMarkdownOverride: nil,
            botID: "goat",
            chatID: "bot-thr-1",
            canOperate: true
        )

        let userTexts = snap.rows.filter { $0.kind == .user }.map(\.text)
        XCTAssertEqual(userTexts, ["Hi from Slack", "Hi from Discord", "Hi from Telegram", "Hi from Sidecar"])
        XCTAssertFalse(snap.rows.contains(where: { $0.text == "[SILENT]" }))

        XCTAssertEqual(snap.approvals.map(\.requestID), ["req-fc", "req-fr", "req-mcp"])
        XCTAssertEqual(snap.approvals.first(where: { $0.requestID == "req-fc" })?.requestKind, .fileChange)
        XCTAssertEqual(snap.approvals.first(where: { $0.requestID == "req-fc" })?.detail, "Patch main.swift")
        XCTAssertEqual(snap.approvals.first(where: { $0.requestID == "req-fr" })?.requestKind, .fileRead)
        XCTAssertEqual(snap.approvals.first(where: { $0.requestID == "req-mcp" })?.requestKind, .mcpElicitation)
    }

    // MARK: - 3. ThreadHistoryPagination (P0-10)

    func testThreadHistoryPaginationInheritedHistoryAndFoldedTurns() async throws {
        let (client, bridge) = makeConnectedClient()
        let cursorHash = String(repeating: "a", count: 64)
        // Multi-page forked thread: latest page has seq 2 with hasMore=true and inheritedHistory.status="pending" (C-Gate #6).
        let latestPageJSON = #"""
        {
          "type": "page",
          "threadId": "child-1",
          "lines": [
            {"seq":2,"type":"item.completed","runId":"r2","item":{"type":"user_message","id":"c2","messageId":"c2","text":"Child prompt 2"}}
          ],
          "hasMore": true,
          "inheritedHistory": {
            "status": "pending",
            "segments": [],
            "nextCursor": {
              "v": 1,
              "threadId": "parent-1",
              "epoch": "ep-1",
              "lineageHash": "\#(cursorHash)",
              "segment": 0,
              "through": 5
            }
          }
        }
        """#
        let ownPageToSeq1JSON = #"""
        {
          "type": "page",
          "threadId": "child-1",
          "lines": [
            {"seq":1,"type":"item.completed","runId":"r2","item":{"type":"user_message","id":"c1","messageId":"c1","text":"Child prompt 1"}}
          ],
          "hasMore": false
        }
        """#
        let inheritedPageJSON = #"""
        {
          "type": "page",
          "threadId": "child-1",
          "lines": [],
          "hasMore": false,
          "inheritedHistory": {
            "status": "resolved",
            "segments": [
              {
                "threadId": "parent-1",
                "epoch": "ep-1",
                "through": 5,
                "contextLines": [],
                "lines": [
                  {"seq":1,"type":"run.started","runId":"r-ancestor-open"},
                  {"seq":2,"type":"item.completed","runId":"r-ancestor-open","item":{"type":"user_message","id":"p1","messageId":"p1","text":"Ancestor prompt"}}
                ]
              }
            ]
          }
        }
        """#

        // Record foldedTurns via thread_caught_up (where Rust actually sends foldedTurns).
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"thread_caught_up","subId":"s1","threadId":"child-1","cursor":"2","foldedTurns":[{"turnIndex":0,"runId":"r2","fromSeq":1,"toSeq":4,"omittedItems":3}]}"#
        )

        let scoped = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "child-1")
        let initial = client.mergeLatestPageWithHistoryCache(
            scoped: scoped,
            rawThreadID: "child-1",
            pageJSON: latestPageJSON
        )
        XCTAssertTrue(initial.hasMoreHistory)
        XCTAssertNotNil(client.historyPages.deferredTurnRange(scopedThreadID: scoped, runID: "r2"))

        // Step 1: page own history down to seq 1 (host omits inheritedHistory when includeInherited is not set).
        bridge.rpcResponder = { method, paramsJSON in
            guard method == "read_page",
                  let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) else {
                return (true, "{}", nil)
            }
            if (params["includeInherited"] as? Bool) == true {
                return (true, inheritedPageJSON, nil)
            }
            return (true, ownPageToSeq1JSON, nil)
        }
        let ownPage = try await client.loadOlderThreadHistory(
            threadID: scoped,
            machineID: Self.hostEnvID,
            beforeSeq: initial.oldestSeq ?? 2,
            limit: 50
        )
        XCTAssertTrue(ownPage.hasMoreHistory, "Reaching own seq 1 must preserve pending inheritedHistory cursor")

        // Step 2: now page inherited ancestor history with includeInherited: true + inheritedCursor.
        let older = try await client.loadOlderThreadHistory(
            threadID: scoped,
            machineID: Self.hostEnvID,
            beforeSeq: ownPage.oldestHistorySeq ?? 1,
            limit: 50
        )
        let readRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "read_page" }))
        let readParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(readRPC.paramsJSON))
        XCTAssertEqual(readParams["includeInherited"] as? Bool, true)
        XCTAssertNotNil(readParams["inheritedCursor"] as? [String: Any])
        XCTAssertEqual(older.detail.messages.map(\.body), ["Ancestor prompt", "Child prompt 1", "Child prompt 2"])
        XCTAssertFalse(older.hasMoreHistory)
        XCTAssertFalse(older.detail.isStreamingActive, "Inherited ancestor run.started must not leak hasOpenRun onto idle child thread")
    }

    // MARK: - 4. LiveThreadRuntimeBroker (P0-11)

    func testLiveThreadRuntimeBrokerWireFrames() throws {
        let (client, bridge) = makeConnectedClient()
        let runtime = client.frames.botSettings.runtimeStore

        // Remote child thread card: Rust `CardChanged` puts `machine` inside `card`, NOT top-level (C-Gate #5).
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"card_changed","card":{"id":"child-r1","title":"Remote worker","status":"working","activeRunId":"run-r1","machine":{"nodeId":"\#(Self.peerEnvID)","name":"Remote Box"},"parent":{"threadId":"parent-r1"}}}"#
        )
        XCTAssertEqual(runtime.childThreads(environmentID: Self.peerEnvID, parentRawThreadID: "parent-r1").map(\.rawThreadID), ["child-r1"])

        // thread_caught_up with top-level nativeAgents and object ACP EngineDriver.
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"thread_caught_up","subId":"s1","threadId":"parent-1","cursor":"5","fold":{"activeRunId":"run-1"},"nativeAgents":[{"subagentId":"sub-acp","driver":{"acpRegistry":{"agentId":"acp-coder"}},"runId":"run-1","status":"running","prompt":"Inspect wire frames"}]}"#
        )
        let agents = runtime.nativeAgents(environmentID: Self.hostEnvID, rawThreadID: "parent-1")
        XCTAssertEqual(agents.count, 1)
        XCTAssertEqual(agents.first?.driver, "acp-coder")
        XCTAssertEqual(agents.first?.title, "Inspect wire frames")

        // Top-level item_started populates backgroundTasks, then item.completed clears it.
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"item_started","subId":"s1","threadId":"parent-1","item":{"id":"cmd-1","type":"command_execution","status":"running","input":"cargo test"}}"#
        )
        XCTAssertEqual(runtime.backgroundTasks(environmentID: Self.hostEnvID, rawThreadID: "parent-1").map(\.taskID), ["cmd-1"])

        // Subagent TurnItemBody uses prompt/progress/result (no title/task).
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"thread_event","threadId":"parent-1","line":{"seq":6,"type":"item.completed","runId":"run-1","item":{"id":"sub-2","type":"subagent","status":"running","subagentId":"sub-2","driver":{"acpRegistry":{"agentId":"acp-helper"}},"prompt":"Audit board","progress":"Halfway done"}}}"#
        )
        let sub2 = try XCTUnwrap(runtime.nativeAgents(environmentID: Self.hostEnvID, rawThreadID: "parent-1").first(where: { $0.subagentID == "sub-2" }))
        XCTAssertEqual(sub2.driver, "acp-helper")
        XCTAssertEqual(sub2.title, "Audit board")
        XCTAssertEqual(sub2.task, "Halfway done")

        // pull_request_changed updates linked PRs using real Rust `PullRequestDetail.summary` (C-Gate #2).
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"pull_request_changed","subId":"pr-1","threadId":"parent-1","detail":{"summary":{"repository":"goat-si/goat","number":77,"title":"Fix wire","state":"open","url":"https://github.com/goat-si/goat/pull/77"}}}"#
        )
        let linked = runtime.linkedPullRequests(environmentID: Self.hostEnvID, rawThreadID: "parent-1")
        XCTAssertEqual(linked.first?.number, 77)
    }

    // MARK: - 5. Board (P0-12, P1-19)

    func testBoardWirePrincipalReceiptsActiveMutedPlanResyncAndUnsubscribe() async throws {
        let (client, bridge) = makeConnectedClient()
        let service = LiveThreadBoardService(client: client)
        let resyncExp = expectation(description: "resync triggered board_action read")
        let resyncSubExp = expectation(description: "resync re-subscribed with epoch + afterSeq")
        let unsubExp = expectation(description: "unsubscribe_board sent")
        final class AtomicCounter: @unchecked Sendable {
            private let lock = NSLock()
            private var value = 0
            func increment() -> Int { lock.withLock { value += 1; return value } }
        }
        let readCounter = AtomicCounter()
        let subCounter = AtomicCounter()

        bridge.rpcResponder = { method, paramsJSON in
            if method == "unsubscribe_board" {
                unsubExp.fulfill()
                return (true, "{}", nil)
            }
            if method == "subscribe_board" {
                let count = subCounter.increment()
                if count >= 2,
                   let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON),
                   params["epoch"] as? String == "ep-board-42",
                   params["afterSeq"] != nil {
                    resyncSubExp.fulfill()
                }
                return (true, #"{"boardSubscription":{"boardId":"brd_1","afterSeq":3,"summary":{"boardId":"brd_1","title":"Launch Board","highWater":3}}}"#, nil)
            }
            guard method == "board_action",
                  let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON),
                  let actionObj = params["action"] as? [String: Any],
                  let action = actionObj["action"] as? String else {
                return (true, "{}", nil)
            }
            switch action {
            case "list_for_thread":
                return (true, #"{"boardAction":{"action":"list_for_thread","result":{"boards":[{"summary":{"boardId":"brd_1","title":"Launch Board","highWater":3}}]}}}"#, nil)
            case "members":
                return (true, #"{"boardAction":{"action":"members","result":{"members":[{"memberId":"bmb_1","alias":"builder","active":true,"muted":false,"status":"working","lastReadSeq":2},{"memberId":"bmb_2","alias":"old-agent","active":false,"muted":false,"status":"waiting","lastReadSeq":1},{"memberId":"bmb_3","alias":"quiet-agent","active":true,"muted":true,"status":"waiting","lastReadSeq":1}]}}}"#, nil)
            case "read":
                let count = readCounter.increment()
                if count >= 2 { resyncExp.fulfill() }
                return (true, #"{"boardAction":{"action":"read","result":{"boardId":"brd_1","epoch":"ep-board-42","highWater":3,"events":[{"eventId":"ev_1","seq":1,"author":{"kind":"member","memberId":"bmb_1"},"kind":"blocked","text":"Need approval","urgent":true,"channel":"main","provenance":{"kind":"trusted"}},{"eventId":"ev_2","seq":2,"author":{"kind":"person"},"kind":"decision_ref","text":"Pick A or B","channel":"main","provenance":{"kind":"trusted"}},{"eventId":"ev_3","seq":3,"author":{"kind":"system"},"kind":"system","text":"Member left","channel":"main","provenance":{"kind":"untrusted_data","source":"webhook"}}],"resolvedReceipts":[{"eventId":"ev_1","state":"resolved"}]}}}"#, nil)
            case "plan_read":
                return (true, #"{"boardAction":{"action":"plan_read","result":{"plan":{"boardId":"brd_1","revision":2,"goal":{"title":"Ship Wave 1","line":"Zero P0 wire bugs"},"outcomes":[{"id":"out_1","text":"Tests green","channel":"main"}]}}}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let snap = try await service.fetchBoard(threadID: HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-1"))
        XCTAssertEqual(snap.goal?.title, "Ship Wave 1")
        XCTAssertEqual(snap.goal?.summary, "Zero P0 wire bugs")
        XCTAssertEqual(snap.outcomes.map(\.id), ["out_1"])

        // Member active + muted parsing.
        XCTAssertEqual(snap.members.first(where: { $0.id == "bmb_1" })?.isActive, true)
        XCTAssertEqual(snap.members.first(where: { $0.id == "bmb_2" })?.isActive, false)
        XCTAssertEqual(snap.members.first(where: { $0.id == "bmb_2" })?.status, .departed)
        XCTAssertEqual(snap.members.first(where: { $0.id == "bmb_3" })?.status, .muted)

        // BoardPrincipal + resolvedReceipts + blocked/decision_ref/system kinds.
        let ev1 = try XCTUnwrap(snap.posts.first(where: { $0.id == "ev_1" }))
        XCTAssertEqual(ev1.authorID, "bmb_1")
        XCTAssertEqual(ev1.authorName, "@builder")
        XCTAssertEqual(ev1.kind, .urgent)
        XCTAssertTrue(ev1.isResolved)

        let ev2 = try XCTUnwrap(snap.posts.first(where: { $0.id == "ev_2" }))
        XCTAssertEqual(ev2.authorID, "person")
        XCTAssertEqual(ev2.authorName, "You")
        XCTAssertEqual(ev2.kind, .question)

        let ev3 = try XCTUnwrap(snap.posts.first(where: { $0.id == "ev_3" }))
        XCTAssertEqual(ev3.authorID, "system")
        XCTAssertEqual(ev3.authorName, "System")
        XCTAssertTrue(ev3.isExternalUntrusted)

        // Subscribe, verify live `plan` update, `resync` re-read, and `unsubscribe_board` on cancel.
        let planExp = expectation(description: "plan update received")
        let reader = Task {
            var fulfilled = false
            for await update in await service.subscribeUpdates(boardID: "brd_1") {
                if !fulfilled, case .snapshotReplaced(let updated) = update, updated.goal?.title == "Updated Goal" {
                    fulfilled = true
                    planExp.fulfill()
                }
            }
        }
        await Task.yield()
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"board_update","boardId":"brd_1","update":{"type":"plan","plan":{"boardId":"brd_1","revision":3,"goal":{"title":"Updated Goal","line":"All green"},"outcomes":[]}}}"#
        )
        await fulfillment(of: [planExp], timeout: 2.0)

        // Emit resync -> must trigger fresh read + resubscribe with epoch & afterSeq (C-Gate #3).
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"board_update","boardId":"brd_1","update":{"type":"resync","boardId":"brd_1","error":{"code":"compacted","message":"resync"}}}"#
        )
        await fulfillment(of: [resyncExp, resyncSubExp], timeout: 2.0)

        reader.cancel()
        await fulfillment(of: [unsubExp], timeout: 2.0)
        let unsubRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "unsubscribe_board" }))
        XCTAssertNil(unsubRPC.clientRequestID)
    }

    // MARK: - 6. InboxFrames (P1-11)

    func testInboxFramesAllowCustomAnswerHandoffTargetAcceptAlwaysAndRemoteSynthesized() throws {
        let frames = LiveGoatCoreClientFrames()
        let qObj: [String: Any] = [
            "id": "item-q",
            "source": "pending_request",
            "kind": "question",
            "title": "Pick mode",
            "pending": [
                "threadId": "thr-1",
                "requestId": "req-q1",
                "questions": [[
                    "id": "q1",
                    "question": "Which branch?",
                    "allowCustomAnswer": false,
                    "options": [["label": "main", "value": "main"]],
                ]],
            ],
        ]
        let (qItem, _) = try XCTUnwrap(frames.parseDecisionItem(qObj, environmentID: Self.hostEnvID, envName: "Studio", nowMs: 1_000))
        XCTAssertEqual(qItem.questions.first?.allowsCustomAnswer, false)

        let handoffObj: [String: Any] = [
            "id": "item-h",
            "source": "pending_request",
            "kind": "handoff",
            "title": "Finish login",
            "pending": [
                "threadId": "thr-2",
                "requestId": "req-h1",
                "handoff": [
                    "title": "Sign in",
                    "reason": "2FA prompt",
                    "target": ["kind": "browser", "tabId": "tab-9"],
                ],
            ],
        ]
        let (hItem, _) = try XCTUnwrap(frames.parseDecisionItem(handoffObj, environmentID: Self.hostEnvID, envName: "Studio", nowMs: 1_000))
        XCTAssertEqual(hItem.handoff?.target, .browser)

        let apprObj: [String: Any] = [
            "id": "item-a",
            "source": "pending_request",
            "kind": "approval",
            "title": "Run tool",
            "pending": [
                "threadId": "thr-3",
                "requestId": "req-a1",
                "approval": [
                    "prompt": "Run git status",
                    "options": [
                        ["decision": "accept", "label": "Allow once"],
                        ["decision": "acceptAlways", "label": "Always allow"],
                        ["decision": "decline", "label": "Decline"],
                    ],
                ],
            ],
        ]
        let (aItem, _) = try XCTUnwrap(frames.parseDecisionItem(apprObj, environmentID: Self.hostEnvID, envName: "Studio", nowMs: 1_000))
        XCTAssertEqual(aItem.approval?.options.map(\.label), ["Allow once", "Decline"], "the host refuses acceptAlways for an approval")

        // Hub-synthesized remote item (no pending/dock, `:remote-` ID) must route to Open thread, NOT live-answerable.
        let remoteSynthObj: [String: Any] = [
            "id": "hub:remote-peer-1-thr-9",
            "source": "pending_request",
            "kind": "approval",
            "title": "Remote approval",
            "from": ["threadId": "thr-9"],
            "machine": ["nodeId": Self.peerEnvID, "name": "Remote"],
        ]
        let (rItem, rMeta) = try XCTUnwrap(frames.parseDecisionItem(remoteSynthObj, environmentID: Self.hostEnvID, envName: "Studio", nowMs: 1_000))
        XCTAssertEqual(rItem.approval?.isLive, false)
        XCTAssertFalse(rItem.canOperate)
        XCTAssertTrue(rMeta.requestID.isEmpty)
    }

    // MARK: - 7. DevSurfaces (P0-24)

    func testDevSurfacesNoRelativeCwdRealKeysAndNoZeroPRNumber() async throws {
        let (client, bridge) = makeConnectedClient()
        // Register a project with a real absolute workspaceRoot.
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"projects","projects":[{"id":"proj-1","title":"Goat","workspaceRoot":"/Users/dev/goat"}]}"#
        )
        bridge.rpcResponder = { method, _ in
            switch method {
            case "pull_request_list":
                return (true, #"{"pullRequestList":{"pullRequests":[{"id":"goat-si/goat#12","repository":"goat-si/goat","number":12,"title":"Ship BS4","state":"open","author":"jun"}]}}"#, nil)
            case "pull_request_get":
                // Real Rust `PullRequestDetail` carries `summary` (not `pullRequest`) with `url` inside `summary` (C-Gate #2).
                return (true, #"{"pullRequestDetail":{"summary":{"id":"goat-si/goat#12","repository":"goat-si/goat","number":12,"title":"Ship BS4","state":"open","author":"jun","url":"https://github.com/goat-si/goat/pull/12"},"body":"Detailed PR body"}}"#, nil)
            case "workspace_search_entries":
                return (true, #"{"workspaceSearchEntries":{"entries":[{"path":"Sources/App.swift","name":"App.swift","kind":"file"}]}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let listSnap = try await client.loadPullRequests(filter: PrFilter())
        XCTAssertEqual(listSnap.items.count, 1)
        XCTAssertEqual(listSnap.items.first?.number, 12)
        let listRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "pull_request_list" }))
        let listParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(listRPC.paramsJSON))
        XCTAssertEqual(listParams["cwd"] as? String, "/Users/dev/goat")

        let detail = try await client.loadPullRequestDetail(prID: "goat-si/goat#12")
        XCTAssertEqual(detail.body, "Detailed PR body")
        XCTAssertEqual(detail.url, "https://github.com/goat-si/goat/pull/12")

        let matches = try await client.searchFiles(threadID: nil, query: "App", limit: 10)
        XCTAssertEqual(matches.count, 1)
        let searchRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "workspace_search_entries" }))
        let searchParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(searchRPC.paramsJSON))
        XCTAssertEqual((searchParams["input"] as? [String: Any])?["cwd"] as? String, "/Users/dev/goat")

        // Must never transmit `number: 0` to host.
        do {
            _ = try await client.loadPullRequestDetail(prID: "invalid-pr-id-without-number")
            XCTFail("Expected invalid PR ref with number 0 to fail locally")
        } catch {}
        let badDetailCalls = bridge.recordedRPCs.filter { rpc in
            rpc.method == "pull_request_get" && rpc.paramsJSON.contains("\"number\":0")
        }
        XCTAssertTrue(badDetailCalls.isEmpty)
    }

    // MARK: - 8. InlineAttachments & mcpAppAssetURL (P1-21, P0-19, P1-05)

    func testInlineAttachmentsContextRecordsAndMcpAppRemoteAssetValidation() async throws {
        // P1-21: real Rust InputAccepted.contextRecords with mentionId.
        let json = #"""
        {"lines":[{"seq":1,"type":"input.accepted","inputId":"in-1","text":"See [doc](goat-context://v1/file/m-1) and ![img](goat-context://v1/image/m-2)","contextRecords":[{"kind":"file","mentionId":"m-1","attachmentId":"att-1"},{"kind":"image","mentionId":"m-2","attachmentId":"att-2"},{"kind":"file","mentionId":"unused","attachmentId":"att-3"}]}]}
        """#
        let page = LiveGoatCoreClientProjections.projectThreadPage(json: json, activeMarkdownOverride: nil)
        XCTAssertEqual(page.messages.first?.inlineAttachmentIDs, Set(["att-1", "att-2"]))

        // P0-19 & P1-05: mcpAppAssetURL decodes goat2-remote:<nodeId>:<rawThreadId> and validates isSentAttachmentAssetPath.
        let (client, bridge) = makeConnectedClient()
        let remoteThread = "goat2-remote:\(Self.peerEnvID):raw-thr-7"

        // Reject invalid path (query string / traversal) before Pen HTTP fetch.
        bridge.rpcResponder = { _, _ in
            (true, #"{"assetUrl":{"relativeUrl":"/api/assets/tok/bad.html?evil=1","expiresAt":4102444800000}}"#, nil)
        }
        do {
            _ = try await client.mcpAppAssetURL(threadID: remoteThread, environmentID: Self.hostEnvID, attachmentID: "att-9")
            XCTFail("Expected invalid asset path to be refused")
        } catch {}
        XCTAssertTrue(bridge.recordedPenHttpFetches.isEmpty)

        // Verify create_asset_url decoded goat2-remote: into wire threadId + machine.
        let assetRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "create_asset_url" }))
        let assetParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(assetRPC.paramsJSON))
        XCTAssertEqual(assetParams["threadId"] as? String, "raw-thr-7")
        let machineObj = try XCTUnwrap(assetParams["machine"] as? [String: Any])
        XCTAssertEqual(machineObj["nodeId"] as? String, Self.peerEnvID)

        // C-Gate #8: `mcp_app_request { machine: Some(_) }` is `LocalUiOnly`; must fail closed without transmitting.
        do {
            _ = try await client.mcpAppRequest(
                GoatMcpAppTarget(threadID: remoteThread, itemID: "it-1", environmentID: Self.hostEnvID),
                .toolInfo(name: "inspect")
            )
            XCTFail("Expected remote mcpAppRequest to fail closed when remote machine is not directly paired")
        } catch {}
        XCTAssertFalse(bridge.recordedRPCs.contains(where: { $0.method == "mcp_app_request" }))
    }

    // MARK: - 9. Audit #3 Race P0s (IOS-P0-6 & IOS-P0-7)

    func testLoadWorkspaceSnapshotDoesNotClobberFocusedThreadSurface() async throws {
        let (client, bridge) = makeConnectedClient()
        let focused = NativeClientSurface.thread(environmentID: Self.hostEnvID, threadID: "thr-focused")
        client.surfaceLock.withLock {
            client.focusedThreadSurface = focused
            bridge.setActiveSurface(focused)
        }
        _ = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(bridge.activeSurfaces.last, focused, "loadWorkspaceSnapshot must preserve focusedThreadSurface")
    }

    func testOfflineOutboxAutoDrainsOnReconnectWithoutManualRetry() async throws {
        let (client, bridge) = makeConnectedClient(connected: false)
        let scoped = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-outbox")

        // Queue a message while offline.
        let queued = try await client.queueOutboxMessage(threadID: scoped, text: "Queued offline hello", attachments: [])
        XCTAssertEqual(queued.status, .queued)

        // Queue an offline approval while offline.
        client.frames.recordThreadRequestTarget(requestID: "req-offline-1", environmentID: Self.hostEnvID, threadID: "thr-outbox")
        try await client.resolveDecision(decisionID: "req-offline-1", action: .approve)
        XCTAssertEqual(bridge.outboxEntries.count, 2)
        XCTAssertTrue(bridge.recordedRPCs.isEmpty)

        // Expect automatic send_input and resolve_request on reconnect without calling retryOutboxMessage.
        let sendExp = expectation(description: "queued send_input drained on reconnect")
        let resolveExp = expectation(description: "queued resolve_request drained on reconnect")
        bridge.rpcResponder = { method, _ in
            if method == "send_input" {
                sendExp.fulfill()
                return (true, #"{"inputId":"in-srv-1"}"#, nil)
            }
            if method == "resolve_request" {
                resolveExp.fulfill()
                return (true, "{}", nil)
            }
            return (true, "{}", nil)
        }

        // Simulate host reconnect via phone_hello on a fresh socket.
        client.lock.withLock {
            client.pendingSocketIDByEnv[Self.hostEnvID] = "sock-reconnect-2"
        }
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-reconnect-2",
            rawJSON: #"{"type":"phone_hello","environmentId":"\#(Self.hostEnvID)","label":"Studio Mac","trustLevel":"owner","scopes":["orchestration:read","orchestration:operate"]}"#
        )

        await fulfillment(of: [sendExp, resolveExp], timeout: 3.0)
        // The drain acknowledges each entry after its RPC returns. Calling drainPendingOutbox here would not wait for
        // that: it returns at once while the automatic drain is running.
        await waitUntilPolled("the automatic reconnect drain emptying the outbox") { bridge.outboxEntries.isEmpty }
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "send_input" }.count, 1)
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "resolve_request" }.count, 1)
    }

    func testColdRestartOutboxDrainFallsBackToCancelOutboxWhenAckThrowsConflict() async throws {
        // C-Gate #4: after cold restart, Rust `ack_delivered` throws Conflict (`lifetime_attempts == 0`);
        // `drainPendingOutbox` must fall back to `cancelOutbox(entryID:)` so delivered rows never wedge.
        final class AckConflictBridge: NativeClientBridgeProtocol, @unchecked Sendable {
            let inner = FakeNativeClientBridge()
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
            func ackOutboxDelivered(clientRequestID: String) throws {
                throw GoatCoreError.rpcFailure(message: "Conflict: lifetime_attempts == 0")
            }
            func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
            func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
            func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
            func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs) }
            func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
            func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
            func trimMemory() -> NativeTrimReport { inner.trimMemory() }
            func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }
        }

        let bridge = AckConflictBridge()
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.blindspot4.cold.\(UUID().uuidString)"
        )
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hostEnvID,
                nodeID: Self.penNodeID,
                displayName: "Studio Mac",
                remoteNoisePubB64: "bm9pc2VwdWI=",
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "studio.local",
                routeKindRaw: "penRelay"
            ),
        ])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        // Simulate pre-existing SQLite outbox row survived from before cold restart.
        bridge.inner.outboxEntries = [
            NativeOutboxEntryRecord(
                entryID: "outbox-cold-1",
                clientRequestID: "crq-cold-1",
                environmentID: Self.hostEnvID,
                scopeID: "thr-cold",
                kind: .threadMessage,
                payloadJSON: #"{"threadId":"thr-cold","text":"Cold restart message","mode":"followup"}"#,
                status: "queued"
            ),
        ]
        client.lock.withLock {
            client.socketIDByEnv[Self.hostEnvID] = "sock-cold-1"
            client.connectionStatusByEnv[Self.hostEnvID] = .online
        }
        bridge.inner.rpcResponder = { method, _ in
            method == "send_input" ? (true, #"{"inputId":"in-cold-1"}"#, nil) : (true, "{}", nil)
        }

        await client.drainPendingOutbox(environmentID: Self.hostEnvID)
        XCTAssertEqual(bridge.inner.recordedRPCs.map(\.method), ["send_input"])
        XCTAssertTrue(bridge.inner.outboxEntries.isEmpty, "Cold-restart outbox entry must be removed via cancelOutbox fallback")
    }
}

import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// End-to-end live-client tests for `GoatCoreBotSettingsCalling` across Home, Alerts,
/// Channels (unified `bot_channel` + legacy `slack_channel`), Connectors (Pen HTTP `/api/connectors/*`
/// including OAuth start/complete/revoke), Profiles & Avatars, Models/Fallbacks, Proactive,
/// and `CutoverGatedGoatCoreClient` -> `DeferredLiveGoatCoreClient` -> `LiveGoatCoreClient`.
final class M3IntiOSBotSettingsTests: XCTestCase {

    private func makeConnectedClient(
        envID: String = "env-mbp",
        label: String = "Demo Mac",
        scopes: [String]? = ["settings:write", "orchestration:operate"],
        botChannels: Bool = true,
        slackChannel: Bool = false,
        botModelPolicy: Bool = true,
        hostMemory: Bool = true,
        poolBrain: Bool = false
    ) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, NativePairedMachineStore) {
        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain)
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: envID,
                displayName: label,
                remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
                relays: ["wss://158-180-76-7.sslip.io"],
                direct: ["100.64.0.2:47021"],
                hostAddress: "100.64.0.2:47021",
                routeKindRaw: "tailscale_direct"
            )
        ])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = bridge.openedSockets.first?.socketID ?? "sock-\(envID)"

        var helloObj: [String: Any] = [
            "type": "phone_hello",
            "environmentId": envID,
            "label": label,
            "phoneId": "phone-1",
        ]
        var caps: [String] = []
        if hostMemory { caps.append("host_memory") }
        if botModelPolicy { caps.append("bot_model_policy/1") }
        helloObj["hello"] = ["capabilities": caps]
        if let scopes { helloObj["scopes"] = scopes }
        bridge.emitInboundFrame(environmentID: envID, socketID: socketID, rawJSON: encode(helloObj))
        await client.waitForDrainIdle() // Another thread takes the socket over and may send the first requests.

        var statusObj: [String: Any] = [
            "type": "host_status",
            "subId": "sub-hs",
            "botChannels": botChannels,
            "slackChannel": slackChannel,
            "botModelPolicy": botModelPolicy,
        ]
        if poolBrain {
            statusObj["poolBrain"] = [
                "machine": envID,
                "primarySet": envID,
                "primary": envID,
                "answering": envID,
            ]
        }
        bridge.emitInboundFrame(environmentID: envID, socketID: socketID, rawJSON: encode(statusObj))
        return (client, bridge, store)
    }

    private func encode(_ obj: [String: Any]) -> String {
        let data = (try? JSONSerialization.data(withJSONObject: obj, options: [])) ?? Data()
        return String(decoding: data, as: UTF8.self)
    }

    private func decode(_ json: String) -> [String: Any] {
        (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any] ?? [:]
    }

    func testHomeAndAlertsSettingsBindLiveHostAndFailClosedWhenUnpairedOrReadOnly() async throws {
        let unpaired = LiveGoatCoreClient(
            bridge: FakeNativeClientBridge(),
            machineStore: NativePairedMachineStore(backend: InMemoryKeychainForRealHub()),
            enableNetworkMonitor: false
        )
        let emptyHome = try await unpaired.loadBotSettingsHome()
        XCTAssertFalse(emptyHome.supported)
        XCTAssertTrue(emptyHome.targets.isEmpty)

        let (client, bridge, _) = try await makeConnectedClient(poolBrain: true)
        let socketID = bridge.openedSockets.first?.socketID ?? "sock-env-mbp"
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: #"{"type":"settings","subId":"s","settings":{"goatBotAlerts":"needs_you_and_results"}}"#
        )
        XCTAssertTrue(bridge.subscribedTopics.contains(where: { $0.topic == "subscribe_settings" }))

        let home = try await client.loadBotSettingsHome()
        XCTAssertTrue(home.supported, "Paired GOAT 2 host must expose GOAT Bot/Channels/Connectors in Settings")
        XCTAssertEqual(home.homeID, "env-mbp")
        XCTAssertEqual(home.resolvedProactiveTargetID, "env-mbp")
        XCTAssertEqual(home.targets.first?.writable, true)

        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        try await client.changeBotSettingsHome(environmentID: "env-mbp")
        let poolRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "pool_primary_set" }))
        XCTAssertEqual(decode(poolRPC.paramsJSON)["primary"] as? String, "env-mbp")

        let alerts = try await client.loadBotAlertSettings()
        XCTAssertEqual(alerts.count, 1)
        XCTAssertEqual(alerts.first?.alerts, .needsYouAndResults)

        try await client.setBotAlertSettings(environmentID: "env-mbp", choice: .off)
        let alertRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "update_settings" }))
        XCTAssertEqual(decode(alertRPC.paramsJSON)["goatBotAlerts"] as? String, "off")
    }

    func testChannelsUnifiedBotChannelAndOAuthAndLegacySlackFallback() async throws {
        let (client, bridge, _) = try await makeConnectedClient(botChannels: true)
        bridge.rpcResponder = { method, paramsJSON in
            guard method == "bot_channel" else { return (false, nil, "unexpected method \(method)") }
            let req = (try? JSONSerialization.jsonObject(with: Data(paramsJSON.utf8)) as? [String: Any])?["request"] as? [String: Any]
            switch req?["op"] as? String {
            case "list_connections":
                return (true, #"{"botChannel":{"kind":"connections","connections":[{"connectionId":"conn-sl","platform":"slack","mode":"oauthManaged","enabled":true,"status":"connected","displayName":"Acme Slack","externalScopeId":"T123","hasAppToken":false,"hasBotToken":true,"hasUserToken":false,"hasSigningSecret":false,"hasPublicKey":false,"authMode":"linked","unlinkedRuntimeModeCeiling":"approval-required","channelScope":"all","allowedScopeIds":[],"botBindings":[{"scopeId":"C1","botId":"goat"}],"attachmentCapability":{"inboundDirect":true,"outboundDirect":true}}]}}"#, nil)
            case "get_connection":
                return (true, #"{"botChannel":{"kind":"connection","connection":{"connectionId":"conn-sl","platform":"slack","mode":"oauthManaged","enabled":true,"status":"connected","displayName":"Acme Slack","externalScopeId":"T123","hasAppToken":false,"hasBotToken":true,"hasUserToken":false,"hasSigningSecret":false,"hasPublicKey":false,"authMode":"linked","unlinkedRuntimeModeCeiling":"approval-required","channelScope":"all","allowedScopeIds":[],"botBindings":[{"scopeId":"C1","botId":"goat"}],"attachmentCapability":{"inboundDirect":true,"outboundDirect":true}},"linkedUsers":[{"externalUserId":"U1","displayName":"Alice","goatAccountId":"acct-1","linkedAt":"2026-12-19T00:00:00Z"}]}}"#, nil)
            case "start_oauth":
                return (true, #"{"botChannel":{"kind":"oauth_start","oauthStart":{"authorizeUrl":"https://slack.com/oauth/v2/authorize?state=st-1","state":"st-1","expiresAtMs":9999999999999,"manualHandoffSupported":true}}}"#, nil)
            case "complete_oauth":
                return (true, #"{"botChannel":{"kind":"connection","connection":{"connectionId":"conn-dc","platform":"discord","mode":"oauthManaged","enabled":true,"status":"connected","displayName":"Guild","hasAppToken":false,"hasBotToken":true,"hasUserToken":false,"hasSigningSecret":false,"hasPublicKey":false,"authMode":"linked","unlinkedRuntimeModeCeiling":"approval-required","channelScope":"all","allowedScopeIds":[],"botBindings":[],"attachmentCapability":{"inboundDirect":true,"outboundDirect":true}},"linkedUsers":[]}}"#, nil)
            case "test_ping":
                return (true, #"{"botChannel":{"kind":"ping","ping":{"ok":true,"ready":true,"status":"connected","message":"Pong 14ms"}}}"#, nil)
            case "issue_link_code":
                return (true, #"{"botChannel":{"kind":"link_code","linkCode":{"code":"LINK-99","expiresAt":"2026-12-19T12:00:00Z","deepLinkUrl":"https://t.me/trygoat_ai_bot?start=LINK-99"}}}"#, nil)
            default:
                return (true, #"{"botChannel":{"kind":"connection","connection":{"connectionId":"conn-sl","platform":"slack","mode":"byob","enabled":true,"status":"connected","displayName":"Acme Slack","hasAppToken":true,"hasBotToken":true,"hasUserToken":false,"hasSigningSecret":false,"hasPublicKey":false,"authMode":"linked","unlinkedRuntimeModeCeiling":"approval-required","channelScope":"all","allowedScopeIds":[],"botBindings":[],"attachmentCapability":{"inboundDirect":true,"outboundDirect":true}},"linkedUsers":[]}}"#, nil)
            }
        }

        let snap = try await client.loadBotSettingsChannels()
        guard case let .available(computer, connections) = snap else {
            return XCTFail("Expected .available channels snapshot, got \(snap)")
        }
        XCTAssertEqual(computer, "Demo Mac")
        XCTAssertEqual(connections.count, 1)
        XCTAssertEqual(connections[0].linkedUsers.first?.displayName, "Alice")

        let start = try await client.performBotChannelOperation(.startOAuth(platform: .slack, callbackOrigin: "goat2-dev://oauth/callback"))
        guard case let .oauthStart(url, state, _) = start else {
            return XCTFail("Expected .oauthStart, got \(start)")
        }
        XCTAssertEqual(url.absoluteString, "https://slack.com/oauth/v2/authorize?state=st-1")
        XCTAssertEqual(state, "st-1")

        let completed = try await client.performBotChannelOperation(.completeOAuth(platform: .discord, state: "st-1", handoffCode: "hc-1"))
        if case let .connection(conn) = completed {
            XCTAssertEqual(conn.id, "conn-dc")
        } else {
            XCTFail("Expected .connection")
        }

        let ping = try await client.performBotChannelOperation(.testPing(platform: .slack, connectionID: "conn-sl"))
        XCTAssertEqual(ping, .message("Pong 14ms"))

        let code = try await client.performBotChannelOperation(.issueLinkCode(platform: .slack, connectionID: "conn-sl"))
        if case let .linkCode(c, _, deepLink) = code {
            XCTAssertEqual(c, "LINK-99")
            XCTAssertEqual(deepLink?.host, "t.me")
        } else {
            XCTFail("Expected .linkCode")
        }

        _ = try await client.performBotChannelOperation(.configureByob(platform: .slack, connectionID: nil, botToken: "xoxb-secret", appToken: "xapp-secret", signingSecret: nil))
        _ = try await client.performBotChannelOperation(.updateRouting(platform: .slack, connectionID: "conn-sl", bindings: [.init(scopeID: "C2", botID: "goat")]))
        _ = try await client.performBotChannelOperation(.reconnect(platform: .slack, connectionID: "conn-sl"))
        _ = try await client.performBotChannelOperation(.unlinkUser(platform: .slack, connectionID: "conn-sl", externalUserID: "U1"))

        // Legacy Slack fallback when host_status.botChannels is false and slackChannel is true.
        let (legacyClient, legacyBridge, _) = try await makeConnectedClient(botChannels: false, slackChannel: true)
        legacyBridge.rpcResponder = { method, paramsJSON in
            guard method == "slack_channel" else { return (false, nil, "unexpected") }
            let req = (try? JSONSerialization.jsonObject(with: Data(paramsJSON.utf8)) as? [String: Any])?["request"] as? [String: Any]
            switch req?["op"] as? String {
            case "get_settings":
                return (true, #"{"slackChannel":{"config":{"connectionId":"sl-1","enabled":true,"hasAppToken":true,"hasBotToken":true,"hasSigningSecret":false,"teamId":"T9","botUserId":"B9","authMode":"linked","unlinkedRuntimeModeCeiling":"approval-required","channelScope":"all","allowedChannelIds":[],"botBindings":[],"status":"connected","toolOptIns":{"members":true,"history":false,"historyChannelIds":[],"search":false}},"linkedUsers":[{"slackUserId":"U9","teamId":"T9","goatAccountId":"acct-9","linkedAt":"2026-12-19T00:00:00Z"}]}}"#, nil)
            case "issue_link_code":
                return (true, #"{"slackChannel":{"linkedUsers":[],"linkCode":{"code":"SL-123","expiresAt":"2026-12-19T12:00:00Z"}}}"#, nil)
            default:
                return (true, #"{"slackChannel":{"linkedUsers":[],"ping":{"ok":true,"ready":true,"status":"connected","message":"Legacy ok"}}}"#, nil)
            }
        }
        let legacySnap = try await legacyClient.loadBotSettingsChannels()
        guard case let .legacySlack(.ready(_, cfg?)) = legacySnap else {
            return XCTFail("Expected legacy slack ready, got \(legacySnap)")
        }
        XCTAssertEqual(cfg.connectionID, "sl-1")
        XCTAssertTrue(cfg.toolOptIns.members)
        let legacyCode = try await legacyClient.performBotChannelOperation(.legacyIssueLinkCode(connectionID: "sl-1"))
        if case let .linkCode(c, _, _) = legacyCode { XCTAssertEqual(c, "SL-123") } else { XCTFail("Expected legacy linkCode") }
        _ = try await legacyClient.performBotChannelOperation(.legacyTestPing(connectionID: "sl-1"))
        _ = try await legacyClient.performBotChannelOperation(.legacyReconnect(connectionID: "sl-1"))
        _ = try await legacyClient.performBotChannelOperation(.legacyUnlinkUser(connectionID: "sl-1", slackUserID: "U9"))
        _ = try await legacyClient.performBotChannelOperation(.legacySetToolOptIns(connectionID: "sl-1", toolOptIns: .init(members: true, history: true, search: false, historyChannelIDs: ["C1"])))
    }

    func testConnectorsSnapshotMutationsAndOAuthTravelOverPenHttp() async throws {
        let (client, bridge, _) = try await makeConnectedClient()
        bridge.penHttpRequestHandler = { req in
            switch (req.method, req.path) {
            case ("GET", "/api/connectors/snapshot"):
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"machineId":"env-mbp","isLocal":true,"connectors":[{"id":"gmail","displayName":"Gmail","enabled":true,"onboardingState":"needs_auth","health":"needs_auth","surfaceHash":"h1","spec":{"tierKind":"oauth","oauth_supported":true}}],"channels":[{"platform":"github","displayName":"GitHub","connected":true,"settingsPath":"/settings/source-control"},{"platform":"slack","displayName":"Slack","connected":true,"settingsPath":"/settings/bots-channels?channel=slack"}],"standingGrants":[{"grantId":"g1","accountId":"a1","connectorId":"gmail","action":"send","recipientOrTarget":"team@example.com"}],"pendingApprovals":[{"kind":"install_preview","approvalId":"ap1","approvalHash":"ah1","connectorId":"linear","displayName":"Linear","serverUrl":"https://mcp.linear.app","allowedDomains":["linear.app"],"scopes":["read"],"readTools":["list_issues"],"writeTools":[],"externalSendTools":[],"origin":{"threadId":"t1","botName":"GOAT","role":"main","depth":0}}]}"#)
            case ("GET", "/api/connectors/bots"):
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"bots":[{"botId":"goat","name":"GOAT Bot","role":"main","connectors":{"defaultAccess":"read_only","policyVersion":1,"connectors":{"gmail":{"access":"read_write"}}}}]}"#)
            case ("POST", "/api/connectors/oauth/login"):
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"authorizationUrl":"https://accounts.google.com/o/oauth2/v2/auth?state=conn-st-1"}"#)
            default:
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"ok":true}"#)
            }
        }

        let snap = try await client.loadBotSettingsConnectors()
        guard case let .detailed(connectors, bots, grants, approvals, builtIns, _) = snap else {
            return XCTFail("Expected .detailed connectors snapshot, got \(snap)")
        }
        XCTAssertEqual(connectors.first?.id, "gmail")
        XCTAssertEqual(connectors.first?.oauthSupported, true)
        XCTAssertEqual(bots.first?.connectorAccess["gmail"], .readWrite)
        XCTAssertEqual(grants.first?.id, "g1")
        XCTAssertEqual(approvals.first?.id, "ap1")
        XCTAssertEqual(builtIns.map(\.platform), ["slack"], "GitHub is under Source Control")

        try await client.setBotSettingsConnectorEnabled(id: "gmail", enabled: false)
        let authURL = try await client.performSettingsConnectorAction(.startOAuth(server: "gmail", mobileScheme: "goat2-dev"))
        XCTAssertEqual(authURL?.absoluteString, "https://accounts.google.com/o/oauth2/v2/auth?state=conn-st-1")
        _ = try await client.performSettingsConnectorAction(.reconsent(id: "gmail", expectedSurfaceHash: "h1"))
        _ = try await client.performSettingsConnectorAction(.setBotAccess(botID: "goat", connectorID: "gmail", access: .readOnly))
        _ = try await client.performSettingsConnectorAction(.decideApproval(id: "ap1", hash: "ah1", approve: true))
        _ = try await client.performSettingsConnectorAction(.revokeGrant(id: "g1"))
        _ = try await client.performSettingsConnectorAction(.saveSecret(connectorID: "gmail", slotName: "api_key", value: "top-secret"))
        _ = try await client.performSettingsConnectorAction(.completeOAuth(state: "conn-st-1", code: "code-1"))
        _ = try await client.performSettingsConnectorAction(.revokeOAuth(server: "gmail"))

        let loginReq = try XCTUnwrap(bridge.recordedPenHttpRequests.first(where: { $0.path == "/api/connectors/oauth/login" }))
        let loginBody = decode(loginReq.bodyText ?? "")
        XCTAssertEqual(loginBody["mobileScheme"] as? String, "goat2-dev")
        XCTAssertEqual(loginBody["returnToMobileApp"] as? Bool, true)
    }

    func testProfilesAvatarsModelsAndProactiveSettings() async throws {
        let (client, bridge, _) = try await makeConnectedClient(botModelPolicy: true, hostMemory: true)
        let socketID = bridge.openedSockets.first?.socketID ?? "sock-env-mbp"
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: #"{"type":"providers","subId":"p","providers":[{"instanceId":"codex","driver":"codex","label":"Codex","ready":true,"models":[{"id":"gpt-5.4","label":"GPT-5.4"}]},{"instanceId":"claude","driver":"claude","label":"Claude","ready":true,"models":[{"id":"claude-opus-4-6","label":"Claude Opus 4.6"}]}]}"#
        )
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: #"{"type":"settings","subId":"s","settings":{"proactiveBot":{"enabled":true,"proactivityLevel":"balanced","morningBriefingEnabled":true,"morningBriefingTime":"09:00","morningBriefingWeekdays":[1,2,3,4,5],"contextualNudgesEnabled":true,"paused":false,"sources":{"threadsEnabled":true,"githubEnabled":false,"slackEnabled":false,"slackChannelIds":[],"discordEnabled":false,"discordChannelIds":[]},"mutedRepos":["org/repo"],"mutedChannels":[],"mutedProjects":[],"dailyTokenBudget":50000,"nudgeCooldownMinutes":30}}}"#
        )

        // The host pushes its bots with the cards. It refuses list_bots for itself on a phone connection.
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: #"{"type":"bot_changed","subId":"c","bot":{"botId":"goat","name":"GOAT Bot","purpose":"Main","face":{"shape":"classic","color":"slate","goat":true,"imageUrl":"/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png"},"role":"main","sessionThreadId":"thr-main","defaultModelSelection":{"instanceId":"codex","model":"gpt-5.4"},"approvedFallbacks":[{"selection":{"instanceId":"claude","model":"claude-opus-4-6"},"consent":{"fromProvider":"codex","selection":{"instanceId":"claude","model":"claude-opus-4-6"},"consentedAt":"2026-12-19T00:00:00Z","scope":"bot"}}],"excludeSharedMemory":true}}"#
        )
        await client.waitForDrainIdle()

        bridge.rpcResponder = { method, paramsJSON in
            switch method {
            case "proactive_action":
                let action = ((try? JSONSerialization.jsonObject(with: Data(paramsJSON.utf8)) as? [String: Any])?["action"] as? [String: Any])?["action"] as? String
                switch action {
                case "get_status":
                    return (true, #"{"proactive":{"status":{"enabled":true,"paused":false,"unreadBriefings":0,"pendingDrafts":0,"dailyTokensUsed":10,"dailyTokenBudget":50000,"discordTokenConfigured":true}}}"#, nil)
                case "list_audit":
                    return (true, #"{"proactive":{"audit":[{"id":7,"botId":"goat","runKind":"morning_briefing","triggerKind":"manual","outcome":"delivered","tokenCostEst":120,"sources":["threads"],"detail":"Sent briefing","createdAtMs":1000}]}}"#, nil)
                case "run_now":
                    return (true, #"{"proactive":{"runOutcome":"delivered","message":"Briefing delivered"}}"#, nil)
                default:
                    return (true, #"{"proactive":{}}"#, nil)
                }
            default:
                return (true, "{}", nil)
            }
        }
        bridge.penHttpRequestHandler = { req in
            switch req.path {
            case "/api/media-gen/capabilities":
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"models":[{"provider":"openai","modelId":"gpt-image-1","kind":"image","configured":true,"operations":["generate_image"]},{"provider":"openai","modelId":"unconfigured","kind":"image","configured":false,"operations":["generate_image"]},{"provider":"openai","modelId":"tts-1","kind":"audio","configured":true,"operations":["generate_audio"]}]}"#)
            case "/api/media-gen/generate-image":
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"libraryItemId":"lib-1"}"#)
            case let p where p.hasPrefix("/api/media-gen/library"):
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"items":[{"id":"lib-1","thumbUrl":"/api/media-gen/file/lib-1.png"}]}"#)
            case "/api/bots/avatars/from-media":
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"avatarPath":"/api/bots/avatars/av_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png","mimeType":"image/png","sizeBytes":42}"#)
            default:
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: "{}")
            }
        }
        bridge.penHttpBinaryUploadHandler = { _, _ in
            PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"avatarPath":"/api/bots/avatars/av_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.png","mimeType":"image/png","sizeBytes":4}"#)
        }
        bridge.penHttpFetchHandler = { _, _ in
            PenHttpBinaryResponse(status: 200, contentType: "image/png", data: Data([0x89, 0x50, 0x4E, 0x47]))
        }

        let profileSnap = try await client.loadBotProfileSettings(environmentID: "env-mbp")
        XCTAssertEqual(profileSnap.bots.first?.id, "goat")
        XCTAssertEqual(profileSnap.bots.first?.isMain, true)
        XCTAssertEqual(profileSnap.bots.first?.excludeSharedMemory, true)
        XCTAssertEqual(profileSnap.imageModels, ["openai::gpt-image-1"])

        try await client.renameBotProfile(environmentID: "env-mbp", botID: "goat", name: "GOAT Prime")
        try await client.setBotProfileArchived(environmentID: "env-mbp", botID: "bot-2", archived: true)
        try await client.setBotProfileArchived(environmentID: "env-mbp", botID: "bot-2", archived: false)
        try await client.resetSettingsBotMemory(environmentID: "env-mbp", botID: "goat")
        try await client.resetSettingsBotSession(environmentID: "env-mbp", threadID: "env-mbp::thr-main")
        try await client.setSettingsBotMemoryIsolation(environmentID: "env-mbp", botID: "goat", excluded: false)
        try await client.saveSettingsBotProfile(
            environmentID: "env-mbp",
            botID: "goat",
            update: .init(name: "GOAT Prime", avatarImageURL: nil, colorChanged: true, color: "cobalt", purpose: "Helper")
        )
        let uploadedPath = try await client.uploadSettingsBotAvatar(environmentID: "env-mbp", data: Data([1, 2, 3, 4]), mimeType: "image/png")
        XCTAssertTrue(uploadedPath.hasPrefix("/api/bots/avatars/"))
        let candidate = try await client.generateSettingsBotAvatar(environmentID: "env-mbp", prompt: "goat icon", model: "openai::gpt-image-1")
        XCTAssertEqual(candidate.mediaID, "lib-1")
        let adopted = try await client.adoptSettingsBotAvatar(environmentID: "env-mbp", mediaID: "lib-1")
        XCTAssertTrue(adopted.hasPrefix("/api/bots/avatars/"))
        let bytes = try await client.loadSettingsBotAvatar(environmentID: "env-mbp", path: uploadedPath)
        XCTAssertEqual(bytes, Data([0x89, 0x50, 0x4E, 0x47]))

        // Path traversal / external URL on avatar download must fail closed.
        do {
            _ = try await client.loadSettingsBotAvatar(environmentID: "env-mbp", path: "https://evil.example/a.png")
            XCTFail("External avatar URL must be rejected")
        } catch {}

        let modelsSnap = try await client.loadSettingsBotModels(environmentID: "env-mbp")
        XCTAssertEqual(modelsSnap.selected.model, "gpt-5.4")
        XCTAssertTrue(modelsSnap.backupsSupported)
        XCTAssertEqual(modelsSnap.fallbacks.count, 1)
        try await client.setSettingsBotModel(environmentID: "env-mbp", botID: "goat", selection: .init(instanceID: "claude", model: "claude-opus-4-6", label: "Claude", providerLabel: "Claude"))
        try await client.setSettingsBotFallbacks(environmentID: "env-mbp", botID: "goat", fallbacks: modelsSnap.fallbacks)

        let proactiveSnap = try await client.loadSettingsBotProactive(environmentID: "env-mbp")
        XCTAssertTrue(proactiveSnap.discordTokenConfigured)
        XCTAssertEqual(proactiveSnap.settings.morningBriefingTime, "09:00")
        XCTAssertEqual(proactiveSnap.audit.first?.id, 7)
        try await client.saveSettingsBotProactive(environmentID: "env-mbp", settings: proactiveSnap.settings)
        let runMsg = try await client.runSettingsBotProactive(environmentID: "env-mbp")
        XCTAssertEqual(runMsg, "Briefing delivered")
        try await client.setSettingsBotProactiveDiscordToken(environmentID: "env-mbp", token: "disc-tok")
        try await client.unmuteSettingsBotProactiveSource(environmentID: "env-mbp", kind: "github", sourceID: "org/repo")

        XCTAssertTrue(bridge.recordedRPCs.contains(where: { $0.method == "clear_session" && decode($0.paramsJSON)["reason"] as? String == "bot_session_reset" }))
        XCTAssertTrue(bridge.recordedRPCs.contains(where: { $0.method == "archive_bot" }))
        XCTAssertTrue(bridge.recordedRPCs.contains(where: { $0.method == "restore_bot" }))
        XCTAssertTrue(bridge.recordedRPCs.contains(where: { $0.method == "reset_bot_memory" }))
    }

    func testProactiveSettingsAreNotSavedBeforeTheyArriveAndKeepTheDeliveryMode() async throws {
        let (client, bridge, _) = try await makeConnectedClient()
        let socketID = bridge.openedSockets.first?.socketID ?? "sock-env-mbp"
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }

        let before = try await client.loadSettingsBotProactive(environmentID: "env-mbp")
        XCTAssertFalse(before.settingsLoaded)
        do {
            try await client.saveSettingsBotProactive(environmentID: "env-mbp", settings: before.settings)
            XCTFail("Settings that never arrived must not be saved")
        } catch {}
        XCTAssertFalse(bridge.recordedRPCs.contains(where: { $0.method == "update_settings" }))

        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: #"{"type":"settings","subId":"s","settings":{"proactiveBot":{"enabled":false,"deliveryMode":"card_only"}}}"#
        )
        let loaded = try await client.loadSettingsBotProactive(environmentID: "env-mbp")
        XCTAssertTrue(loaded.settingsLoaded)
        XCTAssertFalse(loaded.settings.enabled)
        var next = loaded.settings
        next.enabled = true
        try await client.saveSettingsBotProactive(environmentID: "env-mbp", settings: next)
        let rpc = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "update_settings" }))
        let sent = try XCTUnwrap(decode(rpc.paramsJSON)["proactiveBot"] as? [String: Any])
        XCTAssertEqual(sent["deliveryMode"] as? String, "card_only")
        XCTAssertEqual(sent["enabled"] as? Bool, true)
    }

    func testCutoverGatedAndDeferredLiveClientForwardsBotSettingsPostCutover() async throws {
        final class NoopTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
            func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { 1 }
            func end(_ taskID: Int) {}
        }
        let cacheDir = FileManager.default.temporaryDirectory.appendingPathComponent("bot-settings-cutover-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: cacheDir) }

        let locked = GoatAppBootstrap(
            identity: .dev,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: false)),
            taskRunner: NoopTaskRunner(),
            keychainBackend: InMemoryKeychainForRealHub(),
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/locked.db"),
            cacheDirectoryOverride: cacheDir,
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        do {
            _ = try await locked.coreClient.loadBotSettingsHome()
            XCTFail("Locked cutover gate must block loadBotSettingsHome")
        } catch {}

        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain, accessGroup: GoatAppIdentity.dev.keychainAccessGroup)
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-1", nodeID: "env-1", displayName: "Studio",
                remoteNoisePubB64: Data(repeating: 0x44, count: 32).base64EncodedString(),
                relays: ["wss://158-180-76-7.sslip.io"], direct: ["100.64.0.9:47021"],
                hostAddress: "100.64.0.9:47021", routeKindRaw: "tailscale_direct"
            )
        ])
        let unlocked = GoatAppBootstrap(
            identity: .dev,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopTaskRunner(),
            keychainBackend: keychain,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/unlocked.db"),
            cacheDirectoryOverride: cacheDir,
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        let home = try await unlocked.coreClient.loadBotSettingsHome()
        XCTAssertFalse(home.supported, "Offline host without goatBotHome/poolBrain must report supported == false")
        XCTAssertEqual(home.targets.map(\.id), ["env-1"], "DeferredLiveGoatCoreClient must forward loadBotSettingsHome to LiveGoatCoreClient")
        XCTAssertEqual(home.homeID, "env-1")
    }

    func testC4SecurityScopesFailClosedOAuthUrlValidationAvatarPathsAndP2Fixes() async throws {
        // 1. Before phone_hello and on null/malformed scopes, canWriteSettings / canOperate fail closed.
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-sec", nodeID: "env-sec", displayName: "Sec Mac",
                remoteNoisePubB64: Data(repeating: 0x55, count: 32).base64EncodedString(),
                relays: ["wss://158-180-76-7.sslip.io"], direct: [], hostAddress: "", routeKindRaw: "pen_relay"
            )
        ])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let sock = bridge.openedSockets.first?.socketID ?? "sock-env-sec"

        // Pre-phone_hello must fail closed even though socket is online.
        let preHelloHome = try await client.loadBotSettingsHome()
        XCTAssertEqual(preHelloHome.targets.first?.writable, false)
        let preHelloProactive = try await client.loadSettingsBotProactive(environmentID: "env-sec")
        XCTAssertFalse(preHelloProactive.canWrite)
        XCTAssertFalse(preHelloProactive.canOperate)

        // Malformed `"scopes": null` must fail closed (not treat as legacy nil).
        bridge.emitInboundFrame(
            environmentID: "env-sec", socketID: sock,
            rawJSON: #"{"type":"phone_hello","environmentId":"env-sec","label":"Sec Mac","scopes":null,"hello":{"capabilities":["host_memory"]}}"#
        )
        let nullScopesHome = try await client.loadBotSettingsHome()
        XCTAssertEqual(nullScopesHome.targets.first?.writable, false)

        // Valid scopes + settings with explicit `"machine": null` and `"settingsReadIssue": null` must apply.
        bridge.emitInboundFrame(
            environmentID: "env-sec", socketID: sock,
            rawJSON: #"{"type":"phone_hello","environmentId":"env-sec","label":"Sec Mac","scopes":["settings:write","orchestration:operate"],"hello":{"capabilities":["host_memory","bot_model_policy/1"]}}"#
        )
        bridge.emitInboundFrame(
            environmentID: "env-sec", socketID: sock,
            rawJSON: #"{"type":"settings","subId":"s","machine":null,"settingsReadIssue":null,"settings":{"goatBotAlerts":"off"}}"#
        )
        let alerts = try await client.loadBotAlertSettings()
        XCTAssertEqual(alerts.first?.writable, true)
        XCTAssertEqual(alerts.first?.alerts, .off)

        // fleet_delta with `"homeNodeId": null` clears cached fleetHomeNodeID (P2 #2).
        bridge.emitInboundFrame(environmentID: "env-sec", socketID: sock, rawJSON: #"{"type":"fleet","homeNodeId":"env-sec"}"#)
        bridge.emitInboundFrame(environmentID: "env-sec", socketID: sock, rawJSON: #"{"type":"fleet_delta","homeNodeId":null}"#)
        XCTAssertNil(client.frames.botSettings.snapshot(for: "env-sec").fleetHomeNodeID)

        // 2. OAuth & Telegram deep-link URL validation (Finding #5).
        XCTAssertNotNil(LiveGoatCoreClient.validatedBotChannelOAuthURL("https://slack.com/oauth/v2/authorize", platform: .slack))
        XCTAssertNil(LiveGoatCoreClient.validatedBotChannelOAuthURL("http://slack.com/oauth", platform: .slack))
        XCTAssertNil(LiveGoatCoreClient.validatedBotChannelOAuthURL("javascript:alert(1)", platform: .slack))
        XCTAssertNil(LiveGoatCoreClient.validatedBotChannelOAuthURL("https://user:pass@slack.com/oauth", platform: .slack))
        XCTAssertNotNil(LiveGoatCoreClient.validatedBotChannelOAuthURL("tg://resolve?domain=goat", platform: .telegram))
        XCTAssertNotNil(LiveGoatCoreClient.validatedBotChannelOAuthURL("https://t.me/goat_bot?start=1", platform: .telegram))
        XCTAssertNil(LiveGoatCoreClient.validatedBotChannelOAuthURL("https://evil.example/goat", platform: .telegram))
        XCTAssertNil(LiveGoatCoreClient.validatedTelegramDeepLinkURL("tg://user@resolve?domain=goat"))

        // 3. Avatar path validation (Finding #7 + P2 #4).
        XCTAssertTrue(LiveGoatCoreClient.isValidBotAvatarPath("/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png"))
        XCTAssertFalse(LiveGoatCoreClient.isValidBotAvatarPath("/api/bots/avatars/not-valid.png"))
        for badPath in [
            "/api/media-gen/capabilities",
            "/api/media-gen/library?kind=image",
            "/api/media-gen/file/tok#frag",
            "/api/bots/avatars//evil.png",
            "/api/bots/avatars/%2e%2e/secret",
            "/api/media-gen/file/a%2fb",
        ] {
            do {
                _ = try await client.loadSettingsBotAvatar(environmentID: "env-sec", path: badPath)
                XCTFail("Bad avatar path must fail closed: \(badPath)")
            } catch {}
        }

        // 4. Nested error message on avatar upload (P2 #3) & transient list_bots failure never clobbers BotFace (P2 #1).
        bridge.penHttpBinaryUploadHandler = { _, _ in
            PenHttpUploadResponse(status: 413, contentType: "application/json", body: #"{"error":{"message":"Avatar exceeds 2 MB limit"}}"#)
        }
        do {
            _ = try await client.uploadSettingsBotAvatar(environmentID: "env-sec", data: Data([1, 2]), mimeType: "image/png")
            XCTFail("Expected upload error")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Avatar exceeds 2 MB limit"))
        }

        bridge.rpcResponder = { method, _ in
            if method == "list_bots" { return (false, nil, "temporary timeout") }
            return (true, "{}", nil)
        }
        do {
            try await client.saveSettingsBotProfile(
                environmentID: "env-sec", botID: "goat",
                update: .init(name: nil, avatarImageURL: nil, colorChanged: true, color: "cobalt")
            )
            XCTFail("saveSettingsBotProfile must throw while the bots are not known instead of clobbering BotFace")
        } catch {}
        XCTAssertFalse(bridge.recordedRPCs.contains(where: { $0.method == "update_bot" }))
    }
}

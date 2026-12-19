import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression suite for iOS #6758 P0/P1 BotSettings fixes:
/// - P18A-01: `supportsHome` gated on `goatBotHome` capability / `poolBrain`; `changeBotSettingsHome`
///   never mutates `activeMachineID`, writes `update_settings({ goatBotHome })` or `pool_primary_set`,
///   and reflects what the host reports.
/// - P18A-02 (Class C4): `loadBotSettingsChannels` and `performBotChannelOperation` target the
///   resolved GOAT Bot home, never `activeMachineID`.
/// - P18A-03: `loadBotSettingsChannels` awaits `host_status` instead of sticking on `.checking`,
///   and fails retryably if `host_status` does not arrive in time.
/// - P18A-04: Connectors select an online machine when `activeMachineID` is offline.
/// - Offline closed-write invariant: `canWriteSettings` / `canOperate` always receive real connection state.
final class M3IntiOSBotSettingsP18AFixesTests: XCTestCase {

    private func encode(_ obj: [String: Any]) -> String {
        let data = (try? JSONSerialization.data(withJSONObject: obj, options: [])) ?? Data()
        return String(decoding: data, as: UTF8.self)
    }

    private func decode(_ json: String) -> [String: Any] {
        (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any] ?? [:]
    }

    private func makeMachineRecord(envID: String, label: String) -> PersistedPairedMachineRecord {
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
    }

    private func makeTwoMachineClient(
        firstEnv: String = "env-active",
        firstLabel: String = "Active Mac",
        secondEnv: String = "env-home",
        secondLabel: String = "Home Mac",
        connectFirst: Bool = true,
        connectSecond: Bool = true
    ) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, [String: String]) {
        let bridge = FakeNativeClientBridge()
        if !connectFirst { bridge.failingConnectEnvironments.insert(firstEnv) }
        if !connectSecond { bridge.failingConnectEnvironments.insert(secondEnv) }
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            makeMachineRecord(envID: firstEnv, label: firstLabel),
            makeMachineRecord(envID: secondEnv, label: secondLabel),
        ])
        store.saveActiveMachineID(firstEnv)
        // Answer background `list_bots` fired on socket open so it never hangs.
        bridge.rpcResponder = { method, _ in
            if method == "list_bots" { return (true, #"{"bots":[]}"#, nil) }
            return (true, "{}", nil)
        }
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 50_000_000,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        var sockets: [String: String] = [:]
        for opened in bridge.openedSockets {
            sockets[opened.nodeID] = opened.socketID
        }
        // Let drain queue apply socket state transitions deterministically.
        client.drainQueue.sync {}
        return (client, bridge, sockets)
    }

    private func emitHello(
        bridge: FakeNativeClientBridge,
        envID: String,
        socketID: String,
        label: String,
        capabilities: [String] = ["host_memory"],
        scopes: [String] = ["settings:write", "orchestration:operate"]
    ) {
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: socketID,
            rawJSON: encode([
                "type": "phone_hello",
                "environmentId": envID,
                "label": label,
                "phoneId": "phone-1",
                "scopes": scopes,
                "hello": ["capabilities": capabilities],
            ])
        )
    }

    private func emitHostStatus(
        bridge: FakeNativeClientBridge,
        envID: String,
        socketID: String,
        botChannels: Bool = true,
        slackChannel: Bool = false,
        poolBrain: [String: Any]? = nil
    ) {
        var obj: [String: Any] = [
            "type": "host_status",
            "subId": "sub-hs",
            "botChannels": botChannels,
            "slackChannel": slackChannel,
            "botModelPolicy": true,
        ]
        if let poolBrain {
            obj["poolBrain"] = poolBrain
        }
        bridge.emitInboundFrame(environmentID: envID, socketID: socketID, rawJSON: encode(obj))
    }

    // MARK: - P18A-01

    func testP18A01NonPoolHostWithoutGoatBotHomeCapabilityReturnsUnsupportedAndRefusesChangeWithoutMutatingActiveMachine() async throws {
        let (client, bridge, sockets) = try await makeTwoMachineClient()
        let sockA = try XCTUnwrap(sockets["env-active"])
        let sockB = try XCTUnwrap(sockets["env-home"])
        emitHello(bridge: bridge, envID: "env-active", socketID: sockA, label: "Active Mac", capabilities: ["host_memory"])
        emitHello(bridge: bridge, envID: "env-home", socketID: sockB, label: "Home Mac", capabilities: ["host_memory"])
        emitHostStatus(bridge: bridge, envID: "env-active", socketID: sockA)
        emitHostStatus(bridge: bridge, envID: "env-home", socketID: sockB)

        let home = try await client.loadBotSettingsHome()
        XCTAssertFalse(home.supported, "Hosts without goatBotHome capability or poolBrain must report supported == false")
        XCTAssertTrue(home.targets.allSatisfy { !$0.supportsHome }, "No target without goatBotHome/poolBrain may claim supportsHome")

        let rpcsBefore = bridge.recordedRPCs.count
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        do {
            try await client.changeBotSettingsHome(environmentID: "env-home")
            XCTFail("changeBotSettingsHome must throw when host does not support home switching")
        } catch {}

        XCTAssertEqual(bridge.recordedRPCs.count, rpcsBefore, "Must not send RPC when host does not support home switching")
        XCTAssertEqual(client.botSettingsMachineSnapshot().activeID, "env-active", "changeBotSettingsHome must NEVER mutate activeMachineID")
    }

    func testP18A01GoatBotHomeCapabilityWritesUpdateSettingsNeverMutatesActiveMachineAndShowsHostReportedHome() async throws {
        let (client, bridge, sockets) = try await makeTwoMachineClient()
        let sockA = try XCTUnwrap(sockets["env-active"])
        let sockB = try XCTUnwrap(sockets["env-home"])
        emitHello(bridge: bridge, envID: "env-active", socketID: sockA, label: "Active Mac", capabilities: ["goatBotHome"])
        emitHello(bridge: bridge, envID: "env-home", socketID: sockB, label: "Home Mac", capabilities: ["goatBotHome"])
        emitHostStatus(bridge: bridge, envID: "env-active", socketID: sockA)
        emitHostStatus(bridge: bridge, envID: "env-home", socketID: sockB)

        // Before settings frames arrive, resolution is unknown.
        let beforeSettings = try await client.loadBotSettingsHome()
        XCTAssertTrue(beforeSettings.supported)
        XCTAssertFalse(beforeSettings.resolutionKnown)
        XCTAssertNil(beforeSettings.homeID)
        XCTAssertNil(beforeSettings.resolvedProactiveTargetID)

        // Both hosts report initial claim pointing to env-home.
        let initialSettings = encode([
            "type": "settings",
            "subId": "s",
            "settings": [
                "goatBotHome": [
                    "environmentId": "env-home",
                    "claimedAt": 1000,
                    "claimId": "claim-initial",
                ],
            ],
        ])
        bridge.emitInboundFrame(environmentID: "env-active", socketID: sockA, rawJSON: initialSettings)
        bridge.emitInboundFrame(environmentID: "env-home", socketID: sockB, rawJSON: initialSettings)

        let home = try await client.loadBotSettingsHome()
        XCTAssertTrue(home.supported)
        XCTAssertTrue(home.resolutionKnown)
        XCTAssertEqual(home.homeID, "env-home")
        XCTAssertEqual(home.resolvedProactiveTargetID, "env-home")

        // Moving home to env-active writes update_settings({ goatBotHome }) to BOTH connected writable hosts
        // and reflects what the host reports back, without mutating activeMachineID.
        bridge.rpcResponder = { method, paramsJSON in
            guard method == "update_settings" else { return (false, nil, "unexpected method \(method)") }
            let body = (try? JSONSerialization.jsonObject(with: Data(paramsJSON.utf8)) as? [String: Any]) ?? [:]
            if let claim = body["goatBotHome"] as? [String: Any] {
                let frame = (try? JSONSerialization.data(withJSONObject: [
                    "type": "settings",
                    "subId": "s",
                    "settings": ["goatBotHome": claim],
                ])) ?? Data()
                let frameText = String(decoding: frame, as: UTF8.self)
                bridge.emitInboundFrame(environmentID: "env-active", socketID: sockA, rawJSON: frameText)
                bridge.emitInboundFrame(environmentID: "env-home", socketID: sockB, rawJSON: frameText)
            }
            return (true, "{}", nil)
        }

        try await client.changeBotSettingsHome(environmentID: "env-active")
        let updateRPCs = bridge.recordedRPCs.filter { $0.method == "update_settings" }
        XCTAssertEqual(Set(updateRPCs.map(\.environmentID)), ["env-active", "env-home"])
        for rpc in updateRPCs {
            let params = decode(rpc.paramsJSON)
            let claim = try XCTUnwrap(params["goatBotHome"] as? [String: Any])
            XCTAssertEqual(claim["environmentId"] as? String, "env-active")
            XCTAssertGreaterThan((claim["claimedAt"] as? NSNumber)?.int64Value ?? 0, 1000)
            XCTAssertFalse(((claim["claimId"] as? String) ?? "").isEmpty)
        }

        let movedHome = try await client.loadBotSettingsHome()
        XCTAssertEqual(movedHome.homeID, "env-active")

        // Now move back to env-home while activeMachineID stays env-active.
        try await client.changeBotSettingsHome(environmentID: "env-home")
        let movedBack = try await client.loadBotSettingsHome()
        XCTAssertEqual(movedBack.homeID, "env-home")
        XCTAssertEqual(client.botSettingsMachineSnapshot().activeID, "env-active", "changeBotSettingsHome must NEVER mutate activeMachineID")

        // If the host rejects update_settings, changeBotSettingsHome throws and homeID stays what host reported.
        bridge.rpcResponder = { _, _ in (false, nil, "settings write refused") }
        do {
            try await client.changeBotSettingsHome(environmentID: "env-active")
            XCTFail("Expected changeBotSettingsHome to throw on host rejection")
        } catch {}
        let afterReject = try await client.loadBotSettingsHome()
        XCTAssertEqual(afterReject.homeID, "env-home", "Refused write must not fabricate a home change")
    }

    func testP18A01PoolBrainParsesStringPrimarySetSendsPoolPrimarySetAndNeverMutatesActiveMachine() async throws {
        let (client, bridge, sockets) = try await makeTwoMachineClient()
        let sockA = try XCTUnwrap(sockets["env-active"])
        let sockB = try XCTUnwrap(sockets["env-home"])
        emitHello(bridge: bridge, envID: "env-active", socketID: sockA, label: "Active Mac")
        emitHello(bridge: bridge, envID: "env-home", socketID: sockB, label: "Home Mac")
        // Canonical Rust PoolBrainStatus: `primarySet` is Option<String> nodeId, NOT Bool.
        emitHostStatus(bridge: bridge, envID: "env-active", socketID: sockA, poolBrain: [
            "machine": "env-active",
            "primarySet": "env-home",
            "primary": "env-home",
            "answering": "env-home",
        ])
        emitHostStatus(bridge: bridge, envID: "env-home", socketID: sockB, poolBrain: [
            "machine": "env-home",
            "primarySet": "env-home",
            "primary": "env-home",
            "answering": "env-home",
        ])

        let home = try await client.loadBotSettingsHome()
        XCTAssertTrue(home.supported)
        XCTAssertTrue(home.resolutionKnown)
        XCTAssertEqual(home.homeID, "env-home")
        XCTAssertEqual(home.resolvedProactiveTargetID, "env-home")

        bridge.rpcResponder = { method, _ in
            guard method == "pool_primary_set" else { return (false, nil, "unexpected") }
            return (true, #"{"poolPrimary":{"primarySet":"env-home"}}"#, nil)
        }
        try await client.changeBotSettingsHome(environmentID: "env-home")
        let poolRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "pool_primary_set" }))
        XCTAssertEqual(decode(poolRPC.paramsJSON)["primary"] as? String, "env-home")
        XCTAssertEqual(client.botSettingsMachineSnapshot().activeID, "env-active", "pool_primary_set must NEVER mutate activeMachineID")

        // Pool Auto (primarySet omitted, primary omitted) reports resolutionKnown == true, homeID == nil.
        emitHostStatus(bridge: bridge, envID: "env-active", socketID: sockA, poolBrain: ["machine": "env-active"])
        emitHostStatus(bridge: bridge, envID: "env-home", socketID: sockB, poolBrain: ["machine": "env-home"])
        let autoHome = try await client.loadBotSettingsHome()
        XCTAssertTrue(autoHome.supported)
        XCTAssertTrue(autoHome.resolutionKnown)
        XCTAssertNil(autoHome.homeID)
    }

    // MARK: - P18A-02 (Class C4)

    func testP18A02ChannelsReadAndOperationsTargetResolvedGoatBotHomeNotActiveMachine() async throws {
        let (client, bridge, sockets) = try await makeTwoMachineClient()
        let sockA = try XCTUnwrap(sockets["env-active"])
        let sockB = try XCTUnwrap(sockets["env-home"])
        emitHello(bridge: bridge, envID: "env-active", socketID: sockA, label: "Active Mac")
        emitHello(bridge: bridge, envID: "env-home", socketID: sockB, label: "Home Mac")
        emitHostStatus(bridge: bridge, envID: "env-active", socketID: sockA, botChannels: true, poolBrain: [
            "machine": "env-active",
            "primarySet": "env-home",
            "primary": "env-home",
        ])
        emitHostStatus(bridge: bridge, envID: "env-home", socketID: sockB, botChannels: true, poolBrain: [
            "machine": "env-home",
            "primarySet": "env-home",
            "primary": "env-home",
        ])

        bridge.rpcResponder = { method, paramsJSON in
            guard method == "bot_channel" else { return (false, nil, "unexpected") }
            let req = (try? JSONSerialization.jsonObject(with: Data(paramsJSON.utf8)) as? [String: Any])?["request"] as? [String: Any]
            switch req?["op"] as? String {
            case "list_connections":
                return (true, #"{"botChannel":{"kind":"connections","connections":[]}}"#, nil)
            case "start_oauth":
                return (true, #"{"botChannel":{"kind":"oauth_start","oauthStart":{"authorizeUrl":"https://slack.com/oauth/v2/authorize?state=s1","state":"s1"}}}"#, nil)
            case "test_ping":
                return (true, #"{"botChannel":{"kind":"ping","ping":{"ok":true,"message":"ok"}}}"#, nil)
            default:
                return (true, #"{"botChannel":{"kind":"ok"}}"#, nil)
            }
        }

        let snap = try await client.loadBotSettingsChannels()
        guard case let .available(computer, _) = snap else {
            return XCTFail("Expected .available on Home Mac, got \(snap)")
        }
        XCTAssertEqual(computer, "Home Mac", "Channels must read from GOAT Bot home, not activeMachineID")
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "bot_channel" }.map(\.environmentID), ["env-home"])

        _ = try await client.performBotChannelOperation(.startOAuth(platform: .slack, callbackOrigin: "goat2-dev://oauth/callback"))
        _ = try await client.performBotChannelOperation(.testPing(platform: .slack, connectionID: "c1"))
        let channelRPCs = bridge.recordedRPCs.filter { $0.method == "bot_channel" }
        XCTAssertTrue(
            channelRPCs.allSatisfy { $0.environmentID == "env-home" },
            "Every bot_channel RPC must target env-home, never env-active; got \(channelRPCs.map(\.environmentID))"
        )

        // When env-home goes offline while env-active stays online, Channels MUST report Home Mac offline
        // and refuse operations instead of redirecting to env-active.
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-home", socketID: sockB, state: "closed", detail: nil)],
            hasMore: false
        ))
        client.drainQueue.sync {}

        let offlineSnap = try await client.loadBotSettingsChannels()
        XCTAssertEqual(offlineSnap, .offline(computer: "Home Mac"))
        do {
            _ = try await client.performBotChannelOperation(.testPing(platform: .slack, connectionID: "c1"))
            XCTFail("Channel op must fail closed when GOAT Bot home is offline")
        } catch {}
        XCTAssertFalse(
            bridge.recordedRPCs.filter { $0.method == "bot_channel" }.contains(where: { $0.environmentID == "env-active" }),
            "Channel op must NEVER fall back to activeMachineID when home is offline"
        )
    }

    func testP18A02ChannelsTargetsFleetHomeNodeIDWhenNonPoolActiveMachineDiffers() async throws {
        let (client, bridge, sockets) = try await makeTwoMachineClient()
        let sockA = try XCTUnwrap(sockets["env-active"])
        let sockB = try XCTUnwrap(sockets["env-home"])
        emitHello(bridge: bridge, envID: "env-active", socketID: sockA, label: "Active Mac")
        emitHello(bridge: bridge, envID: "env-home", socketID: sockB, label: "Home Mac")
        emitHostStatus(bridge: bridge, envID: "env-active", socketID: sockA, botChannels: true)
        emitHostStatus(bridge: bridge, envID: "env-home", socketID: sockB, botChannels: true)
        bridge.emitInboundFrame(environmentID: "env-active", socketID: sockA, rawJSON: #"{"type":"fleet_summary","subId":"f","seq":1,"machines":[],"alertCount":0,"homeNodeId":"env-home"}"#)

        bridge.rpcResponder = { _, _ in (true, #"{"botChannel":{"kind":"connections","connections":[]}}"#, nil) }

        let snap = try await client.loadBotSettingsChannels()
        guard case let .available(computer, _) = snap else {
            return XCTFail("Expected .available on Home Mac, got \(snap)")
        }
        XCTAssertEqual(computer, "Home Mac")
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "bot_channel" }.map(\.environmentID), ["env-home"])
    }

    // MARK: - P18A-03

    func testP18A03ChannelsAwaitsHostStatusInsteadOfStickingOnCheckingAndThrowsRetryableOnTimeout() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { method, _ in
            if method == "bot_channel" {
                return (true, #"{"botChannel":{"kind":"connections","connections":[]}}"#, nil)
            }
            return (true, #"{"bots":[]}"#, nil)
        }
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([makeMachineRecord(envID: "env-1", label: "Studio")])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 500_000_000,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        client.drainQueue.sync {}
        let sock = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        emitHello(bridge: bridge, envID: "env-1", socketID: sock, label: "Studio")
        // Intentionally do NOT emit host_status yet!

        let loadTask = Task { try await client.loadBotSettingsChannels() }
        // Yield to let loadBotSettingsChannels register its host_status waiter, then deliver host_status.
        await Task.yield()
        await Task.yield()
        emitHostStatus(bridge: bridge, envID: "env-1", socketID: sock, botChannels: true)

        let snap = try await loadTask.value
        guard case let .available(computer, _) = snap else {
            return XCTFail("Expected .available after host_status arrived, got \(snap)")
        }
        XCTAssertEqual(computer, "Studio")

        // Timeout path: when host_status never arrives within timeout, throw retryable error instead of sticking on .checking.
        let timeoutBridge = FakeNativeClientBridge()
        timeoutBridge.rpcResponder = { method, _ in
            if method == "bot_channel" {
                return (true, #"{"botChannel":{"kind":"connections","connections":[]}}"#, nil)
            }
            return (true, #"{"bots":[]}"#, nil)
        }
        let timeoutStore = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        timeoutStore.savePairedMachines([makeMachineRecord(envID: "env-t", label: "Slow Mac")])
        let timeoutClient = LiveGoatCoreClient(
            bridge: timeoutBridge,
            machineStore: timeoutStore,
            botSettingsHostStatusWaitTimeoutNanoseconds: 20_000_000,
            enableNetworkMonitor: false
        )
        _ = try await timeoutClient.loadWorkspaceSnapshot()
        timeoutClient.drainQueue.sync {}
        let timeoutSock = try XCTUnwrap(timeoutBridge.openedSockets.first?.socketID)
        emitHello(bridge: timeoutBridge, envID: "env-t", socketID: timeoutSock, label: "Slow Mac")

        do {
            let unexpected = try await timeoutClient.loadBotSettingsChannels()
            XCTFail("Expected retryable error on host_status timeout instead of \(unexpected)")
        } catch {}

        // Once host_status arrives later, Retry succeeds immediately.
        emitHostStatus(bridge: timeoutBridge, envID: "env-t", socketID: timeoutSock, botChannels: true)
        let retrySnap = try await timeoutClient.loadBotSettingsChannels()
        guard case let .available(retryComputer, _) = retrySnap else {
            return XCTFail("Expected .available on retry, got \(retrySnap)")
        }
        XCTAssertEqual(retryComputer, "Slow Mac")
    }

    // MARK: - P18A-04

    func testP18A04ConnectorsTargetsOnlineMachineWhenActiveMachineIsOffline() async throws {
        let (client, bridge, sockets) = try await makeTwoMachineClient(
            firstEnv: "env-active",
            firstLabel: "Offline Active Mac",
            secondEnv: "env-online",
            secondLabel: "Online Studio",
            connectFirst: false,
            connectSecond: true
        )
        let sockB = try XCTUnwrap(sockets["env-online"])
        emitHello(bridge: bridge, envID: "env-online", socketID: sockB, label: "Online Studio")
        emitHostStatus(bridge: bridge, envID: "env-online", socketID: sockB)

        bridge.penHttpRequestHandler = { req in
            switch (req.method, req.path) {
            case ("GET", "/api/connectors/snapshot"):
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"connectors":[{"id":"gmail","displayName":"Gmail","enabled":true,"onboardingState":"ready","health":"healthy"}],"channels":[],"standingGrants":[],"pendingApprovals":[]}"#)
            case ("GET", "/api/connectors/bots"):
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"bots":[]}"#)
            default:
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"ok":true}"#)
            }
        }

        let snap = try await client.loadBotSettingsConnectors()
        guard case let .detailed(connectors, _, _, _, _) = snap else {
            return XCTFail("Expected .detailed connectors from online machine, got \(snap)")
        }
        XCTAssertEqual(connectors.first?.id, "gmail")
        XCTAssertTrue(bridge.recordedPenHttpRequests.allSatisfy { $0.nodeID == "env-online" })

        try await client.setBotSettingsConnectorEnabled(id: "gmail", enabled: false)
        _ = try await client.performSettingsConnectorAction(.revokeGrant(id: "g1"))
        XCTAssertTrue(bridge.recordedPenHttpRequests.allSatisfy { $0.nodeID == "env-online" })

        // Even if env-active later reconnects, mutations on the already-loaded Connectors view stay pinned to env-online.
        bridge.failingConnectEnvironments.remove("env-active")
        _ = try await client.loadWorkspaceSnapshot()
        client.drainQueue.sync {}
        try await client.setBotSettingsConnectorEnabled(id: "gmail", enabled: true)
        XCTAssertEqual(bridge.recordedPenHttpRequests.last?.nodeID, "env-online")
    }

    func testWaitForProjectAvoidsDateGreaterThanOrEqualOperator() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        let manager = LiveProjectsManagerClient(client: client)
        let missing = await manager.waitForProject(environmentID: "env-missing", projectID: "proj-missing", timeoutMs: 0)
        XCTAssertNil(missing)
    }

    // MARK: - Offline closed-write invariant

    func testOfflineSnapshotsNeverReportWritableOrOperable() async throws {
        let (client, bridge, sockets) = try await makeTwoMachineClient(
            firstEnv: "env-1",
            firstLabel: "Mac 1",
            secondEnv: "env-2",
            secondLabel: "Mac 2",
            connectFirst: true,
            connectSecond: false
        )
        let sock1 = try XCTUnwrap(sockets["env-1"])
        emitHello(bridge: bridge, envID: "env-1", socketID: sock1, label: "Mac 1", capabilities: ["goatBotHome", "host_memory"])
        emitHostStatus(bridge: bridge, envID: "env-1", socketID: sock1)

        // Disconnect env-1 while fetchAvailableImageModels runs (after list_bots succeeds)
        // so the returned snapshot is constructed while the machine is offline.
        bridge.rpcResponder = { method, _ in
            if method == "list_bots" {
                return (true, #"{"bots":[{"botId":"goat","name":"GOAT Bot","role":"main","defaultModelSelection":{"instanceId":"codex","model":"gpt-5.4"}}]}"#, nil)
            }
            return (true, "{}", nil)
        }
        bridge.penHttpRequestHandler = { _ in
            bridge.triggerWake(with: NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: "env-1", socketID: sock1, state: "closed", detail: nil)],
                hasMore: false
            ))
            client.drainQueue.sync {}
            return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"models":[]}"#)
        }

        let profileSnap = try await client.loadBotProfileSettings(environmentID: "env-1")
        XCTAssertFalse(profileSnap.connected, "Profile snapshot must reflect real disconnected state")
        XCTAssertFalse(profileSnap.writable, "Offline profile snapshot must report writable == false")
        XCTAssertFalse(profileSnap.canManage, "Offline profile snapshot must report canManage == false")

        let home = try await client.loadBotSettingsHome()
        XCTAssertEqual(home.targets.first(where: { $0.id == "env-1" })?.connected, false)
        XCTAssertEqual(home.targets.first(where: { $0.id == "env-1" })?.writable, false)
        let alerts = try await client.loadBotAlertSettings()
        XCTAssertEqual(alerts.first(where: { $0.id == "env-1" })?.writable, false)
        let proactive = try await client.loadSettingsBotProactive(environmentID: "env-1")
        XCTAssertFalse(proactive.connected)
        XCTAssertFalse(proactive.canWrite)
        XCTAssertFalse(proactive.canOperate)
    }
}

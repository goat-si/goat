import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class LiveMemoryTests: XCTestCase {
    private func makeLive(_ bridge: FakeNativeClientBridge) -> LiveGoatCoreClient {
        LiveGoatCoreClient(bridge: bridge, machineStore: NativePairedMachineStore(backend: InMemoryKeychainForRealHub()),
                           enableNetworkMonitor: false)
    }

    func testLiveClientExposesBothMemoryEntryPoints() {
        let client: any GoatCoreClientProtocol = makeLive(FakeNativeClientBridge())
        XCTAssertTrue(client.canLoadMemory)
        XCTAssertTrue(client is any GoatLibraryClientProtocol)
    }
}

private struct EmptyMemoryCatalog: LocalCatalogMetadataProvider {
    func readCatalogMetadataEnvelopeJSON() throws -> String? { nil }
}

extension LiveMemoryTests {
    private func hello(_ bridge: FakeNativeClientBridge, _ client: LiveGoatCoreClient, id: String = "a",
                       caps: [String] = ["host_memory", "host_memory_settings"],
                       scopes: [String] = ["memory:read", "memory:write", "orchestration:read", "settings:write"]) {
        client.lock.withLock { client.socketIDByEnv[id] = "socket-" + id }
        bridge.emitInboundFrame(environmentID: id, socketID: "socket-" + id, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello", "hello": ["capabilities": caps], "scopes": scopes, "environmentId": id,
        ]))
    }

    private func subID(_ bridge: FakeNativeClientBridge, _ topic: String) async throws -> String {
        let deadline = ContinuousClock.now + .seconds(3)
        while ContinuousClock.now < deadline {
            for entry in bridge.rawFramesSent.reversed() where entry.socketID == "socket-a" {
                if let obj = LiveGoatCoreClientProjections.parseJSONObject(entry.text), obj["type"] as? String == topic,
                   let id = obj["subId"] as? String { return id }
            }
            try await Task.sleep(for: .milliseconds(5))
        }
        XCTFail("Missing subscription for \(topic)")
        throw HostMemoryLocalError.loadFailed
    }

    private func respond(_ bridge: FakeNativeClientBridge, sub: String, type: String, key: String, value: Any, id: String = "a") {
        bridge.emitInboundFrame(environmentID: id, socketID: "socket-" + id, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": type, "subId": sub, key: value,
        ]))
    }

    private var status: [String: Any] {
        ["enabled": true, "syncEnabled": true, "deviceId": "device", "fileCount": 1, "conflictCount": 0,
         "tombstoneCount": 0, "updatedAt": "now", "sync": ["peers": []],
         "budget": ["filesBytes": 4, "filesHardBytes": 100, "historyBytes": 0, "indexBytes": 1,
                    "syncJournalBytes": 0, "syncJournalHardBytes": 100, "inboxBytes": 0]]
    }

    private func installResponses(_ bridge: FakeNativeClientBridge) {
        bridge.rpcResponder = { method, _ in
            let json: String
            switch method {
            case "list_bots": json = #"{"bots":[]}"#
            case "memory_list_files":
                json = #"{"memoryFiles":[{"path":"a.md","kind":"l1","title":"Notes","revision":"r1","bytes":4,"synced":true,"updatedAt":"now","hasConflict":false,"virtualMerged":false}]}"#
            case "memory_read_file":
                json = #"{"memoryFile":{"path":"a.md","kind":"l1","content":"text","revision":"r1","bytes":4,"synced":true,"updatedAt":"now","conflicts":[],"virtualMerged":false,"history":[]}}"#
            case "memory_list_history_runs": json = #"{"memoryHistoryRuns":[]}"#
            case "memory_effective_prompt":
                json = #"{"memoryEffectivePrompt":{"excludeSharedMemory":false,"l1Hash":"hash","slots":[],"rendered":"text"}}"#
            case "memory_external_sources": json = #"{"memoryExternalSources":{"sources":[],"supported":true}}"#
            case "memory_search": json = #"{"memorySearch":{"query":"find","hits":[],"incomplete":false,"incompleteReasons":[],"scannedFiles":1}}"#
            case "memory_remove_file": json = #"{"memoryRemove":{"path":"a.md","runId":"run","removed":true}}"#
            case "memory_write_file": json = #"{"memoryEdit":{"path":"a.md","revision":"r2","bytes":4,"created":true}}"#
            case "memory_forget":
                json = #"{"memoryForget":{"tombstoneId":"t","removedFiles":["a.md"],"updatedFiles":[],"scrubbedHistoryEntries":1,"purgedOps":0,"removedConflicts":0,"noop":false}}"#
            case "reset_bot_memory":
                json = #"{"botMemoryReset":{"botId":"b","removedFiles":[],"removedCount":0,"scrubbedHistoryEntries":0,"sessionsInvalidated":1}}"#
            case "update_settings": json = "{}"
            default: return (false, nil, "Unexpected RPC")
            }
            return (true, json, nil)
        }
    }

    func testStartupRegistrationCutoverAndRevocation() async throws {
        let bridge = FakeNativeClientBridge()
        installResponses(bridge)
        let cache = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: cache) }
        let bootstrap = GoatAppBootstrap(
            identity: .dev, protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpBgTaskRunner(), keychainBackend: InMemoryKeychainForRealHub(),
            localCatalogMetadataProvider: EmptyMemoryCatalog(), cacheDirectoryOverride: cache, bridgeFactory: { _, _, _ in bridge }
        )
        let workspace = WorkspaceViewModel(client: bootstrap.coreClient, identity: .dev, cutoverGate: bootstrap.cutoverGate)
        let registry = workspace.navigator.registry
        GoatAppDestinations.register(into: registry, workspace: workspace)
        let route = try XCTUnwrap(GoatRoute(settings: .init(.settingsMemory, params: ["environmentId": "a"])))
        XCTAssertFalse(workspace.client.canLoadMemory)
        XCTAssertFalse(registry.canDraw(route))
        XCTAssertNil(bootstrap.existingLiveClientIfInitialized())
        XCTAssertFalse(FileManager.default.fileExists(atPath: cache.path))

        await workspace.refresh()
        let live = try XCTUnwrap(bootstrap.resolvedLiveClientIfReady() as? LiveGoatCoreClient)
        live.lock.withLock {
            live.pairedMachines["a"] = .init(environmentID: "a", nodeID: "a", displayName: "A", remoteNoisePubB64: "",
                                             relays: [], direct: [], hostAddress: "localhost", routeKindRaw: "direct")
            live.machineOrder = ["a"]
        }
        hello(bridge, live, caps: [])
        await workspace.refresh()
        XCTAssertFalse(registry.canDraw(route))
        hello(bridge, live)
        XCTAssertTrue(workspace.client.canLoadMemory)
        XCTAssertTrue(registry.canDraw(route))
        let reachable = try await workspace.client.loadMemoryReachability()
        XCTAssertEqual(reachable["a"], true)
        let library = GoatLibraryClientResolver.resolve(workspace.client)
        let caps = try await library.loadPhoneCapabilities(machineID: "a")
        XCTAssertTrue(caps?.contains("host_memory") == true)
        let doc = try await library.readHostMemoryFile(machineID: "a", path: "a.md")
        XCTAssertEqual(doc.content, "text")
        hello(bridge, live, scopes: [])
        XCTAssertFalse(registry.canDraw(route))
        var missing: [GoatRouteName] = []
        workspace.navigator.onUnregisteredRoute = { missing.append($0.name) }
        workspace.navigator.linkSchemes = ["goat2"]
        let url = try XCTUnwrap(URL(string: "goat2://settings/memory?environmentId=a"))
        XCTAssertNotNil(GoatDeepLink.parse(url))
        XCTAssertFalse(workspace.navigator.open(url: url))
        XCTAssertTrue(workspace.navigator.path.isEmpty)
        XCTAssertTrue(missing.isEmpty)
        registry.unregister(.settingsMemory)
        XCTAssertFalse(workspace.navigator.open(url: url))
        XCTAssertEqual(missing, [.settingsMemory])
        let denied = try await library.loadHostMemorySnapshot(machineID: "a")
        XCTAssertEqual(denied, .unavailable)
    }

    func testReadOnlyRouteAndLibraryUseMatchingSubscriptionAndHost() async throws {
        let bridge = FakeNativeClientBridge()
        installResponses(bridge)
        let live = makeLive(bridge)
        hello(bridge, live, scopes: ["memory:read", "orchestration:read"])
        hello(bridge, live, id: "b")
        live.lock.withLock { live.activeMachineID = "b" }
        let library = GoatLibraryClientResolver.resolve(live)
        async let listing = library.loadHostMemorySnapshot(machineID: "a")
        let sub = try await subID(bridge, "subscribe_memory")
        respond(bridge, sub: sub, type: "memory_status", key: "status", value: ["fileCount": 99], id: "b")
        respond(bridge, sub: sub, type: "memory_status", key: "status", value: status)
        let snapshot = try await listing
        XCTAssertEqual(snapshot.status?.fileCount, 1)
        XCTAssertEqual(snapshot.files.first?.title, "Notes")
        XCTAssertTrue(bridge.rawFramesSent.contains { $0.text.contains("unsubscribe") && $0.text.contains(sub) })

        let model = SettingsMemoryRouteViewModel(params: ["environmentId": "a"], machines: [.init(id: "a", label: "A", status: .online)],
                                                client: live, undoQueue: SettingsMemoryUndoQueue(store: InMemorySettingsMemoryUndoStore()))
        defer { model.stop() }
        let load = Task { await model.load() }
        let deadline = ContinuousClock.now + .seconds(3)
        var next = sub
        while next == sub && ContinuousClock.now < deadline {
            await Task.yield()
            next = try await subID(bridge, "subscribe_memory")
        }
        XCTAssertNotEqual(next, sub)
        respond(bridge, sub: next, type: "memory_status", key: "status", value: status)
        await load.value
        XCTAssertEqual(model.state, .connected)
        XCTAssertEqual(model.v2.snapshot?.files.first?.path, "a.md")
        let actions = model.buildActions()
        XCTAssertNil(actions.onRemoveFile)
        XCTAssertNil(actions.onPermanentForgetFile)
        XCTAssertNil(actions.onResetBotMemory)
        XCTAssertNotNil(actions.onLoadFileHistory)
        _ = try await actions.onLoadFileHistory?("a.md")
        _ = try await actions.onSearch?("find")
        let calls = bridge.recordedRPCs
        XCTAssertTrue(calls.allSatisfy { $0.socketID == "socket-a" && $0.environmentID == "a" })
        XCTAssertTrue(calls.contains { $0.method == "memory_read_file" && $0.paramsJSON.contains(#""includeHistory":true"#) })
        XCTAssertTrue(calls.contains { $0.method == "memory_search" })
        XCTAssertTrue(calls.contains { $0.method == "memory_list_history_runs" && $0.paramsJSON.contains(#""limit":100"#) })
    }
}

extension LiveMemoryTests {
    func testActionsKeepRevisionsAndDenyMissingGrantsBeforeSending() async throws {
        let bridge = FakeNativeClientBridge()
        installResponses(bridge)
        let live = makeLive(bridge)
        hello(bridge, live)
        let client: any GoatCoreClientProtocol = live
        let removed = try await client.removeMemoryFile(environmentID: "a", path: "a.md", baseRevision: "r1")
        XCTAssertTrue(removed.removed)
        let edit = try await client.writeMemoryFile(environmentID: "a", path: "a.md", content: "text", baseRevision: "")
        XCTAssertEqual(edit.revision, "r2")
        let forget = try await client.forgetMemoryFile(environmentID: "a", path: "a.md")
        XCTAssertEqual(forget.tombstoneId, "t")
        let bot = try await client.resetBotMemory(environmentID: "a", botID: "b")
        XCTAssertEqual(bot.sessionsInvalidated, 1)
        try await client.updateMemorySettings(environmentID: "a", patch: .init(memoryEnabled: false))
        let calls = bridge.recordedRPCs
        guard calls.count == 5 else { return XCTFail("Expected five Memory commands") }
        XCTAssertTrue(calls[0].paramsJSON.contains(#""baseRevision":"r1""#))
        XCTAssertTrue(calls[1].paramsJSON.contains(#""baseRevision":"""#))
        XCTAssertEqual(calls.last?.paramsJSON, #"{"memoryEnabled":false}"#)
        XCTAssertEqual(Set(calls.compactMap(\.clientRequestID)).count, 5)
        hello(bridge, live, caps: ["host_memory"], scopes: ["memory:read", "settings:write"])
        do {
            _ = try await client.forgetMemoryFile(environmentID: "a", path: "a.md")
            XCTFail("Missing memory:write")
        } catch is GoatCoreError {}
        do {
            try await client.updateMemorySettings(environmentID: "a", patch: .init(memoryEnabled: false))
            XCTFail("Missing host_memory_settings")
        } catch is GoatCoreError {}
        hello(bridge, live, scopes: [])
        do {
            _ = try await client.readMemoryFile(environmentID: "a", path: "a.md", includeHistory: true)
            XCTFail("Missing memory:read")
        } catch is GoatCoreError {}
        XCTAssertEqual(bridge.recordedRPCs, calls)
    }

    func testCurrentSocketAndPayloadRequired() async throws {
        let bridge = FakeNativeClientBridge()
        let client = makeLive(bridge)
        hello(bridge, client)
        bridge.rpcResponder = { _, _ in (true, #"{"memoryFiles":{}}"#, nil) }
        do {
            _ = try await client.listMemoryFiles(environmentID: "a", includeConflicts: true)
            XCTFail("Malformed payload passed")
        } catch is DecodingError {}
        installResponses(bridge)
        do {
            _ = try await client.readHostMemoryFile(machineID: "a", path: "b.md")
            XCTFail("Accepted another path")
        } catch HostMemoryLocalError.readFailed {}
        bridge.rpcResponder = { [weak client] _, _ in
            client?.lock.withLock { client?.socketIDByEnv["a"] = "replacement" }
            return (true, #"{"memoryFiles":[]}"#, nil)
        }
        do {
            _ = try await client.listMemoryFiles(environmentID: "a", includeConflicts: true)
            XCTFail("Stale attachment")
        } catch GoatCoreError.environmentOffline {}
        let caps = try await client.loadPhoneCapabilities(machineID: "a")
        XCTAssertNil(caps)
    }

    func testFeedUpdatesDenialProviderReadinessAndDisconnect() async throws {
        let bridge = FakeNativeClientBridge()
        let client = makeLive(bridge)
        hello(bridge, client, scopes: ["memory:read", "orchestration:read"])
        let feed = try await client.subscribeMemorySettings(environmentID: "a")
        let sub = try await subID(bridge, "subscribe_settings")
        var iterator = feed.makeAsyncIterator()
        respond(bridge, sub: sub, type: "settings", key: "settings", value: ["memoryEnabled": false])
        let first = try await iterator.next()
        XCTAssertEqual(first?.settings.memoryEnabled, false)
        XCTAssertEqual(first?.state, "no_permission")
        respond(bridge, sub: sub, type: "settings", key: "settings", value: ["memoryEpisodicRetention": "30d"])
        let second = try await iterator.next()
        XCTAssertEqual(second?.settings.episodicRetention, "30d")
        async let providers = client.loadMemoryDreamProviders(environmentID: "a")
        let providersID = try await subID(bridge, "subscribe_providers")
        let rows: [[String: Any]] = [false, true].map { expired in
            ["instanceId": expired ? "old" : "new", "driver": "codex", "enabled": true,
             "probe": ["installed": true, "status": "ready", "auth": ["status": "authenticated", "expired": expired]]]
        }
        respond(bridge, sub: providersID, type: "providers", key: "providers", value: rows)
        let result = try await providers
        XCTAssertEqual(result.map(\.canAuthorize), [true, false])
        bridge.triggerWake(with: .init(changes: [
            .socketStateChanged(environmentID: "a", socketID: "socket-a", state: "closed", detail: nil)
        ], hasMore: false))
        await client.waitForDrainIdle()
        do {
            _ = try await iterator.next()
            XCTFail("Disconnected stream did not fail")
        } catch GoatCoreError.environmentOffline {}
    }
}

extension LiveMemoryTests {
    func testLateHelloAndDisconnectRefreshEligibility() async throws {
        let bridge = FakeNativeClientBridge()
        let client = makeLive(bridge)
        let id = UUID().uuidString
        client.lock.withLock {
            client.connectionStatusByEnv[id] = .online
            client.socketIDByEnv[id] = "socket-" + id
        }
        let before = try await client.loadPhoneCapabilities(machineID: id)
        XCTAssertNil(before)
        let connected = expectation(description: "Hello refresh")
        let token = NotificationCenter.default.addObserver(forName: .goatLiveMemoryAccessDidChange, object: nil, queue: nil) { event in
            if event.object as? String == id { connected.fulfill() }
        }
        hello(bridge, client, id: id)
        await fulfillment(of: [connected], timeout: 3)
        NotificationCenter.default.removeObserver(token)
        let after = try await client.loadPhoneCapabilities(machineID: id)
        XCTAssertTrue(after?.contains("host_memory") == true)
        let closed = expectation(description: "Disconnect refresh")
        let disconnect = NotificationCenter.default.addObserver(forName: .goatLiveMemoryAccessDidChange, object: nil, queue: nil) { event in
            if event.object as? String == id { closed.fulfill() }
        }
        defer { NotificationCenter.default.removeObserver(disconnect) }
        bridge.triggerWake(with: .init(changes: [
            .socketStateChanged(environmentID: id, socketID: "socket-" + id, state: "closed", detail: nil)
        ], hasMore: false))
        await fulfillment(of: [closed], timeout: 3)
        let offline = try await client.loadPhoneCapabilities(machineID: id)
        XCTAssertNil(offline)
    }
}

extension LiveMemoryTests {
    func testLibraryCutoverAndProjectGrant() async throws {
        let bridge = FakeNativeClientBridge()
        let client = makeLive(bridge)
        hello(bridge, client)
        respond(bridge, sub: "projects", type: "projects", key: "projects",
                value: [["id": "p", "title": "Sample", "workspaceRoot": "/project"]])
        let projects = await client.loadLibraryProjects(machineID: "a")
        XCTAssertEqual(projects.map(\.id), ["p"])
        let data = ProtectedDataGate(provider: FakeProtectedDataProvider(available: false))
        let reader = LegacyExpoSecureStoreReader(accessGroup: GoatAppIdentity.dev.keychainAccessGroup,
                                                  backend: InMemoryKeychainForRealHub(), protectedDataGate: data)
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: data,
                                                                               localCatalogMetadataProvider: EmptyMemoryCatalog()))
        let locked = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)
        let library = GoatLibraryClientResolver.resolve(locked)
        let blocked = await library.loadLibraryProjects(machineID: "a")
        XCTAssertTrue(blocked.isEmpty)
        do {
            _ = try await library.readHostMemoryFile(machineID: "a", path: "a.md")
            XCTFail("Read before cutover")
        } catch GoatCoreError.rpcFailure(let message) {
            XCTAssertTrue(message.contains("Unlock your iPhone"))
        }
        XCTAssertTrue(bridge.recordedRPCs.isEmpty)
        hello(bridge, client, scopes: ["memory:read"])
        let after = await client.loadLibraryProjects(machineID: "a")
        XCTAssertTrue(after.isEmpty)
    }

    func testHostRejectsSettingsSubscriptionAndNoWriteWithoutSettingsGrant() async throws {
        let bridge = FakeNativeClientBridge()
        let client = makeLive(bridge)
        hello(bridge, client, scopes: ["memory:read", "memory:write", "orchestration:read"])
        let feed = try await client.subscribeMemorySettings(environmentID: "a")
        let sub = try await subID(bridge, "subscribe_settings")
        respond(bridge, sub: sub, type: "error", key: "message", value: "denied")
        var iterator = feed.makeAsyncIterator()
        do {
            _ = try await iterator.next()
            XCTFail("Host denial ignored")
        } catch GoatCoreError.rpcFailure(let message) {
            XCTAssertEqual(message, "denied")
        }
        do {
            try await client.updateMemorySettings(environmentID: "a", patch: .init(memoryDreamEnabled: false))
            XCTFail("Missing settings:write")
        } catch is GoatCoreError {}
        XCTAssertTrue(bridge.recordedRPCs.isEmpty)
    }
}

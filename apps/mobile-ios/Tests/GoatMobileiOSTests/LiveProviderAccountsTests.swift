import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Live provider accounts")
struct LiveProviderAccountsTests: Sendable {
    fileprivate let snapshot = """
    {"type":"providers","subId":"p","providers":[{"instanceId":"work","driver":"codex","displayName":"Work","accountName":"bob@example.org",
      "enabled":true,"setup":{"canAuthenticate":true},"probe":{"installed":true,"status":"ready",
      "catalogFreshness":"live","auth":{"status":"authenticated","email":"user@example.org","canLogout":true}},
      "usage":{"providerInstanceId":"work","accountLabel":"user@example.org","status":"ready","windows":[{"id":"weekly","label":"Weekly","usedPercent":12}]},
      "authFlow":{"instanceId":"work","phase":"waiting","flowId":"f",
      "interaction":{"type":"credentials","id":"i","fields":[{"name":"key","label":"Key","secret":true}]}}}]}
    """

    /// Provider sign-in from a phone needs the `provider_auth` hello capability. No current host sends it, so `true` models a future one.
    fileprivate func connected(manage: Bool = true, hostAllowsAuth: Bool = true) -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.group")
        store.savePairedMachines(["other", "mac"].map { id in
            PersistedPairedMachineRecord(environmentID: id, nodeID: "node-\(id)", displayName: id,
                remoteNoisePubB64: "bm9pc2VwdWI", relays: [], direct: [], hostAddress: "localhost", routeKindRaw: "tailscale")
        })
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock {
            client.socketIDByEnv = ["mac": "s", "other": "t"]
            client.connectionStatusByEnv = ["mac": .online, "other": .online]
        }
        let scopes = manage ? #"["orchestration:read","providers:manage"]"# : #"["orchestration:read"]"#
        let capabilities = hostAllowsAuth ? #"["provider_auth"]"# : "[]"
        bridge.emitInboundFrame(environmentID: "mac", socketID: "s",
            rawJSON: #"{"type":"phone_hello","hello":{"capabilities":\#(capabilities)},"scopes":\#(scopes)}"#)
        return (client, bridge)
    }

    // Explicit projection boundary for protocol tests. The transport integration is checked separately.
    private func publish(_ raw: String, to client: LiveGoatCoreClient) {
        client.frames.receiveProviderAccounts(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:],
            environmentID: "mac", socketID: "s", label: "Mac")
        client.notifyWorkspaceChanged()
    }

    @Test func readsAndStreamsOnlyTheRequestedMachine() async throws {
        let (live, _) = connected()
        let client: any GoatCoreClientProtocol = live
        #expect(!client.canLoadProviderAccounts)
        publish(snapshot, to: live)
        #expect(client.canLoadProviderAccounts)
        let value = try await client.loadProviderAccounts(environmentID: "mac")
        #expect(value.id == "mac")
        // A live catalog does not establish server-version compatibility for machine sign-in.
        #expect(value.isOutdated == nil)
        #expect(value.canManageProviders)
        #expect(value.providers.first?.email == "user@example.org")
        #expect(value.providers.first?.accountName == "bob@example.org")
        #expect(value.providers.first?.status == "ready")
        #expect(value.providers.first?.freshness == "live")
        #expect(value.providers.first?.authSourceInstanceID == nil)
        let usage = live.frames.providerAccountsStore.usageLimits(for: "mac", machineLabel: "Mac")
        #expect(usage.first?.name == "Work", "a typed displayName wins over accountName")
        var accounts = try await client.subscribeProviderAccounts(environmentID: "mac").makeAsyncIterator()
        #expect(try await accounts.next() == value)
        var auth = try await client.subscribeProviderAuth(environmentID: "mac", instanceID: "work").makeAsyncIterator()
        #expect(try await auth.next()?.interaction?.id == "i")
        publish(snapshot
            .replacingOccurrences(of: "Work", with: "New").replacingOccurrences(of: "waiting", with: "verifying"), to: live)
        #expect(try await accounts.next()?.providers.first?.displayName == "New")
        #expect(try await auth.next()?.phase == "verifying")
    }

    /// Without the capability the host's phone policy refuses every sign-in frame, so the phone reads and refreshes only.
    @Test func hostWithoutProviderAuthCapabilityRefusesSignInWithoutSending() async throws {
        let (live, bridge) = connected(hostAllowsAuth: false)
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        publish(snapshot, to: live)
        let value = try await live.loadProviderAccounts(environmentID: "mac")
        #expect(!value.canManageProviders)
        #expect(value.canRefreshProviders)
        let desktopOnly = GoatCoreError.rpcFailure(message: "Provider sign-in and log-out can only be changed from GOAT on desktop.")
        await #expect(throws: desktopOnly) { try await live.startProviderAuth(environmentID: "mac", instanceID: "work", methodID: nil) }
        await #expect(throws: desktopOnly) {
            try await live.respondProviderAuth(environmentID: "mac", instanceID: "work", flowID: "f",
                interactionID: "i", response: .credentials(["key": "fixture"]))
        }
        await #expect(throws: desktopOnly) { try await live.cancelProviderAuth(environmentID: "mac", instanceID: "work", flowID: "f") }
        await #expect(throws: desktopOnly) { try await live.logoutProviderAuth(environmentID: "mac", instanceID: "work") }
        #expect(bridge.recordedRPCs.isEmpty)
    }

    @Test func unsupportedAndLockedAreClosed() async throws {
        let (live, bridge) = connected()
        #expect(!live.canLoadProviderAccounts)
        publish(snapshot, to: live)
        let data = ProtectedDataGate(provider: FakeProtectedDataProvider(available: false))
        let reader = LegacyExpoSecureStoreReader(accessGroup: "test", backend: InMemoryKeychainBackend(), protectedDataGate: data)
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: data))
        let client = CutoverGatedGoatCoreClient(underlying: live, cutoverGate: gate)
        #expect(!client.canLoadProviderAccounts)
        await #expect(throws: GoatCoreError.self) { try await client.logoutProviderAuth(environmentID: "mac", instanceID: "work") }
        #expect(bridge.recordedRPCs.isEmpty)
    }

    @Test func staleDisabledAndDisconnectedRefuseWithoutSending() async throws {
        let (live, bridge) = connected()
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        publish(snapshot, to: live)
        _ = try await live.loadProviderAccounts(environmentID: "mac")
        for raw in [snapshot.replacingOccurrences(of: "ready", with: "disabled"),
                    snapshot.replacingOccurrences(of: "live", with: "cached")] {
            publish(raw, to: live)
            await #expect(throws: GoatCoreError.self) { try await live.logoutProviderAuth(environmentID: "mac", instanceID: "work") }
        }
        publish(snapshot, to: live)
        live.lock.withLock { live.connectionStatusByEnv["mac"] = .offline }
        #expect(!live.canLoadProviderAccounts)
        await #expect(throws: GoatCoreError.self) { try await live.loadProviderAccounts(environmentID: "mac") }
        await #expect(throws: GoatCoreError.self) { try await live.logoutProviderAuth(environmentID: "mac", instanceID: "work") }
        #expect(bridge.recordedRPCs.isEmpty)
    }

    @Test func lateResponseFromPreviousSocketCannotSucceed() async throws {
        let (live, bridge) = connected()
        publish(snapshot, to: live)
        bridge.rpcResponder = { [weak live] _, _ in
            live?.lock.withLock { live?.socketIDByEnv["mac"] = "replacement" }
            return (true, #"{"authState":{"instanceId":"work","phase":"succeeded","flowId":null}}"#, nil)
        }
        await #expect(throws: GoatCoreError.self) {
            try await live.respondProviderAuth(environmentID: "mac", instanceID: "work", flowID: "f",
                interactionID: "i", response: .credentials(["key": "fixture"]))
        }
        #expect(bridge.recordedRPCs.map(\.method) == ["provider_auth_respond"])
        #expect(bridge.recordedRPCs.first?.socketID == "s")
        #expect(!live.canLoadProviderAccounts)
    }

    @Test func readScopeAndSiblingSignInNeverAuthorizeWrites() async throws {
        for manage in [true, false] {
            let (live, bridge) = connected(manage: manage)
            bridge.rpcResponder = { _, _ in (true, "{}", nil) }
            let sibling = snapshot.replacingOccurrences(of: #""driver":"codex""#, with: #""driver":"codex","authSourceInstanceId":"sibling""#)
            publish(manage ? sibling : snapshot, to: live)
            let value = try await live.loadProviderAccounts(environmentID: "mac")
            #expect(value.canManageProviders == manage)
            #expect(value.providers.first?.authSourceInstanceID == (manage ? "sibling" : nil))
            #expect(!value.canRemoveAuthMethod && !value.canMutateProviderInstance)
            await #expect(throws: GoatCoreError.self) { try await live.startProviderAuth(environmentID: "mac", instanceID: "work", methodID: nil) }
            await #expect(throws: GoatCoreError.self) { try await live.logoutProviderAuth(environmentID: "other", instanceID: "work") }
            #expect(bridge.recordedRPCs.isEmpty)
        }
    }

    @Test func authCommandsAreScopedAndRefuseWrongFlowOrInstance() async throws {
        let (live, bridge) = connected()
        publish(snapshot, to: live)
        bridge.rpcResponder = { method, _ in
            if method == "provider_auth_logout" {
                return (true, #"{"authState":{"instanceId":"other","phase":"idle"}}"#, nil)
            }
            return (true, #"{"authState":{"instanceId":"work","flowId":"f","phase":"verifying"}}"#, nil)
        }
        await #expect(throws: GoatCoreError.self) {
            try await live.respondProviderAuth(environmentID: "mac", instanceID: "work", flowID: "old",
                interactionID: "i", response: .credentials(["key": "fixture"]))
        }
        let state = try await live.respondProviderAuth(environmentID: "mac", instanceID: "work", flowID: "f",
            interactionID: "i", response: .credentials(["key": "fixture"]))
        #expect(state.phase == "verifying")
        // Signed-out providers report status "error" and Claude reports "curated_fallback"; both must allow sign-in.
        let signedOut = snapshot
            .replacingOccurrences(of: #""status":"ready""#, with: #""status":"error""#)
            .replacingOccurrences(of: #""catalogFreshness":"live""#, with: #""catalogFreshness":"curated_fallback""#)
            .replacingOccurrences(of: #""status":"authenticated""#, with: #""status":"unauthenticated""#)
        publish(signedOut, to: live)
        let signedOutEnv = try await live.loadProviderAccounts(environmentID: "mac")
        #expect(signedOutEnv.providers.first?.canAuthenticate == true)
        #expect(signedOutEnv.providers.first?.status == "error")
        #expect(signedOutEnv.providers.first?.freshness == "curated_fallback")
        bridge.rpcResponder = { [weak live] _, _ in
            if let live {
                publish(signedOut.replacingOccurrences(of: #""phase":"waiting""#, with: #""phase":"verifying""#), to: live)
            }
            return (true, #"{"authState":{"instanceId":"work","flowId":"f","phase":"starting"}}"#, nil)
        }
        let started = try await live.startProviderAuth(environmentID: "mac", instanceID: "work", methodID: nil)
        #expect(started.phase == "starting")
        publish(snapshot, to: live)
        bridge.rpcResponder = { _, _ in (true, #"{"authState":{"instanceId":"other","phase":"idle"}}"#, nil) }
        await #expect(throws: GoatCoreError.self) { try await live.logoutProviderAuth(environmentID: "mac", instanceID: "work") }
        #expect(bridge.recordedRPCs.map(\.method) == ["provider_auth_respond", "provider_auth_start", "provider_auth_logout"])
        #expect(bridge.recordedRPCs.allSatisfy { $0.environmentID == "mac" && $0.socketID == "s" && $0.clientRequestID != nil })
        let params = try #require(LiveGoatCoreClientProjections.parseJSONObject(bridge.recordedRPCs.first?.paramsJSON))
        #expect(params["instanceId"] as? String == "work")
        #expect(params["flowId"] as? String == "f")
        #expect(params["interactionId"] as? String == "i")
        #expect(params["machine"] == nil)
        #expect((params["response"] as? [String: Any])?["type"] as? String == "credentials")
    }

    @Test func refreshRequiresANewDirectSnapshot() async throws {
        let (live, bridge) = connected(manage: false)
        publish(snapshot, to: live)
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        await #expect(throws: GoatCoreError.self) {
            try await live.refreshProviderStatus(environmentID: "mac", instanceID: "work", fresh: true, refreshModels: true)
        }
        bridge.rpcResponder = { [weak live] _, _ in
            if let live { publish(snapshot.replacingOccurrences(of: "Work", with: "Refreshed"), to: live) }
            return (true, "{}", nil)
        }
        let value = try await live.refreshProviderStatus(environmentID: "mac", instanceID: "work", fresh: true, refreshModels: true)
        #expect(value.providers.first?.displayName == "Refreshed")
        #expect(bridge.recordedRPCs.map(\.method) == ["refresh_providers", "refresh_providers"])
    }
    @Test func deferredClientDoesNotStartDuringCapabilityDiscovery() async throws {
        let cache = FileManager.default.temporaryDirectory.appendingPathComponent("goat-accounts-\(UUID())")
        defer { try? FileManager.default.removeItem(at: cache) }
        let bridge = FakeNativeClientBridge()
        let bootstrap = GoatAppBootstrap(identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpBgTaskRunner(), keychainBackend: InMemoryKeychainForRealHub(),
            cacheDirectoryOverride: cache, bridgeFactory: { _, _, _ in bridge })
        let client = bootstrap.coreClient
        #expect(!client.canLoadProviderAccounts)
        #expect(bootstrap.existingLiveClientIfInitialized() == nil)
        _ = await bootstrap.awaitCutoverMigration()
        #expect(!client.canLoadProviderAccounts)
        #expect(bootstrap.existingLiveClientIfInitialized() == nil)
        let live = try #require(bootstrap.resolveLiveClientPostCutover() as? LiveGoatCoreClient)
        live.lock.withLock {
            live.pairedMachines["mac"] = PersistedPairedMachineRecord(environmentID: "mac", nodeID: "node-mac",
                displayName: "Mac", remoteNoisePubB64: "bm9pc2VwdWI", relays: [], direct: [],
                hostAddress: "localhost", routeKindRaw: "tailscale")
            live.socketIDByEnv["mac"] = "s"
            live.connectionStatusByEnv["mac"] = .online
        }
        bridge.emitInboundFrame(environmentID: "mac", socketID: "s",
            rawJSON: #"{"type":"phone_hello","hello":{"capabilities":["provider_auth"]},"scopes":["orchestration:read","providers:manage"]}"#)
        publish(snapshot, to: live)
        #expect(client.canLoadProviderAccounts)
        let value = try await client.loadProviderAccounts(environmentID: "mac")
        #expect(value.providers.first?.instanceID == "work")
        bridge.rpcResponder = { _, _ in (true, #"{"authState":{"instanceId":"work","phase":"cancelled"}}"#, nil) }
        let result = try await client.cancelProviderAuth(environmentID: "mac", instanceID: "work", flowID: "f")
        #expect(result.phase == "cancelled")
        #expect(bridge.recordedRPCs.map(\.method) == ["provider_auth_cancel"])
    }

    @Test func laterFlowAndMalformedFramesFailClosed() async throws {
        let (live, bridge) = connected()
        publish(snapshot, to: live)
        bridge.rpcResponder = { [weak live] _, _ in
            if let live { publish(snapshot.replacingOccurrences(of: #""flowId":"f""#, with: #""flowId":"new""#), to: live) }
            return (true, #"{"authState":{"instanceId":"work","phase":"succeeded","flowId":null}}"#, nil)
        }
        await #expect(throws: GoatCoreError.self) {
            try await live.cancelProviderAuth(environmentID: "mac", instanceID: "work", flowID: "f")
        }
        #expect(bridge.recordedRPCs.count == 1)
        publish(#"{"type":"providers","providers":[],"machine":{"nodeId":"other","name":"Other"}}"#, to: live)
        var auth = try await live.subscribeProviderAuth(environmentID: "mac", instanceID: "work").makeAsyncIterator()
        #expect(try await auth.next()?.flowID == "new")
        publish(#"{"type":"providers","providers":[{}]}"#, to: live)
        #expect(!live.canLoadProviderAccounts)
    }

}

@Suite("Provider account frame integration")
struct ProviderAccountFrameIntegrationTests {
    @Test func clearingOneEnvironmentRequiresAFreshProviderFrameEvenWithReusedSocketID() async throws {
        let tests = LiveProviderAccountsTests()
        let (live, bridge) = tests.connected()
        let hello = #"{"type":"phone_hello","scopes":["orchestration:read","providers:manage"]}"#
        bridge.emitInboundFrame(environmentID: "other", socketID: "t", rawJSON: hello)
        bridge.emitInboundFrame(environmentID: "other", socketID: "t", rawJSON: tests.snapshot)
        bridge.emitInboundFrame(environmentID: "mac", socketID: "s", rawJSON: tests.snapshot)
        #expect(try await live.loadProviderAccounts(environmentID: "mac").id == "mac")
        live.frames.clearEnvironment("mac")
        bridge.emitInboundFrame(environmentID: "mac", socketID: "s", rawJSON: hello)
        await #expect(throws: GoatCoreError.self) {
            try await live.loadProviderAccounts(environmentID: "mac")
        }
        #expect(try await live.loadProviderAccounts(environmentID: "other").id == "other")
        bridge.emitInboundFrame(environmentID: "mac", socketID: "s", rawJSON: tests.snapshot)
        #expect(try await live.loadProviderAccounts(environmentID: "mac").id == "mac")
    }

    @Test func subscribedProviderFrameReachesLiveClient() async throws {
        let tests = LiveProviderAccountsTests()
        let (live, bridge) = tests.connected()
        bridge.emitInboundFrame(environmentID: "mac", socketID: "s", rawJSON: tests.snapshot)
        #expect(live.canLoadProviderAccounts)
        let value = try await live.loadProviderAccounts(environmentID: "mac")
        #expect(value.label == "mac")
        #expect(value.providers.first?.status == "ready")
        #expect(value.providers.first?.freshness == "live")
        #expect(value.providers.first?.authSourceInstanceID == nil)
    }
}

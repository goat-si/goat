import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Red-first live-wire regression tests for Build 13 P0-1 through P0-5.
final class Build13RealPoolBotsP0FixesTests: XCTestCase {
    // MARK: - Helpers

    private final class P0BridgeProxy: NativeClientBridgeProtocol, @unchecked Sendable {
        let base = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _timeouts: [(method: String, paramsJSON: String, timeoutMs: UInt64?)] = []
        private var _subscribeInterceptor: (@Sendable (_ socketID: String, _ envID: String, _ topic: String, _ paramsJSON: String?) throws -> Void)?

        var recordedTimeouts: [(method: String, paramsJSON: String, timeoutMs: UInt64?)] {
            lock.withLock { _timeouts }
        }
        var subscribeInterceptor: (@Sendable (_ socketID: String, _ envID: String, _ topic: String, _ paramsJSON: String?) throws -> Void)? {
            get { lock.withLock { _subscribeInterceptor } }
            set { lock.withLock { _subscribeInterceptor = newValue } }
        }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try base.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { base.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { base.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { base.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { base.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { base.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws { try base.openManagedSocket(environmentID: environmentID, request: request) }
        func closeManagedSocket(socketID: String, reason: String) { base.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws { try base.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(
            socketID: String,
            environmentID: String,
            method: String,
            paramsJSON: String,
            clientRequestID: String?,
            timeoutMs: UInt64?
        ) throws -> String {
            lock.withLock { _timeouts.append((method, paramsJSON, timeoutMs)) }
            return try base.sendRpcRequest(
                socketID: socketID,
                environmentID: environmentID,
                method: method,
                paramsJSON: paramsJSON,
                clientRequestID: clientRequestID,
                timeoutMs: timeoutMs
            )
        }
        func cancelRpcRequest(requestID: String) { base.cancelRpcRequest(requestID: requestID) }
        func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
            if let interceptor = lock.withLock({ _subscribeInterceptor }) {
                try interceptor(socketID, environmentID, topic, paramsJSON)
            }
            try base.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
        }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try base.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { try base.phoneIdentity(fromNoiseKeyB64: noiseKeyB64) }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try base.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try base.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { base.pairClose(handleID: handleID) }
        func shellSummary() -> NativeShellSummaryRecord? { base.shellSummary() }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] { try base.queryShellCards(environmentID: environmentID, limit: limit) }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { try base.listActivityItems(environmentID: environmentID) }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { base.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID) }
        func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
            try base.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { try base.listOutbox(environmentID: environmentID, scopeID: scopeID) }
        func ackOutboxDelivered(clientRequestID: String) throws { try base.ackOutboxDelivered(clientRequestID: clientRequestID) }
        func cancelOutbox(entryID: String) throws -> Bool { try base.cancelOutbox(entryID: entryID) }
        func retryOutbox(entryID: String) throws -> Bool { try base.retryOutbox(entryID: entryID) }
        func pauseWrites() -> NativeLifecycleReport { base.pauseWrites() }
        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { try base.quiesceAndClose(generation: generation, deadlineMs: deadlineMs) }
        func willEnterForeground() -> NativeLifecycleReport { base.willEnterForeground() }
        func didBecomeActive() -> NativeLifecycleReport { base.didBecomeActive() }
        func trimMemory() -> NativeTrimReport { base.trimMemory() }
        func compiledRelays() -> [String] { base.compiledRelays() }
        func setInboundFrameHandler(_ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ rawJSON: String) -> Void)?) { base.setInboundFrameHandler(handler) }
        func setSocketCloseDetailHandler(_ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ code: UInt16, _ reason: String, _ refusalReason: String?) -> Void)?) { base.setSocketCloseDetailHandler(handler) }
    }

    private final class AtomicIntBox: @unchecked Sendable {
        private let lock = NSLock()
        private var value: Int
        init(_ initial: Int = 0) { value = initial }
        @discardableResult
        func incrementAndGet() -> Int {
            lock.withLock {
                value += 1
                return value
            }
        }
        var current: Int { lock.withLock { value } }
    }

    @MainActor
    private static func awaitCondition(
        timeoutSeconds: TimeInterval = 3.0,
        _ condition: @MainActor () -> Bool
    ) async {
        let deadline = Date().addingTimeInterval(timeoutSeconds)
        while !condition(), Date() < deadline {
            // discipline-allow: test-fixed-sleep bounded condition poll for in-process async detached task completion (no fake child process)
            try? await Task.sleep(nanoseconds: 10_000_000)
        }
    }

    private static func awaitConditionNonIsolated(
        timeoutSeconds: TimeInterval = 3.0,
        _ condition: @Sendable () -> Bool
    ) async {
        let deadline = Date().addingTimeInterval(timeoutSeconds)
        while !condition(), Date() < deadline {
            // discipline-allow: test-fixed-sleep bounded condition poll for in-process async detached task completion (no fake child process)
            try? await Task.sleep(nanoseconds: 10_000_000)
        }
    }

    private static func buildSamplePenQrV2Base64URL(
        nodeByte: UInt8,
        pubByte: UInt8,
        relay: String = "wss://158-180-76-7.sslip.io",
        directIPv4: [UInt8] = [100, 64, 0, 10],
        directPort: UInt16 = 4242,
        includeDirect: Bool = true
    ) -> String {
        let expiresAt = UInt32(Date().timeIntervalSince1970) + 600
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
        if includeDirect {
            bytes.append(1)
            bytes.append(4)
            bytes.append(contentsOf: directIPv4)
            bytes.append(UInt8((directPort >> 8) & 0xFF))
            bytes.append(UInt8(directPort & 0xFF))
        } else {
            bytes.append(0)
        }
        return Data(bytes).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    private static func pairHost(
        client: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge,
        environmentID: String,
        label: String,
        seedByte: UInt8,
        direct: [String] = [],
        capabilities: [String] = []
    ) async throws -> (nodeID: String, noisePubB64: String, socketID: String) {
        let b64url = buildSamplePenQrV2Base64URL(
            nodeByte: seedByte,
            pubByte: seedByte &+ 1,
            includeDirect: !direct.isEmpty
        )
        bridge.pairHttpResponder = { method, path, _ in
            if method == "POST", path == "/api/pen/pair" {
                return PenPairingHttpResponse(status: 202, bodyText: #"{"status":"pending"}"#)
            }
            var bodyObj: [String: Any] = [
                "environmentId": environmentID,
                "label": label,
                "relays": ["wss://158-180-76-7.sslip.io"],
            ]
            if !direct.isEmpty {
                bodyObj["direct"] = direct
            }
            return PenPairingHttpResponse(status: 200, bodyText: LiveGoatCoreClientProjections.encodeJSON(bodyObj))
        }
        _ = try await client.pairMachine(input: .pairingURI("goat2://pair?pen=\(b64url)"))
        await client.waitForDrainIdle()
        let req = try XCTUnwrap(bridge.openedSockets.last(where: { $0.socketID.contains(environmentID) }))
        let helloObj: [String: Any] = [
            "type": "phone_hello",
            "environmentId": environmentID,
            "label": label,
            "trustLevel": "owner",
            "scopes": ["settings:write", "orchestration:operate"],
            "capabilities": capabilities,
        ]
        bridge.emitInboundFrame(
            environmentID: environmentID,
            socketID: req.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(helloObj)
        )
        await client.waitForDrainIdle()
        return (req.nodeID, req.remoteNoisePubB64, req.socketID)
    }

    // MARK: - P0-1: Unscoped seeded bot.id crashes live chat open with "GOAT Bot has no computer identity"

    @MainActor
    func testP0_1_SeededMainAndMemberBotOpenWithCanonicalScopedIDAndLoadLiveChat() async throws {
        let proxy = P0BridgeProxy()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: proxy, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        proxy.base.rpcResponder = { method, paramsJSON in
            if method == "read_page" {
                let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
                let tid = (obj?["threadId"] as? String) ?? ""
                let body = tid == "thr-rev" ? "Reviewer ready" : "Main GOAT ready"
                return (
                    true,
                    """
                    {"threadId":"\(tid)","hasMore":false,"lines":[
                      {"seq":1,"kind":"message","role":"assistant","itemId":"msg-1","text":"\(body)","createdAt":"2026-12-21T00:00:00Z"}
                    ]}
                    """,
                    nil
                )
            }
            return (false, nil, "local_ui_only")
        }

        let (_, _, sock) = try await Self.pairHost(
            client: client,
            bridge: proxy.base,
            environmentID: "env-hub",
            label: "Hub Mac",
            seedByte: 0x11
        )
        proxy.base.emitInboundFrame(
            environmentID: "env-hub",
            socketID: sock,
            rawJSON: #"{"type":"bot_changed","subId":"c","bot":{"botId":"goat","role":"main","name":"GOAT Bot","sessionThreadId":"thr-main"}}"#
        )
        proxy.base.emitInboundFrame(
            environmentID: "env-hub",
            socketID: sock,
            rawJSON: #"{"type":"bot_changed","subId":"c","bot":{"botId":"reviewer","role":"member","name":"Reviewer","sessionThreadId":"thr-rev"}}"#
        )
        proxy.base.emitInboundFrame(environmentID: "env-hub", socketID: sock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        let snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.bots.count, 2)

        // Open main bot from seeded snapshot (exact GoatBotRouteScreen flow).
        let mainVM = GoatBotFullViewModel(service: ClientGoatBotFullService(client: client))
        mainVM.deferHomeLoad = true
        GoatBotRouteScreen.request(BotsOpenRouting.goatBotRoute(kind: .main, bot: snap.bots[0]), on: mainVM)
        mainVM.seed(from: snap)
        XCTAssertEqual(
            mainVM.bot?.id,
            "env-hub::goat",
            "P0-1: seed(from:) must encode canonical scoped bot ID (machineID::botID) instead of bare 'goat'"
        )
        await mainVM.start()
        await mainVM.loadTask?.value
        XCTAssertEqual(mainVM.loadPhase, .loaded)
        XCTAssertNil(mainVM.banner, "P0-1: live bot chat open must not fail with 'GOAT Bot has no computer identity'")
        XCTAssertTrue(mainVM.rows.contains(where: { $0.text == "Main GOAT ready" }))

        // Open member bot from seeded snapshot.
        let memberVM = GoatBotFullViewModel(service: ClientGoatBotFullService(client: client))
        memberVM.deferHomeLoad = true
        GoatBotRouteScreen.request(BotsOpenRouting.goatBotRoute(kind: .member, bot: snap.bots[1]), on: memberVM)
        memberVM.seed(from: snap)
        XCTAssertEqual(memberVM.bot?.id, "env-hub::reviewer")
        await memberVM.start()
        await memberVM.loadTask?.value
        XCTAssertEqual(memberVM.loadPhase, .loaded)
        XCTAssertNil(memberVM.banner)
        XCTAssertTrue(memberVM.rows.contains(where: { $0.text == "Reviewer ready" }))
    }

    // MARK: - P0-2: Pool Secondaries pollute projectWorkspaceBots & unscoped BotsState.entries drops real Hub bots

    @MainActor
    func testP0_2_PoolSecondaryLocalBotsSkippedAndMultiHostSameRawIDPreservedInBotsState() async throws {
        let proxy = P0BridgeProxy()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: proxy, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        proxy.base.rpcResponder = { method, paramsJSON in
            if method == "list_bots",
               let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON),
               let machine = obj["machine"] as? [String: Any],
               (machine["nodeId"] as? String) == "node-real-hub" {
                return (
                    true,
                    """
                    {"bots":[
                      {"botId":"goat","role":"main","name":"Real Pool Hub GOAT","sessionThreadId":"thr-hub-main"},
                      {"botId":"researcher","role":"member","name":"Hub Researcher","sessionThreadId":"thr-hub-res"}
                    ]}
                    """,
                    nil
                )
            }
            return (false, nil, "local_ui_only")
        }

        let (_, _, secSock) = try await Self.pairHost(
            client: client,
            bridge: proxy.base,
            environmentID: "env-secondary",
            label: "Secondary Mac",
            seedByte: 0x21
        )
        // Secondary emits a retired local "goat" bot AND host_status declaring remote Pool Hub ownership.
        proxy.base.emitInboundFrame(
            environmentID: "env-secondary",
            socketID: secSock,
            rawJSON: #"{"type":"bot_changed","subId":"c","bot":{"botId":"goat","role":"main","name":"Retired Secondary GOAT","sessionThreadId":"thr-sec-retired"}}"#
        )
        proxy.base.emitInboundFrame(
            environmentID: "env-secondary",
            socketID: secSock,
            rawJSON: """
            {"type":"host_status","subId":"hs",
             "poolOwner":{"v":1,"phase":"ready","nodeId":"node-real-hub","clusterId":"cluster-1","generation":3,"rosterRevision":4,"roster":{"main":"goat","m1":"researcher"}},
             "poolMain":{"nodeId":"node-real-hub","botId":"goat"}}
            """
        )
        proxy.base.emitInboundFrame(environmentID: "env-secondary", socketID: secSock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        let snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(
            snap.bots.map(\.name),
            ["Real Pool Hub GOAT", "Hub Researcher"],
            "P0-2: Pool Secondary retired local bots must be skipped so real Pool Hub bots win authoritatively"
        )
        XCTAssertTrue(snap.bots.allSatisfy { $0.machineID == "node-real-hub" })

        // Part B: Two independent hosts sharing raw bot IDs ("goat" / "reviewer") must NOT collide or drop bots in BotsState / BotsViewModel.
        let dualBots: [BotRosterItem] = [
            BotRosterItem(id: "goat", name: "Hub GOAT", roleSummary: "Main", machineID: "env-hub", activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: "env-hub::thr-1", isOwnedAgent: true),
            BotRosterItem(id: "reviewer", name: "Hub Reviewer", roleSummary: "Review", machineID: "env-hub", activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: "env-hub::thr-2", isOwnedAgent: true),
            BotRosterItem(id: "reviewer", name: "Mini Reviewer", roleSummary: "Review", machineID: "env-mini", activityState: .working, needsYou: false, unreadCount: 0, activeThreadID: "env-mini::thr-3", isOwnedAgent: true),
        ]
        let entries = BotRosterEntry.entries(from: dualBots)
        XCTAssertEqual(entries.count, 3, "P0-2: distinct machines sharing raw bot.id must not collapse/drop in BotRosterEntry.entries")
        XCTAssertEqual(Set(entries.map(\.id)).count, 3, "P0-2: every BotRosterEntry must have a unique Identifiable id")

        let vm = BotsViewModel()
        let projection = vm.rosterProjection(for: dualBots)
        XCTAssertEqual(projection.botsByID.count, 3)
        let resolvedMachines = Set(entries.compactMap { projection.botsByID[$0.id]?.machineID })
        XCTAssertEqual(resolvedMachines, ["env-hub", "env-mini"])
    }

    // MARK: - P0-3: 1 slow peer out of 20 without settings locks goatBotList() to [] & traps ViewModel

    @MainActor
    func testP0_3_OneSlowPeerOutOf20DoesNotLockGoatBotListAndColdBootRecoversWithoutUnavailableTrap() async throws {
        // Part A: 20-host fleet where 19 hosts are ready and 1 slow peer never delivers `settings`.
        let proxy = P0BridgeProxy()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: proxy, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        proxy.base.rpcResponder = { _, _ in (false, nil, "local_ui_only") }

        var sockets: [String: String] = [:]
        for i in 1...20 {
            let envID = "env-peer-\(i)"
            let (_, _, sock) = try await Self.pairHost(
                client: client,
                bridge: proxy.base,
                environmentID: envID,
                label: "Host \(i)",
                seedByte: UInt8(0x30 + i),
                capabilities: ["goatBotHome"]
            )
            sockets[envID] = sock
        }
        // 19 hosts deliver settings (and host 1 owns the Raft pool + main bot); peer 20 is slow (NO settings!).
        for i in 1...19 {
            let envID = "env-peer-\(i)"
            let sock = try XCTUnwrap(sockets[envID])
            proxy.base.emitInboundFrame(
                environmentID: envID,
                socketID: sock,
                rawJSON: #"{"type":"settings","subId":"s","settings":{"goatBotHome":{"environmentId":"env-peer-1","claimedAt":1000,"claimId":"c-1"}}}"#
            )
        }
        let hubSock = try XCTUnwrap(sockets["env-peer-1"])
        proxy.base.emitInboundFrame(
            environmentID: "env-peer-1",
            socketID: hubSock,
            rawJSON: #"{"type":"host_status","subId":"hs","poolOwner":{"v":1,"phase":"ready","nodeId":"env-peer-1","clusterId":"cl-20","generation":1,"rosterRevision":1}}"#
        )
        proxy.base.emitInboundFrame(
            environmentID: "env-peer-1",
            socketID: hubSock,
            rawJSON: #"{"type":"bot_changed","subId":"c","bot":{"botId":"goat","role":"main","name":"Fleet GOAT","sessionThreadId":"thr-fleet-main"}}"#
        )
        proxy.base.emitInboundFrame(environmentID: "env-peer-1", socketID: hubSock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        let listed = try await client.goatBotList()
        XCTAssertEqual(
            listed.map(\.id),
            ["env-peer-1::goat"],
            "P0-3: 1 slow peer out of 20 without settings must NEVER lock goatBotList() to []"
        )

        // Part B: Genuine cold-boot (0/1 settings arrived yet) must NOT trap GoatBotFullViewModel on botUnavailable = true;
        // once settings + bot_changed arrive, it must recover automatically and load the requested bot!
        let coldProxy = P0BridgeProxy()
        let coldStore = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let coldClient = LiveGoatCoreClient(bridge: coldProxy, identity: .preview, machineStore: coldStore, enableNetworkMonitor: false)
        coldClient.workspaceBurstCoalesceNanoseconds = 0
        coldProxy.base.rpcResponder = { method, paramsJSON in
            if method == "read_page" {
                let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
                let tid = (obj?["threadId"] as? String) ?? "thr-rev"
                return (
                    true,
                    #"{"threadId":"\#(tid)","hasMore":false,"lines":[{"seq":1,"kind":"message","role":"assistant","itemId":"m1","text":"Recovered after sync","createdAt":"2026-12-21T00:00:00Z"}]}"#,
                    nil
                )
            }
            return (false, nil, "local_ui_only")
        }
        let (_, _, coldSock) = try await Self.pairHost(
            client: coldClient,
            bridge: coldProxy.base,
            environmentID: "env-cold",
            label: "Cold Mac",
            seedByte: 0x71,
            capabilities: ["goatBotHome"]
        )
        let vm = GoatBotFullViewModel(service: ClientGoatBotFullService(client: coldClient))
        vm.requestedBotID = "reviewer"
        vm.requestedMachineID = "env-cold"
        vm.deferHomeLoad = true

        await vm.start()
        XCTAssertFalse(
            vm.botUnavailable,
            "P0-3: ViewModel must NOT permanently lock into botUnavailable while host settings/bots are still syncing"
        )

        // Now deliver settings + bot_changed + cards_caught_up -> ViewModel must auto-recover!
        coldProxy.base.emitInboundFrame(
            environmentID: "env-cold",
            socketID: coldSock,
            rawJSON: #"{"type":"settings","subId":"s","settings":{"goatBotHome":{"environmentId":"env-cold","claimedAt":1,"claimId":"cold-1"}}}"#
        )
        coldProxy.base.emitInboundFrame(
            environmentID: "env-cold",
            socketID: coldSock,
            rawJSON: #"{"type":"bot_changed","subId":"c","bot":{"botId":"reviewer","role":"member","name":"Cold Reviewer","sessionThreadId":"thr-rev"}}"#
        )
        coldProxy.base.emitInboundFrame(environmentID: "env-cold", socketID: coldSock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await coldClient.waitForDrainIdle()

        await Self.awaitCondition { vm.bot?.id == "env-cold::reviewer" && vm.loadPhase == .loaded }
        XCTAssertEqual(vm.bot?.id, "env-cold::reviewer", "P0-3: ViewModel must auto-recover once settings & bots arrive")
        XCTAssertEqual(vm.loadPhase, .loaded)
        XCTAssertFalse(vm.botUnavailable)
    }

    // MARK: - P0-4: poolMain == nil on Pool Owner + host_status triggers hydration + 10s WAN timeout + retry + isBotsSyncing

    func testP0_4_PoolOwnerWithoutPoolMain_HostStatusHydration_TimeoutRetry_AndIsBotsSyncing() async throws {
        let proxy = P0BridgeProxy()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: proxy, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        client.workspaceBurstCoalesceNanoseconds = 0

        let attempts = AtomicIntBox(0)
        proxy.base.rpcResponder = { method, paramsJSON in
            if method == "list_bots",
               let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON),
               let machine = obj["machine"] as? [String: Any],
               (machine["nodeId"] as? String) == "node-wan-hub" {
                let n = attempts.incrementAndGet()
                if n == 1 {
                    return (false, nil, "wan_timeout")
                }
                return (
                    true,
                    #"{"bots":[{"botId":"goat","role":"main","name":"WAN Hub GOAT","sessionThreadId":"thr-wan-main"}]}"#,
                    nil
                )
            }
            return (false, nil, "local_ui_only")
        }

        // Part A: Pool Owner omits `poolMain` per crates/goat2-contracts/src/bot.rs:697.
        let (_, _, ownerSock) = try await Self.pairHost(
            client: client,
            bridge: proxy.base,
            environmentID: "env-owner",
            label: "Owner Mac",
            seedByte: 0x81
        )
        proxy.base.emitInboundFrame(
            environmentID: "env-owner",
            socketID: ownerSock,
            rawJSON: """
            {"type":"host_status","subId":"hs",
             "poolOwner":{"v":1,"phase":"ready","nodeId":"env-owner","clusterId":"c-own","generation":4,"rosterRevision":5}}
            """
        )
        await client.waitForDrainIdle()
        XCTAssertEqual(
            client.frames.catalog.poolOwner(for: "env-owner")?.nodeID,
            "env-owner",
            "P0-4: updatePoolOwner must accept omitted poolMain on the Pool Owner itself"
        )

        // Part B: Secondary host receives empty cards_caught_up + host_status naming remote WAN Hub.
        // host_status itself must trigger hydration with timeout >= 10_000ms, keep isBotsSyncing == true
        // while pending/retrying, and retry with bounded backoff until remote Hub bots arrive.
        let secProxy = P0BridgeProxy()
        let secStore = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let secClient = LiveGoatCoreClient(bridge: secProxy, identity: .preview, machineStore: secStore, enableNetworkMonitor: false)
        secClient.workspaceBurstCoalesceNanoseconds = 0
        secClient.remotePoolHubRetryDelaysNs = [50_000_000, 100_000_000]
        secProxy.base.rpcResponder = proxy.base.rpcResponder

        let (_, _, secSock) = try await Self.pairHost(
            client: secClient,
            bridge: secProxy.base,
            environmentID: "env-sec-wan",
            label: "WAN Secondary",
            seedByte: 0x85
        )
        secProxy.base.emitInboundFrame(environmentID: "env-sec-wan", socketID: secSock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        secProxy.base.emitInboundFrame(
            environmentID: "env-sec-wan",
            socketID: secSock,
            rawJSON: """
            {"type":"host_status","subId":"hs",
             "poolOwner":{"v":1,"phase":"ready","nodeId":"node-wan-hub","clusterId":"c-wan","generation":2,"rosterRevision":7},
             "poolMain":{"nodeId":"node-wan-hub","botId":"goat"}}
            """
        )
        await secClient.waitForDrainIdle()

        // Wait briefly for host_status-triggered attempt #1 to run (without manually calling loadWorkspaceSnapshot).
        await Self.awaitConditionNonIsolated { attempts.current >= 1 }
        XCTAssertGreaterThanOrEqual(
            attempts.current,
            1,
            "P0-4: host_status naming remote Pool Hub must trigger background remote bot hydration immediately"
        )
        let listBotsTimeouts = secProxy.recordedTimeouts.filter { $0.method == "list_bots" }.compactMap(\.timeoutMs)
        XCTAssertEqual(listBotsTimeouts.first, 10_000, "P0-4: 2-hop WAN list_bots timeout must be raised to 10_000ms")

        // Before attempt #2 succeeds (during backoff), isBotsSyncing must stay true (no premature "No bots available yet.").
        if attempts.current == 1 {
            let midSnap = secClient.buildWorkspaceSnapshot(shellCards: [])
            // On a stalled Mac attempt #2 can answer before the snapshot is built, and then the sync is really over.
            if attempts.current == 1 {
                XCTAssertTrue(
                    midSnap.isBotsSyncing,
                    "P0-4: isBotsSyncing must stay true on Pool Secondary while remote Hub bots are in-flight or pending retry"
                )
            }
        }

        // Wait for bounded backoff retry #2 to deliver the remote Hub bots.
        await Self.awaitConditionNonIsolated {
            secClient.buildWorkspaceSnapshot(shellCards: []).bots.contains(where: { $0.name == "WAN Hub GOAT" })
        }
        let finalSnap = secClient.buildWorkspaceSnapshot(shellCards: [])
        XCTAssertEqual(finalSnap.bots.map(\.name), ["WAN Hub GOAT"], "P0-4: bounded retry must recover after first WAN failure")
        XCTAssertFalse(finalSnap.isBotsSyncing)
    }

    // MARK: - P0-5: Transport epoch race + sub retry/logging + bounded scopeId + Cloud re-login/QR-to-cloud

    func testP0_5_CloudReloginAndQRToCloudPreserveDirectEndpointsWhileEnforcingTOFU() async throws {
        let proxy = P0BridgeProxy()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: proxy, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        proxy.base.rpcResponder = { _, _ in (false, nil, "local_ui_only") }

        let (nodeID, noisePub, _) = try await Self.pairHost(
            client: client,
            bridge: proxy.base,
            environmentID: "env-studio",
            label: "Mac Studio",
            seedByte: 0x95,
            direct: ["100.64.0.10:4242"]
        )

        // 1. QR-to-Cloud transition on the SAME nodeID + matching server Noise public key must succeed
        // AND preserve direct endpoints instead of wiping to direct: [].
        let cloudKey1 = try proxy.base.newPhoneIdentity().noiseKeyB64
        let keyRef1 = "goat.native.cloud.identity.session-1"
        try client.admitCloudAccountMachine(
            environmentID: "env-studio",
            nodeID: nodeID,
            displayName: "Mac Studio Cloud",
            remoteNoisePubB64: noisePub,
            relays: ["wss://relay-cloud-1.example"],
            phoneKey: cloudKey1,
            keyRef: keyRef1
        )
        let afterUpgrade = try XCTUnwrap(store.loadPairedMachines().first(where: { $0.environmentID == "env-studio" }))
        XCTAssertEqual(afterUpgrade.phoneKeyRef, keyRef1)
        XCTAssertEqual(afterUpgrade.direct, ["100.64.0.10:4242"], "P0-5: QR-to-cloud admission must preserve existing direct endpoints")
        XCTAssertEqual(afterUpgrade.relays, ["wss://relay-cloud-1.example"])

        // 2. Cloud Account re-login with a new session keyRef on the SAME nodeID + server Noise key must succeed
        // and still preserve direct endpoints.
        let cloudKey2 = try proxy.base.newPhoneIdentity().noiseKeyB64
        let keyRef2 = "goat.native.cloud.identity.session-2"
        try client.admitCloudAccountMachine(
            environmentID: "env-studio",
            nodeID: nodeID,
            displayName: "Mac Studio Relogin",
            remoteNoisePubB64: noisePub,
            relays: ["wss://relay-cloud-2.example"],
            phoneKey: cloudKey2,
            keyRef: keyRef2
        )
        let afterRelogin = try XCTUnwrap(store.loadPairedMachines().first(where: { $0.environmentID == "env-studio" }))
        XCTAssertEqual(afterRelogin.phoneKeyRef, keyRef2)
        XCTAssertEqual(afterRelogin.direct, ["100.64.0.10:4242"], "P0-5: Cloud re-login must preserve known direct endpoints")
        XCTAssertEqual(afterRelogin.relays, ["wss://relay-cloud-2.example"])

        // 3. TOFU security pin must STILL refuse a mismatched remoteNoisePubB64!
        XCTAssertThrowsError(try client.admitCloudAccountMachine(
            environmentID: "env-studio",
            nodeID: nodeID,
            displayName: "Hijack",
            remoteNoisePubB64: "mismatched-attacker-pub",
            relays: ["wss://evil.example"],
            phoneKey: cloudKey2,
            keyRef: keyRef2
        ), "P0-5: TOFU server public key mismatch must still be refused")
    }

    func testP0_5_BoundedSubscriptionScopeID_ReconnectEpochFence_AndSubscriptionRetry() async throws {
        // 1. Long remote subscribe_thread paramsJSON (>256B) produces deterministic, unique scopeId strictly <= 128 bytes.
        let longPrefix = String(repeating: "very-long-machine-name-", count: 14)
        let paramsA = #"{"machine":{"name":"\#(longPrefix)A","nodeId":"node-remote-pool-hub-01"},"threadId":"thr-alpha-0001"}"#
        let paramsB = #"{"machine":{"name":"\#(longPrefix)B","nodeId":"node-remote-pool-hub-01"},"threadId":"thr-alpha-0002"}"#
        XCTAssertGreaterThan(paramsA.utf8.count, 256)

        let scopeA1 = UniFFINativeClientBridge.boundedSubscriptionScopeID(
            environmentID: "env-mac-studio-primary",
            topic: "subscribe_thread",
            paramsJSON: paramsA
        )
        let scopeA2 = UniFFINativeClientBridge.boundedSubscriptionScopeID(
            environmentID: "env-mac-studio-primary",
            topic: "subscribe_thread",
            paramsJSON: paramsA
        )
        let scopeB = UniFFINativeClientBridge.boundedSubscriptionScopeID(
            environmentID: "env-mac-studio-primary",
            topic: "subscribe_thread",
            paramsJSON: paramsB
        )
        XCTAssertEqual(scopeA1, scopeA2, "P0-5: boundedSubscriptionScopeID must be deterministic")
        XCTAssertNotEqual(scopeA1, scopeB, "P0-5: distinct long params must produce distinct scopeIds")
        XCTAssertLessThanOrEqual(scopeA1.utf8.count, 128, "P0-5: scopeId must stay strictly <= 128 bytes")
        XCTAssertLessThanOrEqual(scopeB.utf8.count, 128, "P0-5: scopeId must stay strictly <= 128 bytes")

        // 2. Reconnect epoch fence must never fall back to stale epoch 1 when latestAttachmentEpochByEnv >= 2.
        var fence = UniFFINativeClientBridge.SocketFenceTracker()
        fence.recordOpen(environmentID: "env-1", socketID: "pen-env-1-1", epoch: 1, allowReopenFromClosed: true)
        fence.markClosed(environmentID: "env-1", socketID: "pen-env-1-1")
        fence.recordOpen(environmentID: "env-1", socketID: "pen-env-1-2", epoch: 2, allowReopenFromClosed: true)
        XCTAssertEqual(
            UniFFINativeClientBridge.resolvedSocketAttachmentEpoch(environmentID: "env-1", socketID: "pen-env-1-2", fence: fence),
            2
        )
        // Even if a brand-new reconnect socket races before its own socketID entry is inserted, never downgrade to 1.
        XCTAssertEqual(
            UniFFINativeClientBridge.resolvedSocketAttachmentEpoch(environmentID: "env-1", socketID: "pen-env-1-3", fence: fence),
            2
        )

        // 3. Initial subscription batch retries cleanly after transient subscribeTopic failure.
        let proxy = P0BridgeProxy()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: proxy, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        client.subscriptionRetryDelaysNs = [10_000_000, 20_000_000]
        proxy.base.rpcResponder = { _, _ in (false, nil, "local_ui_only") }

        let subFailures = AtomicIntBox(0)
        proxy.subscribeInterceptor = { _, _, topic, _ in
            if topic == "subscribe_cards", subFailures.incrementAndGet() == 1 {
                throw GoatCoreError.rpcFailure(message: "stale_attachment_epoch")
            }
        }
        _ = try await Self.pairHost(
            client: client,
            bridge: proxy.base,
            environmentID: "env-sub-retry",
            label: "Retry Mac",
            seedByte: 0xA1
        )
        await Self.awaitConditionNonIsolated {
            proxy.base.subscribedTopics.contains(where: { $0.environmentID == "env-sub-retry" && $0.topic == "subscribe_cards" })
        }
        XCTAssertTrue(
            proxy.base.subscribedTopics.contains(where: { $0.environmentID == "env-sub-retry" && $0.topic == "subscribe_cards" }),
            "P0-5: failed initial subscription must retry and succeed"
        )
    }

    @MainActor
    func testP0_3_ColdBootSyncTimeoutTransitionsToRetryableFailureNotPermanentUnavailable() async throws {
        let proxy = P0BridgeProxy()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: proxy, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        proxy.base.rpcResponder = { _, _ in (false, nil, "local_ui_only") }
        _ = try await Self.pairHost(
            client: client,
            bridge: proxy.base,
            environmentID: "env-timeout",
            label: "Timeout Mac",
            seedByte: 0xB1,
            capabilities: ["goatBotHome"]
        )
        let vm = GoatBotFullViewModel(service: ClientGoatBotFullService(client: client))
        vm.requestedBotID = "reviewer"
        vm.requestedMachineID = "env-timeout"
        vm.syncRetryTimeoutNanoseconds = 60_000_000 // 60ms deterministic timeout

        await vm.start()
        XCTAssertEqual(vm.loadPhase, .loading)
        XCTAssertFalse(vm.botUnavailable)

        await Self.awaitCondition { vm.showsRosterRetry }
        XCTAssertTrue(vm.showsRosterRetry, "P0-3: bounded cold-boot timeout must surface retryable state instead of permanent botUnavailable")
        XCTAssertFalse(vm.botUnavailable)

        // C-Gate R1 P1-3: tapping retry() after timeout must clear old syncTimeoutTask, re-arm timeout,
        // and transition back to showsRosterRetry rather than hanging forever in .loading.
        vm.retry()
        await Self.awaitCondition { vm.loadPhase == .loading }
        await Self.awaitCondition { vm.showsRosterRetry }
        XCTAssertTrue(vm.showsRosterRetry, "C-Gate P1-3: retry() after sync timeout must re-arm bounded timeout")
    }

    func testCGateR1_P0_1_HotShellPersistWithCachedBotsDoesNotDeadlock() async throws {
        let proxy = P0BridgeProxy()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let hotStore = NativeHotShellSnapshotStore.inMemory()
        hotStore.writeSync(NativeHotShellSnapshot(
            schemaVersion: 1,
            savedAtMs: 1_760_000_000_000,
            activeMachineID: "env-hot",
            machines: [
                NativeHotShellMachineSummary(
                    id: "env-hot",
                    name: "Hot Mac",
                    routeKind: "penRelay",
                    hostAddress: nil,
                    waiting: 0,
                    running: 0
                ),
            ],
            cards: [],
            bots: [
                NativeHotShellBotSummary(
                    id: "goat",
                    environmentID: "env-hot",
                    name: "Cached GOAT",
                    roleSummary: "Main",
                    activeThreadID: "env-hot::thr-1",
                    unreadCount: 0,
                    needsYou: false,
                    isOwnedAgent: true,
                    latestAnswerExcerpt: nil
                ),
            ],
            inboxCounts: NativeHotShellInboxCounts(needsYou: 0, unread: 0)
        ))
        let client = LiveGoatCoreClient(
            bridge: proxy,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: hotStore
        )
        proxy.base.rpcResponder = { _, _ in (false, nil, "local_ui_only") }

        let (_, _, sock) = try await Self.pairHost(
            client: client,
            bridge: proxy.base,
            environmentID: "env-hot",
            label: "Hot Mac",
            seedByte: 0xC1
        )
        // Emit a live card BEFORE bot_changed / cards_caught_up so scheduleHotShellPersist runs
        // mergeCachedHotShellBots while holding LiveGoatCoreClient.lock (used to deadlock recursively!).
        proxy.base.emitInboundFrame(
            environmentID: "env-hot",
            socketID: sock,
            rawJSON: #"{"type":"card_changed","subId":"c","card":{"threadId":"thr-live-1","title":"Live Card","status":"idle","updatedAt":"2026-12-21T00:00:00Z"}}"#
        )
        await client.waitForDrainIdle()

        let snap = client.buildWorkspaceSnapshot(shellCards: [])
        XCTAssertEqual(snap.bots.map(\.id), ["goat"], "C-Gate P0-1: scheduleHotShellPersist must preserve cached bots without recursive NSLock deadlock")
    }

    func testCGateR1_P1_1_DirectOnlinePoolHubSkipsRedundantSecondaryRelayListBots() async throws {
        let proxy = P0BridgeProxy()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: proxy, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        proxy.base.rpcResponder = { _, _ in (false, nil, "local_ui_only") }

        // Pair secondary FIRST, then the real Pool Owner directly.
        let (_, _, secSock) = try await Self.pairHost(
            client: client,
            bridge: proxy.base,
            environmentID: "env-sec-first",
            label: "Secondary Mac",
            seedByte: 0xC5
        )
        let (_, _, hubSock) = try await Self.pairHost(
            client: client,
            bridge: proxy.base,
            environmentID: "env-direct-hub",
            label: "Direct Hub",
            seedByte: 0xC9
        )
        proxy.base.emitInboundFrame(
            environmentID: "env-sec-first",
            socketID: secSock,
            rawJSON: """
            {"type":"host_status","subId":"hs",
             "poolOwner":{"v":1,"phase":"ready","nodeId":"env-direct-hub","clusterId":"c-direct","generation":1,"rosterRevision":1},
             "poolMain":{"nodeId":"env-direct-hub","botId":"goat"}}
            """
        )
        proxy.base.emitInboundFrame(
            environmentID: "env-direct-hub",
            socketID: hubSock,
            rawJSON: #"{"type":"host_status","subId":"hs","poolOwner":{"v":1,"phase":"ready","nodeId":"env-direct-hub","clusterId":"c-direct","generation":1,"rosterRevision":1}}"#
        )
        proxy.base.emitInboundFrame(
            environmentID: "env-direct-hub",
            socketID: hubSock,
            rawJSON: #"{"type":"bot_changed","subId":"c","bot":{"botId":"goat","role":"main","name":"Direct Hub GOAT","sessionThreadId":"thr-direct"}}"#
        )
        proxy.base.emitInboundFrame(environmentID: "env-direct-hub", socketID: hubSock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)
        await client.waitForDrainIdle()

        let listBotsBefore = proxy.base.recordedRPCs.filter { $0.method == "list_bots" }.count
        let listed = try await client.goatBotList()
        XCTAssertEqual(listed.map(\.id), ["env-direct-hub::goat"])
        XCTAssertEqual(
            proxy.base.recordedRPCs.filter { $0.method == "list_bots" }.count,
            listBotsBefore,
            "C-Gate P1-1: goatBotList must NOT send redundant relayed list_bots via secondary when Pool Owner is directly online"
        )
    }

    func testCGateR1_P1_4_ExhaustedRemotePoolHubRetryClearsSyncingBeforeWorkspaceNotification() async throws {
        let proxy = P0BridgeProxy()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: proxy, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        client.workspaceBurstCoalesceNanoseconds = 0
        client.remotePoolHubRetryDelaysNs = [15_000_000]
        let attempts = AtomicIntBox(0)
        proxy.base.rpcResponder = { method, _ in
            if method == "list_bots" {
                _ = attempts.incrementAndGet()
                return (false, nil, "wan_unreachable")
            }
            return (false, nil, "local_ui_only")
        }

        let (_, _, secSock) = try await Self.pairHost(
            client: client,
            bridge: proxy.base,
            environmentID: "env-sec-exhaust",
            label: "Exhaust Secondary",
            seedByte: 0xD1
        )
        proxy.base.emitInboundFrame(environmentID: "env-sec-exhaust", socketID: secSock, rawJSON: #"{"type":"cards_caught_up","subId":"c"}"#)

        let observedNotSyncing = AtomicIntBox(0)
        let observer = NotificationCenter.default.addObserver(
            forName: .goatLiveWorkspaceDidChange,
            object: nil,
            queue: nil
        ) { _ in
            if attempts.current >= 2 && !client.buildWorkspaceSnapshot(shellCards: []).isBotsSyncing {
                _ = observedNotSyncing.incrementAndGet()
            }
        }
        defer { NotificationCenter.default.removeObserver(observer) }

        proxy.base.emitInboundFrame(
            environmentID: "env-sec-exhaust",
            socketID: secSock,
            rawJSON: """
            {"type":"host_status","subId":"hs",
             "poolOwner":{"v":1,"phase":"ready","nodeId":"node-dead-hub","clusterId":"c-dead","generation":1,"rosterRevision":1},
             "poolMain":{"nodeId":"node-dead-hub","botId":"goat"}}
            """
        )
        await client.waitForDrainIdle()
        await Self.awaitConditionNonIsolated { observedNotSyncing.current >= 1 }
        XCTAssertGreaterThanOrEqual(
            observedNotSyncing.current,
            1,
            "C-Gate P1-4: workspace notification on retry exhaustion must fire AFTER remotePoolBotsRefreshInFlight clears so isBotsSyncing == false"
        )
        XCTAssertFalse(client.buildWorkspaceSnapshot(shellCards: []).isBotsSyncing)
    }
}

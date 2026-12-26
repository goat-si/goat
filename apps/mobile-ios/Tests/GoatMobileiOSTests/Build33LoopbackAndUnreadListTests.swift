import Darwin
import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 33, lane L6: visuals still load after iOS took the app's listening socket.
final class Build33LoopbackServerTests: XCTestCase {
    private static let page = Data("<!doctype html><h1>Visual</h1>".utf8)
    private var occupied: [Int32] = []

    /// The app is in front. Tests of the background leave the shared server closed.
    override func setUp() {
        super.setUp()
        LiveLoopbackAssetServer.shared.resume()
    }

    override func tearDown() {
        occupied.forEach { close($0) }
        occupied = []
        super.tearDown()
    }

    private func register(_ server: LiveLoopbackAssetServer, lifetime: TimeInterval = 600) throws -> URL {
        try server.register(
            environmentID: "env-b33", data: Self.page, contentType: "text/html", filename: "chart.html",
            expiresAt: Date().addingTimeInterval(lifetime)
        )
    }

    private func body(of url: URL) async -> Data? {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 2
        let session = URLSession(configuration: configuration)
        defer { session.invalidateAndCancel() }
        guard let (data, response) = try? await session.data(from: url), (response as? HTTPURLResponse)?.statusCode == 200 else { return nil }
        return data
    }

    /// The descriptor that listens on `port` in this process: bound to it, without a peer.
    private func listener(on port: Int) -> Int32? {
        guard port > 0 else { return nil }
        return (3..<min(Int32(getdtablesize()), 4_096)).first { fd in
            var address = sockaddr_in(), length = socklen_t(MemoryLayout<sockaddr_in>.size)
            func read(_ call: (Int32, UnsafeMutablePointer<sockaddr>, UnsafeMutablePointer<socklen_t>) -> Int32) -> Bool {
                withUnsafeMutablePointer(to: &address) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { call(fd, $0, &length) } } == 0
            }
            guard read(getsockname), address.sin_family == sa_family_t(AF_INET), Int(UInt16(bigEndian: address.sin_port)) == port else { return false }
            return !read(getpeername)
        }
    }

    private func poll(_ what: String, line: UInt = #line, until done: () async throws -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(10)
        while ContinuousClock.now < deadline {
            if try await done() { return }
            // discipline-allow: test-fixed-sleep polls the condition with a deadline; it never reads a result after a fixed wait
            try await Task.sleep(for: .milliseconds(5))
        }
        XCTFail(what, line: line)
    }

    private func waitUntilClosed(_ port: Int, line: UInt = #line) async throws {
        try await poll("Port \(port) still listens", line: line) { listener(on: port) == nil }
    }

    /// What iOS does to a suspended app: the socket under the descriptor is gone and `accept` fails.
    private func reclaimListener(on port: Int) throws {
        let fd = try XCTUnwrap(listener(on: port))
        let dead = socket(AF_INET, SOCK_STREAM, 0)
        XCTAssertGreaterThanOrEqual(dead, 0)
        XCTAssertEqual(dup2(dead, fd), fd)
        close(dead)
    }

    private func occupy(_ port: Int) throws {
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        var yes: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))
        var address = sockaddr_in()
        address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        address.sin_family = sa_family_t(AF_INET)
        address.sin_port = UInt16(port).bigEndian
        address.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        }
        XCTAssertEqual(bound, 0)
        XCTAssertEqual(listen(fd, 1), 0)
        occupied.append(fd)
    }

    func testANewVisualLoadsAfterTheSocketWasReclaimed() async throws {
        let server = LiveLoopbackAssetServer()
        let first = try register(server), port = try XCTUnwrap(first.port)
        let before = await body(of: first)
        XCTAssertEqual(before, Self.page)

        try reclaimListener(on: port)
        try await waitUntilClosed(port)

        try await poll("The server keeps handing out the address of a dead socket") { await body(of: try register(server)) == Self.page }
        let old = await body(of: try XCTUnwrap(server.currentURL(for: first)))
        XCTAssertEqual(old, Self.page, "A card that is already on screen keeps its page")
    }

    func testTheListenerClosesInTheBackgroundAndOpensAgainInFront() async throws {
        let client = LiveGoatCoreClient(
            bridge: FakeNativeClientBridge(), machineStore: NativePairedMachineStore(backend: InMemoryKeychainBackend()), enableNetworkMonitor: false
        )
        let url = try register(.shared), port = try XCTUnwrap(url.port)
        let before = await body(of: url)
        XCTAssertEqual(before, Self.page)

        client.handleSceneDidEnterBackground()
        try await waitUntilClosed(port)
        client.handleSceneDidBecomeActive()

        let after = await body(of: url)
        XCTAssertEqual(after, Self.page, "The address on screen works again without a new request to the computer")
    }

    /// A page made in the background opens a listener that iOS takes. In front, the server opens again without being asked.
    func testAListenerThatDiesInFrontOpensAgainByItself() async throws {
        let server = LiveLoopbackAssetServer()
        server.steadyAfter = .zero
        server.suspend()
        let url = try register(server), port = try XCTUnwrap(url.port)
        server.resume()
        let before = await body(of: url)
        XCTAssertEqual(before, Self.page)
        try reclaimListener(on: port)
        // Here the dead socket can still hold its port for a moment, and the server then takes another one.
        try await poll("Nobody asked for the page, and it is there again") { listener(on: server.openPortForTesting) != nil }
        let after = await body(of: try XCTUnwrap(server.currentURL(for: url)))
        XCTAssertEqual(after, Self.page)
        server.suspend()
    }

    /// A long suspension also costs the connection to the computer.
    func testVisualsOutliveALostConnectionAndGoWithTheirComputer() async throws {
        let env = "env-b33", bridge = FakeNativeClientBridge(), store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: env, nodeID: "node-b33", displayName: "Studio", remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
            relays: ["https://relay.example.test"], direct: [], hostAddress: "", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
        )])
        let client = LiveGoatCoreClient(
            bridge: bridge, identity: .preview, machineStore: store, reconnectBaseDelaySeconds: 30, reconnectMaxDelaySeconds: 60, enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first).socketID
        func report(_ state: String) async {
            bridge.triggerWake(with: NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: env, socketID: socket, state: state, detail: nil)], hasMore: false
            ))
            await client.waitForDrainIdle()
        }
        await report("connected")
        let scope = ThreadFeedAttachmentCacheScope(environmentID: env, threadID: "thr-1"), cache = ThreadFeedAttachmentURLCache()
        let url = try register(.shared), port = try XCTUnwrap(url.port)
        cache.store(scope: scope, attachmentID: "att-1", url: url, expiresAt: Date().addingTimeInterval(600))

        client.handleSceneDidEnterBackground()
        try await waitUntilClosed(port)
        await report("disconnected")
        XCTAssertTrue(client.lock.withLock { client.socketIDByEnv.isEmpty })
        client.handleSceneDidBecomeActive()
        let kept = await body(of: try XCTUnwrap(cache.validURL(scope: scope, attachmentID: "att-1")))
        XCTAssertEqual(kept, Self.page, "The card is on screen and its page was already here")

        _ = try await client.removeMachine(id: env)
        XCTAssertNil(cache.validURL(scope: scope, attachmentID: "att-1"), "A removed computer leaves nothing behind")
        let gone = await body(of: url)
        XCTAssertNil(gone)
    }

    /// Another app took the port meanwhile, so the saved address would ask a stranger.
    func testASavedAddressFollowsTheServerToANewPort() async throws {
        let scope = ThreadFeedAttachmentCacheScope(environmentID: "env-b33", threadID: "thr-1"), cache = ThreadFeedAttachmentURLCache()
        let expiry = Date().addingTimeInterval(600)
        let url = try register(.shared), port = try XCTUnwrap(url.port)
        cache.store(scope: scope, attachmentID: "att-1", url: url, expiresAt: expiry)
        cache.store(scope: scope, attachmentID: "att-other", url: try XCTUnwrap(URL(string: "https://host.example/a.html")), expiresAt: expiry)

        try reclaimListener(on: port)
        try await waitUntilClosed(port)
        try occupy(port)

        try await poll("The old port belongs to somebody else") { cache.validURL(scope: scope, attachmentID: "att-1")?.port != port }
        let moved = try XCTUnwrap(cache.validURL(scope: scope, attachmentID: "att-1"))
        let page = await body(of: moved)
        XCTAssertEqual(page, Self.page)
        XCTAssertEqual(cache.validURL(scope: scope, attachmentID: "att-1"), moved, "The address is steady again")
        XCTAssertEqual(cache.validURL(scope: scope, attachmentID: "att-other")?.host, "host.example", "Other addresses stay")
    }

    /// The page is gone and so is its port: the card has to ask the computer again.
    func testASavedAddressWithoutItsPageIsForgottenWhenThePortChanged() async throws {
        let scope = ThreadFeedAttachmentCacheScope(environmentID: "env-b33", threadID: "thr-1"), cache = ThreadFeedAttachmentURLCache()
        let url = try register(.shared), port = try XCTUnwrap(url.port)
        cache.store(scope: scope, attachmentID: "att-1", url: url, expiresAt: Date().addingTimeInterval(600))
        LiveLoopbackAssetServer.shared.clearEnvironment("env-b33")

        try reclaimListener(on: port)
        try await waitUntilClosed(port)
        try occupy(port)
        try await poll("The server moves to a new port") { try register(.shared).port != port }
        XCTAssertNil(cache.validURL(scope: scope, attachmentID: "att-1"))
    }
}

/// Build 33, lane L6: a saved computer list that cannot be decoded is unread, not empty.
@MainActor
final class Build33UnreadableMachineListTests: XCTestCase {
    private static let env = "env-studio"
    private static let key = "goat.native.ios.paired-machines.v1"

    private func keychain(_ list: String) -> InMemoryKeychainBackend {
        let keychain = InMemoryKeychainBackend()
        _ = keychain.upsert(NativeKeychainWriteItem(
            service: LegacyExpoSecureStoreReader.defaultNativeService, logicalKey: Self.key, valueData: Data(list.utf8),
            accessGroup: nil, accessibility: .whenUnlockedThisDeviceOnly
        ))
        return keychain
    }

    private func client(_ keychain: InMemoryKeychainBackend, _ bridge: FakeNativeClientBridge) -> LiveGoatCoreClient {
        LiveGoatCoreClient(bridge: bridge, machineStore: NativePairedMachineStore(backend: keychain), enableNetworkMonitor: false)
    }

    private func pair(_ client: LiveGoatCoreClient) throws {
        try client.admitCloudAccountMachine(
            environmentID: Self.env, nodeID: "node-studio", displayName: "Studio", remoteNoisePubB64: "pub-1",
            relays: ["wss://relay.example.test"], phoneKey: Data(repeating: 7, count: 32).base64EncodedString(),
            keyRef: "goat.native.cloud.identity.b33"
        )
    }

    func testPairingAgainKeepsQueuedMessagesWhenTheSavedListCannotBeDecoded() async throws {
        for damaged in ["{not json", #"[{"environmentID":"env-studio"}]"#, #"{"machines":[]}"#] {
            let keychain = keychain(damaged), bridge = FakeNativeClientBridge()
            _ = try bridge.enqueueOutbox(
                entryID: "queued-1", clientRequestID: "req-1", environmentID: Self.env, scopeID: "thr-1", kind: .threadMessage,
                payloadJSON: #"{"text":"Do not lose me"}"#, attachmentPaths: []
            )
            let client = client(keychain, bridge)
            XCTAssertTrue(client.hasPendingHydrationRetry, "The saved computers are unknown: \(damaged)")

            try pair(client)
            XCTAssertEqual(bridge.outboxEntries.map(\.entryID), ["queued-1"], damaged)

            // The new pairing replaces the damaged list, so the app does not stay in this state.
            XCTAssertEqual(NativePairedMachineStore(backend: keychain).loadPairedMachines().map(\.environmentID), [Self.env])
            _ = try await client.loadWorkspaceSnapshot()
            XCTAssertFalse(client.hasPendingHydrationRetry)
            XCTAssertEqual(bridge.outboxEntries.map(\.entryID), ["queued-1"], damaged)
        }
    }

    /// An empty list is an answer: the messages of an earlier pairing still go.
    func testAnEmptySavedListStillDiscardsMessagesOfAnEarlierPairing() throws {
        let bridge = FakeNativeClientBridge()
        _ = try bridge.enqueueOutbox(
            entryID: "old-1", clientRequestID: "req-1", environmentID: Self.env, scopeID: "thr-1", kind: .threadMessage,
            payloadJSON: "{}", attachmentPaths: []
        )
        let client = client(keychain("[]"), bridge)
        XCTAssertFalse(client.hasPendingHydrationRetry)
        try pair(client)
        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), [])
    }
}

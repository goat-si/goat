import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The Pen active scope on the live client (RN `penActiveScope.ts`): a claimed thread surface stays the active one while
/// another thread loads, and a load sets its own surface again once no screen claims one.
final class S1LiveFocusSurfaceTests: XCTestCase {
    func testALoadDoesNotReplaceTheClaimedSurface() async {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store)
        let focused = NativeClientSurface.thread(environmentID: "env-demo-mac", threadID: "thr-a")

        client.focusThreadSurface(threadID: "thr-a", machineID: "env-demo-mac")
        _ = try? await client.loadThreadDetail(threadID: "thr-b", machineID: "env-demo-mac")
        XCTAssertEqual(bridge.activeSurfaces.last, focused, "a load of another thread kept the claimed surface")

        client.releaseThreadSurface()
        XCTAssertEqual(bridge.activeSurfaces.last, .workspace)
        _ = try? await client.loadThreadDetail(threadID: "thr-b", machineID: "env-demo-mac")
        XCTAssertEqual(bridge.activeSurfaces.last, .thread(environmentID: "env-demo-mac", threadID: "thr-b"))
    }

    /// P16N-04: the app's client is the cutover gate over the deferred live client (`GoatAppBootstrap.coreClient`); a
    /// focus claim must pass both to reach the live client's transport.
    func testTheAppsClientPassesTheFocusSurfaceToTheLiveClient() async throws {
        final class BridgeBox: @unchecked Sendable { var bridge: FakeNativeClientBridge? }
        let box = BridgeBox()
        let tempCache = FileManager.default.temporaryDirectory.appendingPathComponent("goat-focus-surface-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: tempCache) }
        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: MutableProtectedDataProvider(initial: true)),
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: InMemoryKeychainForRealHub(),
            cacheDirectoryOverride: tempCache,
            bridgeFactory: { _, _, _ in
                let bridge = FakeNativeClientBridge()
                box.bridge = bridge
                return bridge
            }
        )
        let client = bootstrap.coreClient
        _ = try await client.loadWorkspaceSnapshot()
        let bridge = try XCTUnwrap(box.bridge, "the live client starts after the cutover")
        let surface = try XCTUnwrap(client as? any ThreadFocusSurfaceClient)

        surface.focusThreadSurface(threadID: "thr-a", machineID: "env-demo-mac")
        XCTAssertEqual(bridge.activeSurfaces.last, .thread(environmentID: "env-demo-mac", threadID: "thr-a"))
        surface.releaseThreadSurface()
        XCTAssertEqual(bridge.activeSurfaces.last, .workspace)
    }
}

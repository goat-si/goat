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
}

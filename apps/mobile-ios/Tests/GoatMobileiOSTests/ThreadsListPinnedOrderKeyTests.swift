import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The pinOrderKey of a card reaches the order of the pinned rows.
final class ThreadsListPinnedOrderKeyTests: XCTestCase {
    func testLiveLifecycleCarriesHostPinOrderKeysIntoTheList() async throws {
        let client = makeLiveClient()
        let frames = client.frames
        ThreadsListPinnedTopTests.feed(ThreadsListPinnedTopTests.pinOrderCards, into: frames)
        let live = frames.liveThreads()
        let snapshot = try await client.loadThreadListLifecycle(threadIDs: live.map(\.id))
        let env = ThreadsListPinnedTopTests.envID
        XCTAssertEqual(snapshot.pinOrderKeys, [
            HostScopedThreadID.format(environmentID: env, threadID: "thr-a"): "a",
            HostScopedThreadID.format(environmentID: env, threadID: "thr-b"): "b",
        ])

        var input = ThreadListPartitionInput(threads: Array(live.reversed()))
        input.lifecycle = snapshot
        let pinned = ThreadListPartition.build(input).rows.filter(\.pinned).map { HostScopedThreadID.rawThreadID(from: $0.id) }
        XCTAssertEqual(pinned, ["thr-a", "thr-b", "thr-unkeyed"])
    }

    private func makeLiveClient() -> LiveGoatCoreClient {
        let identity = GoatAppIdentity(
            bundleIdentifier: "si.goat.mobile.tests.pinnedorder",
            displayName: "GOAT Pinned Order Tests",
            urlScheme: "goat2",
            keychainAccessGroup: "group.si.goat.tests.pinnedorder",
            appGroupIdentifier: "group.si.goat.tests.pinnedorder",
            penChannel: .dev
        )
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub(), accessGroup: identity.keychainAccessGroup)
        return LiveGoatCoreClient(
            bridge: FakeNativeClientBridge(),
            identity: identity,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: NativeHotShellSnapshotStore(fileURL: nil)
        )
    }
}

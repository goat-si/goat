import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Pinned rows sort by the host's pinOrderKey whatever order the merged list feeds the partition (the host page, then
/// selected, held and live rows), as the web sidebar's sortPinnedThreadsByOrderKey does.
final class ThreadsListPinnedOrderKeyTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func layout(_ threads: [ThreadSummary], _ lifecycle: ThreadListLifecycleSnapshot) -> ThreadListLayout {
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle = lifecycle
        input.now = F.now
        return ThreadListPartition.build(input)
    }

    private func keyed(_ lifecycles: [String: ThreadListLifecycle] = [:], keys: [String: String]) -> ThreadListLifecycleSnapshot {
        var snapshot = F.snapshot(lifecycles)
        snapshot.pinOrderKeys = keys
        return snapshot
    }

    func testPinnedHeaderCountsItsRows() {
        let result = layout([F.thread("p1", pinned: true), F.thread("p2", runState: .running, pinned: true)], F.snapshot([:]))
        guard case .pinnedHeader(let count)? = result.items.first else { return XCTFail("Pinned header first") }
        XCTAssertEqual(count, 2)
    }

    func testPinnedSortsByPinOrderKeyWhateverTheListedOrder() {
        // A selected or live-rescued pin is appended after the host page, so the listed order is not the pin order.
        let threads = [
            F.thread("b", runState: .needsApproval, pinned: true),
            F.thread("loose", unread: 1, pinned: true),
            F.thread("c", pinned: true),
            F.thread("plain"),
            F.thread("a", pinned: true),
        ]
        let result = layout(threads, keyed(["c": ThreadListLifecycle(settled: true), "plain": F.kept], keys: ["a": "a", "b": "b", "c": "c"]))
        XCTAssertEqual(result.items.map(\.id), [
            "pinned-header", "row:a", "row:b", "row:c", "row:loose",
            "threads-divider", "row:plain",
        ])
        XCTAssertEqual(result.rows.filter(\.pinned).map(\.canMoveUp), [false, true, true, true])
        XCTAssertEqual(result.rows.filter(\.pinned).map(\.canMoveDown), [true, true, true, false])
    }

    func testUnkeyedPinsFollowKeyedOnesInListedOrder() {
        let threads = [F.thread("u2", pinned: true), F.thread("k", pinned: true), F.thread("u1", pinned: true)]
        let result = layout(threads, keyed(keys: ["k": "n"]))
        XCTAssertEqual(result.rows.map(\.id), ["k", "u2", "u1"])
    }

    func testSnoozedPinWithAKeyStaysInSnoozed() {
        let threads = [F.thread("z", pinned: true), F.thread("a", pinned: true)]
        let result = layout(threads, keyed(["z": ThreadListLifecycle(snoozedUntil: F.now.addingTimeInterval(600))], keys: ["z": "a", "a": "b"]))
        XCTAssertEqual(result.items.map(\.id), ["pinned-header", "row:a", "shelf:Snoozed"])
    }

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

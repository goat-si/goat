import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 33, lane 10. On 5G a thread showed "Slow connection · Showing saved messages" for 20 minutes: its socket was dead and nothing
/// replaced it. These tests use only what Build 32 has too, so they can be run against its sources.
@MainActor
final class Build33DeadSocketTests: XCTestCase {

    // MARK: The thread

    /// A thread whose page did not come, over the messages this phone saved.
    private func staleThread() async throws -> (SlowNetHost, ThreadDetailViewModel) {
        let host = try await SlowNetHost()
        host.bridge.savePage("thr-1", SlowNetHost.page(SlowNetHost.messages(1...3)))
        host.bridge.setLog(SlowNetHost.messages(1...5))
        host.bridge.answersPages = false
        let vm = host.screen()
        await vm.load()
        XCTAssertEqual(vm.messages.count, 3)
        return (host, vm)
    }

    private func replaceSocket(_ host: SlowNetHost, with socketID: String = "sock-new") {
        host.client.lock.withLock { host.client.socketIDByEnv["env-1"] = socketID }
    }

    func testAThreadThatReconnectsReadsAgainOnTheNewSocket() async throws {
        let (host, vm) = try await staleThread()
        vm.opening.setReconnecting(true)
        await eventually("The row says it") { vm.linkState == .reconnecting }
        host.bridge.answersPages = true
        replaceSocket(host)
        vm.syncSocketStatus()
        await eventually("The new messages show") { vm.messages.count == 5 }
    }
}

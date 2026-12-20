import XCTest
@testable import GoatMobileiOSCore

/// Review P2s on #6730: Task cancellation ends a held preview attempt, `cancelActivePairing` alone ends one, and a
/// superseded live attempt returns nil to the screen.
@MainActor
final class PenPairingCancellationTests: XCTestCase {
    private func linkMachines(_ client: PreviewGoatCoreClient) async throws -> [MachineSummary] {
        try await client.loadWorkspaceSnapshot().machines.filter { $0.name == "Paired via Link" }
    }

    /// The first call waits until released; later calls answer at once.
    private final class GatedLive: PenPairingLiveClient, @unchecked Sendable {
        private let lock = NSLock()
        private var calls = 0
        private var gate: CheckedContinuation<Void, Never>?

        func pairPenLink(
            _ link: String,
            isCurrent: (@Sendable () -> Bool)?,
            onVerificationCode: @escaping @Sendable (String) -> Void
        ) async throws -> MachineSummary {
            guard isCurrent?() ?? true else { throw CancellationError() }
            let first = lock.withLock { calls += 1; return calls == 1 }
            if first {
                await withCheckedContinuation { continuation in lock.withLock { gate = continuation } }
            }
            return MachineSummary(id: first ? "first" : "second", name: link, transportLabel: "Pen", status: .online, activeThreadCount: 0)
        }

        var holding: Bool { lock.withLock { gate != nil } }

        func cancelActivePenPairing() {}

        func release() {
            let continuation = lock.withLock { () -> CheckedContinuation<Void, Never>? in
                defer { gate = nil }
                return gate
            }
            continuation?.resume()
        }
    }

    func testCancellingTheTaskDuringTheHoldEndsTheAttempt() async throws {
        let client = PreviewGoatCoreClient()
        let pen = GoatCorePenPairingService(client: client, previewSettle: .seconds(5))
        let attempt = Task { try await pen.pair(payload: "goat2://pair?pen=AAAA", onView: { _ in }) }
        for _ in 0..<5 { await Task.yield() }
        attempt.cancel()
        let result = try? await attempt.value
        XCTAssertNil(result ?? nil, "a cancelled task never pairs")
        let paired = try await linkMachines(client)
        XCTAssertEqual(paired.count, 0)
    }

    func testCancelActivePairingAloneEndsAHeldAttempt() async throws {
        let client = PreviewGoatCoreClient()
        let pen = GoatCorePenPairingService(client: client, previewSettle: .milliseconds(300))
        let attempt = Task { try await pen.pair(payload: "goat2://pair?pen=AAAA", onView: { _ in }) }
        for _ in 0..<5 { await Task.yield() }
        await pen.cancelActivePairing(discardPending: true)
        let result = try await attempt.value
        XCTAssertNil(result)
        let paired = try await linkMachines(client)
        XCTAssertEqual(paired.count, 0, "no newer attempt started: the cancel alone ended it")
    }

    func testASupersededLiveAttemptReturnsNilToTheScreen() async throws {
        let live = GatedLive()
        let pen = GoatCorePenPairingService(client: PreviewGoatCoreClient(), live: live, previewSettle: .seconds(5))
        let first = Task { try await pen.pair(payload: "goat2://pair?pen=AAAA", onView: { _ in }) }
        for _ in 0..<50 where !live.holding { await Task.yield() }
        XCTAssertTrue(live.holding)
        let second = try await pen.pair(payload: "goat2://pair?pen=BBBB", onView: { _ in })
        XCTAssertEqual(second, .paired(machineNodeId: "second"), "the live path is not held")
        live.release()
        let firstResult = try await first.value
        XCTAssertNil(firstResult, "the superseded live attempt is ignored by the screen")
    }
}

import XCTest
@testable import GoatMobileiOSCore

/// Live run on trunk 4ff485d2bdd8: a Pen link pasted into Advanced > Pen link, with a machine already paired, started a
/// live attempt and the page stayed plain for the whole wait. The attempt's states are in the model; the page never
/// brought the card at its top into view. RN starts the attempt on the edit (`handlePenLinkChange`,
/// ConnectionsNewRouteScreen.tsx:649-657) and `startPenPairing` reveals the card (`revealPairingCardAtTop`, :336-350,
/// :381, :387, :407), as every rejected input does (:573, :592) and a failed clipboard read (:613).
@MainActor
final class PenFieldPairingStatesTests: XCTestCase {
    /// A live Pen bridge that holds the attempt open until released, and sends the 6-digit code when told. Like
    /// `LiveGoatCoreClient` since #6748, a cancel closes the open handle and ends the held attempt; `wire` records
    /// each open and close in order.
    final class HeldLive: PenPairingLiveClient, @unchecked Sendable {
        private let lock = NSLock()
        private var gate: CheckedContinuation<Void, any Error>?
        private var sendCode: (@Sendable (String) -> Void)?
        private var openLink: String?
        private var log: [String] = []
        private var cancels = 0

        func pairPenLink(
            _ link: String,
            isCurrent: (@Sendable () -> Bool)?,
            onVerificationCode: @escaping @Sendable (String) -> Void
        ) async throws -> MachineSummary {
            // Like LiveGoatCoreClient.beginPairingAttempt: a superseded attempt never opens a handle.
            guard isCurrent?() ?? true else { throw CancellationError() }
            try await withCheckedThrowingContinuation { continuation in
                lock.withLock {
                    gate = continuation
                    sendCode = onVerificationCode
                    openLink = link
                    log.append("open " + link.suffix(1))
                }
            }
            return MachineSummary(id: "held", name: "Held", transportLabel: "Pen", status: .online, activeThreadCount: 0)
        }

        func cancelActivePenPairing() {
            let continuation = lock.withLock { () -> CheckedContinuation<Void, any Error>? in
                cancels += 1
                guard let open = openLink else { return nil }
                log.append("close " + open.suffix(1))
                openLink = nil
                defer { gate = nil }
                return gate
            }
            continuation?.resume(throwing: CancellationError())
        }

        var holding: Bool { lock.withLock { gate != nil } }
        var wire: [String] { lock.withLock { log } }
        /// Every `cancelActivePenPairing` call, including ones that found no open handle.
        var cancelCalls: Int { lock.withLock { cancels } }

        func code(_ code: String) {
            lock.withLock { sendCode }?(code)
        }

        func release() {
            let continuation = lock.withLock { () -> CheckedContinuation<Void, any Error>? in
                openLink = nil
                defer { gate = nil }
                return gate
            }
            continuation?.resume()
        }
    }

    private let link = "goat2://pair?pen=" + String(repeating: "B", count: 120)
}

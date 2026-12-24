import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 25: what two lanes do together. A thread opens from its saved page first (SlowNet), and a search hit jumps to its
/// message in the thread it opens (I2).
@MainActor
final class Build25CentralIntegrationTests: XCTestCase {
    /// A thread with three saved messages, whose computer has a fourth and has not answered yet.
    private func openedFromItsSavedPage() async throws -> (host: SlowNetHost, screen: ThreadDetailViewModel, load: Task<Void, Never>) {
        let host = try await SlowNetHost()
        host.bridge.savePage("thr-1", LiveGoatCoreClient.stamped(SlowNetHost.page(SlowNetHost.messages(1...3)), at: Date()))
        host.bridge.setLog(SlowNetHost.messages(1...4))
        host.bridge.answersPages = false
        let screen = host.screen()
        let load = Task { await screen.load() }
        await eventually("the saved messages show while the first page is on its way") {
            screen.messages.count == 3 && !host.bridge.newestPages.isEmpty
        }
        return (host, screen, load)
    }

    func testASearchHitNewerThanTheSavedPageWaitsForTheFirstPage() async throws {
        let (host, screen, load) = try await openedFromItsSavedPage()
        let controller = ThreadHistoryJumpController()
        var revealed = false
        controller.start(source: ThreadHistoryJumpSource(viewModel: screen, messageID: "m4")) { revealed = true }
        let failsEarly = Task { await controller.waitForCompletion() }
        for _ in 0..<20 { await Task.yield() }
        XCTAssertEqual(controller.phase, .loading, "the message can still be in the first page")
        host.bridge.answersPages = true
        host.bridge.answerHeldPages()
        await load.value
        await failsEarly.value
        XCTAssertTrue(revealed)
        XCTAssertEqual(controller.phase, .idle)
    }

    func testASearchHitInTheSavedPageDoesNotWait() async throws {
        let (host, screen, load) = try await openedFromItsSavedPage()
        let outcome = await ThreadHistoryJumpLoader.run(ThreadHistoryJumpSource(viewModel: screen, messageID: "m2"), pause: .zero)
        XCTAssertEqual(outcome, .found)
        XCTAssertFalse(screen.opening.isFromHost, "found before the computer answered")
        host.bridge.answersPages = true
        host.bridge.answerHeldPages()
        await load.value
    }
}

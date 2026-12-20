import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// L9 live run: a refresh or load whose request is cancelled is never shown to the person; a real failure still is.
/// RN shows nothing after a send: it never refreshes the thread there (use-thread-composer-state.ts:848-888,
/// threadOutboxDelivery.ts:416-469); updates arrive through the live projection.
@MainActor
final class S8CancelledRefreshTests: XCTestCase {
    private func loaded() async -> (ThreadDetailViewModel, TestGoatCoreClient) {
        let client = TestGoatCoreClient()
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: client)
        await viewModel.load()
        return (viewModel, client)
    }

    func testACancelledRefreshShowsNothing() async {
        let (viewModel, client) = await loaded()
        guard case .loaded = viewModel.loadState else { return XCTFail("not loaded") }
        client.detailLoadError = CancellationError()
        await viewModel.refreshSilently()
        XCTAssertNil(viewModel.sendErrorMessage)
        guard case .loaded = viewModel.loadState else { return XCTFail("a cancelled refresh changed the thread state") }

        client.detailLoadError = URLError(.cancelled)
        await viewModel.refreshSilently()
        XCTAssertNil(viewModel.sendErrorMessage)
    }

    func testARealRefreshFailureIsStillShown() async {
        let (viewModel, client) = await loaded()
        client.detailLoadError = GoatCoreError.rpcFailure(message: "host unreachable")
        await viewModel.refreshSilently()
        XCTAssertEqual(viewModel.sendErrorMessage, "Saved, but failed to refresh thread: host unreachable")
    }

    func testACancelledLoadKeepsTheShownThread() async {
        let (viewModel, client) = await loaded()
        client.detailLoadError = CancellationError()
        await viewModel.load()
        guard case .loaded = viewModel.loadState else {
            return XCTFail("a cancelled load replaced the thread with \(viewModel.loadState)")
        }
        XCTAssertNil(viewModel.sendErrorMessage)
    }
}

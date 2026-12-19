import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// P9O2-09: the keyboard goes away on a feed tap, on a pending card submit and after a send
/// (RN ThreadDetailScreen.tsx:1295-1339, 1366-1369, 1393-1405, 1652, 1660, 1691).
@MainActor
final class S8KeyboardDismissalTests: XCTestCase {
    func testAFeedTapAsksForTheKeyboardToClose() {
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: TestGoatCoreClient())
        viewModel.requestKeyboardDismissal()
        XCTAssertEqual(viewModel.keyboardDismissRequests, 1)
    }

    func testSubmittingAPendingQuestionClosesTheKeyboard() async {
        let viewModel = ThreadDetailViewModel(threadID: "thr-keychain", client: PreviewGoatCoreClient())
        await viewModel.load()
        guard let question = ThreadPendingRequests.questions(in: viewModel.messages).first else {
            return XCTFail("the keychain thread has a pending question")
        }
        let before = viewModel.keyboardDismissRequests
        _ = await viewModel.dismissPendingQuestion(decisionID: question.decisionID)
        XCTAssertGreaterThan(viewModel.keyboardDismissRequests, before)
    }

    func testAnsweringAnApprovalClosesTheKeyboard() async {
        let viewModel = ThreadDetailViewModel(threadID: "thr-keychain", client: PreviewGoatCoreClient())
        await viewModel.load()
        guard let approval = ThreadPendingRequests.approvals(in: viewModel.messages).first else {
            return XCTFail("the keychain thread has a pending approval")
        }
        let before = viewModel.keyboardDismissRequests
        await viewModel.resolveInlineApproval(decisionID: approval.decisionID, action: .approve)
        XCTAssertGreaterThan(viewModel.keyboardDismissRequests, before)
    }
}

import XCTest
@testable import GoatMobileiOSCore

/// #6702 fix-check P1-2: while a question is pending the composer slot is hidden (RN composerSlotHidden,
/// ThreadDetailScreen.tsx:944-947), so nothing may send from it or focus it: no hardware Return, no Tab, no
/// requestComposerFocus ("Use template"). The draft itself is kept for when the question is answered.
@MainActor
final class S8P11HiddenComposerTests: XCTestCase {
    func testApprovalKeepsFeedbackReachableUntilOnlyTheQuestionRemains() async throws {
        let vm = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await vm.load()
        let approval = try XCTUnwrap(ThreadPendingRequests.approvals(in: vm.messages).first)
        XCTAssertTrue(vm.hasOpenUserInputRequest)
        XCTAssertFalse(vm.isComposerSlotHidden)
        XCTAssertTrue(vm.composerPlaceholder.hasPrefix("Decline with"))
        vm.requestComposerFocus()
        XCTAssertNotNil(vm.composerFocusRequest)
        vm.draftText = "keep this draft"
        vm.patchInlineApprovalResolution(decisionID: approval.decisionID, label: "Declined")
        XCTAssertTrue(vm.isComposerSlotHidden)
        XCTAssertFalse(vm.canSendDraft)
        XCTAssertEqual(vm.draftText, "keep this draft")
    }

    func testAHiddenComposerRefusesSendAndIgnoresFocusRequests() async {
        let client = PreviewGoatCoreClient()
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await viewModel.load()
        XCTAssertTrue(viewModel.isComposerSlotHidden, "the scaffold thread has a question without an approval")
        viewModel.draftText = "typed before the question"
        let messages = viewModel.messages.count
        let outbox = viewModel.outboxEntries.count

        XCTAssertFalse(viewModel.canSendDraft, "a hidden composer cannot send")
        let sent = await viewModel.sendDraft()
        XCTAssertFalse(sent, "sendDraft refuses while the slot is hidden (hardware Return, Command-Return)")
        XCTAssertTrue(client.recordedDispatchModes.isEmpty, "nothing was dispatched")
        XCTAssertEqual(viewModel.messages.count, messages)
        XCTAssertEqual(viewModel.outboxEntries.count, outbox, "nothing was queued")
        XCTAssertEqual(viewModel.draftText, "typed before the question", "the draft is kept")

        viewModel.requestComposerFocus()
        XCTAssertNil(viewModel.composerFocusRequest, "a focus request (Use template) is ignored while hidden")
    }

    func testAShownComposerStillFocuses() async {
        let viewModel = ThreadDetailViewModel(
            threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient().settlingPendingQuestions()
        )
        await viewModel.load()
        XCTAssertFalse(viewModel.isComposerSlotHidden)
        viewModel.requestComposerFocus()
        XCTAssertNotNil(viewModel.composerFocusRequest)
    }
}


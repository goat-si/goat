import XCTest
@testable import GoatMobileiOSCore

/// #6702 fix round, coordinator rulings 1 and 2 (RN 41c96f5e9652): a feed tap blurs the composer editor only
/// (`collapseComposer`, ThreadDetailScreen.tsx:1368-1371, ending at the composer text view's resignFirstResponder); with
/// the Find field or the custom-answer field focused it leaves the keyboard open. A tap on non-interactive content of
/// the question card closes the keyboard (PendingUserInputCard.tsx:198-202, keyboardShouldPersistTaps "handled").
@MainActor
final class S8P11ComposerBlurTests: XCTestCase {
    private func source(_ path: String) throws -> String {
        try String(
            contentsOf: URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
                .deletingLastPathComponent().appendingPathComponent(path),
            encoding: .utf8
        )
    }

    func testAFeedTapBlursTheComposerOnlyAndEndsNoOtherEditing() async throws {
        let viewModel = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: PreviewGoatCoreClient())
        let dismissals = viewModel.keyboardDismissRequests
        viewModel.requestComposerBlur()
        XCTAssertEqual(viewModel.composerBlurRequests, 1)
        XCTAssertEqual(viewModel.keyboardDismissRequests, dismissals,
                       "no global end-editing: the Find field and the custom answer keep the keyboard")

        let detail = try source("Sources/Features/Threads/Detail/ThreadDetailView.swift")
        XCTAssertTrue(detail.contains("ThreadFeedTapRecognizer { viewModel.requestComposerBlur() }"), "the feed tap is a composer blur")
        let editor = try source("Sources/Features/Threads/Detail/ComposerTextEditor.swift")
        XCTAssertTrue(editor.contains("blurRequests"), "the composer's text view answers blur requests")
        XCTAssertTrue(editor.contains("if view.isFirstResponder { view.resignFirstResponder() }"),
                      "it resigns only when it holds the focus itself")
        XCTAssertTrue(try source("Sources/Features/Threads/Detail/ThreadComposerBarView.swift").contains("blurRequests: viewModel.composerBlurRequests"))
    }

    // The question card's tap is a behaviour test now: S8P11ComposerSlotIOSTests (fix-check P1-3).

    func testTheGapBetweenCardsIsNotAFeedTap() throws {
        XCTAssertFalse(try source("Sources/Features/Threads/Detail/ThreadComposerColumn.swift").contains(".threadFeedTapArea()"),
                       "the card overlay is not inside RN's feed touch view (ThreadDetailScreen.tsx:1441-1447, 1627-1631)")
    }
}

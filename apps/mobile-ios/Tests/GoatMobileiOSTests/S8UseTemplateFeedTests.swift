import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The feed's Use template focuses the composer at the end of the draft (RN ThreadDetailScreen.tsx:1372-1381).
@MainActor
final class S8UseTemplateFeedTests: XCTestCase {
    func testTheFeedsUseTemplateFocusesTheComposerAtTheEnd() throws {
        let template = try XCTUnwrap(ThreadArtifactTemplate.resolve([
            "artifact_kind": "document",
            "display_name": "Doc",
            "skill_directory": "/skills/doc",
            "skill_name": "artifact-template-doc",
        ]))
        let viewModel = ThreadDetailViewModel(threadID: "thr-1", client: PreviewGoatCoreClient())
        viewModel.draftText = "Hello"
        ThreadFeedScrollView.useTemplateAction(for: viewModel)(template)
        XCTAssertEqual(viewModel.draftText, "Hello Create a document using this $artifact-template-doc about…")
        XCTAssertEqual(viewModel.composerFocusRequest?.selection, .end, "the composer takes focus with the cursor at the end")
    }
}

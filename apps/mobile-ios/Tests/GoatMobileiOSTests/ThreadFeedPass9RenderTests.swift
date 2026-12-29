import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for PDF and audio in the feed, Light and Dark; set THREAD_FEED_EVIDENCE_DIR to write PNGs. `PDFView`
/// cannot draw headless, so the PDF page is not rendered here.
@MainActor
final class ThreadFeedPass9RenderTests: XCTestCase, ThreadFeedEvidenceRendering {
    /// The viewer header over the Files lane's audio preview, loaded from the demo client.
    func testAudioPageInTheViewer() async throws {
        let url = try await PreviewGoatCoreClient().loadWorkspaceMedia(threadID: "thr-ios-scaffold", path: "media/standup.m4a")
        let item = ThreadMediaItem(id: 0, title: "Stand-up", source: .workspace(path: "media/standup.m4a"), kind: .audio)
        try write("viewer-audio-page", height: 420) {
            ZStack(alignment: .top) {
                Color.black
                FileAudioPreview(url: url, onRetry: {}).padding(.top, 56)
                ThreadMediaViewerHeader(items: [item], index: 0, url: url, onClose: {})
            }
        }
    }

    /// Live run: after Submit the card stays locked and shows what was sent until the request resolves.
    func testAnsweredQuestionStaysSelectedWhileItWaits() async throws {
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        await viewModel.load()
        let single = try XCTUnwrap(ThreadPendingRequests.questions(in: viewModel.messages).first)
        let chosen = try XCTUnwrap(single.questions[0].options.first?.submitValue)
        try write("answered-question-locked") {
            ThreadPendingQuestionCard(
                request: single, isCollapsed: .constant(false), isResponding: true,
                drafts: .constant([single.questions[0].id: ThreadUserInputDraftAnswer(selectedOptionValues: [chosen])]),
                onSubmit: { _ in }, onDismiss: {}
            )
            .padding(16)
        }
    }
}

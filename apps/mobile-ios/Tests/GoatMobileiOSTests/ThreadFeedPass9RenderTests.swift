import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for PDF and audio in the feed, Light and Dark; set THREAD_FEED_EVIDENCE_DIR to write PNGs. `PDFView`
/// cannot draw headless, so the PDF page is not rendered here.
@MainActor
final class ThreadFeedPass9RenderTests: XCTestCase {
    private func write<V: View>(_ name: String, height: CGFloat? = nil, _ content: () -> V) throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let view = content()
                .frame(width: 393, height: height, alignment: .topLeading)
                .fixedSize(horizontal: false, vertical: height == nil)
                .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .environment(\.threadFeedStaticRendering, true)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 3
            let image = try XCTUnwrap(renderer.cgImage, "\(name) \(suffix)")
            XCTAssertGreaterThan(image.height, 150)
            if let dir = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] {
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-\(name)-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }
    }

    /// Embedded PDF, audio and video files draw as rows that open the viewer; prose PDF and audio links are live links.
    func testFileRowsAndLinks() throws {
        try write("pdf-audio-file-rows") {
            ThreadMarkdownRendererView(markdown: """
            The [release notes](https://x.dev/notes.pdf) and the [stand-up](media/standup.m4a) are below.

            ![Release notes](docs/release-notes.pdf)
            ![Stand-up](media/standup.m4a)
            ![Demo](media/demo.mp4)
            """)
            .environment(\.threadWorkspaceMediaLoader, { path in URL(fileURLWithPath: "/tmp/\(path)") })
            .padding(16)
        }
    }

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

    /// P9O2-04: direct document, SVG and CSV links are live links; embedded ones are rows that open the viewer.
    func testDocumentAndSVGRowsAndLinks() throws {
        try write("documents-svg-file-rows") {
            ThreadMarkdownRendererView(markdown: """
            ## Budget in [budget.xlsx](https://x.dev/files/budget.xlsx)

            The [weekly numbers](https://x.dev/files/weekly.csv), the [memo](https://x.dev/files/memo.docx) and the \
            [logo](https://x.dev/brand/logo.svg) open in the app; the [clip](https://x.dev/clip.mkv) has no player.

            ![Weekly numbers](https://x.dev/files/weekly.csv)
            ![Logo](https://x.dev/brand/logo.svg)
            ![Memo](https://x.dev/files/memo.docx)
            """)
            .padding(16)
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

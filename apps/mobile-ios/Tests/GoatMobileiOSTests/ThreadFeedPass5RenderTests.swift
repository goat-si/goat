import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence renders for parity pass 5 on the thread feed (P5A1-01, P5B1-04). Each case renders in Light and Dark
/// and checks the frame is populated; set THREAD_FEED_EVIDENCE_DIR to also write the PNGs.
@MainActor
final class ThreadFeedPass5RenderTests: XCTestCase {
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

    /// P5A1-01: a settled turn with work and no messages draws its work log; the empty placeholder stays away.
    func testWorkWithoutMessagesShowsTheFeed() throws {
        let at = Date(timeIntervalSince1970: 1_800_000_000)
        func tool(_ id: String, _ seconds: Double, _ call: String) -> ThreadFeedSourceEntry {
            .activity(ThreadFeedActivity(
                id: id, createdAt: at.addingTimeInterval(seconds), runID: "r1", kind: .commandExecution, lifecycle: .completed,
                action: .command, label: "Ran \(call)", callText: call, detail: "ok"
            ))
        }
        let source = ThreadFeedSource(
            entries: [tool("t1", 1, "git status --short"), tool("t2", 4, "swift test --filter Suspension")],
            latestRun: ThreadFeedRun(runID: "r1", status: .completed, startedAt: at, completedAt: at.addingTimeInterval(6), turnEnded: true)
        )
        let rows = ThreadFeedPresenter.rows(for: source, disclosure: ThreadFeedDisclosure())
        XCTAssertFalse(rows.isEmpty)
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        try write("work-without-messages") {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(rows) { row in
                    ThreadFeedRowView(row: row, viewModel: model, disclose: { $0() }, onOpenThread: nil, onOpenTurnDiff: nil)
                }
            }
            .padding(16)
        }
    }

    /// P5B1-04: with no workspace-media loader a workspace image draws its alt text, without a tap.
    func testWorkspaceImageWithoutALoaderShowsItsAltText() throws {
        try write("workspace-image-without-loader") {
            ThreadMarkdownRendererView(markdown: "The build matrix after the fix:\n\n![Build matrix](docs/build-matrix.png)")
                .padding(16)
        }
    }

    /// P5B1-04/05: the media viewer over a workspace image loaded through the client, second of the message's three images
    /// (they sit in different paragraphs). The paged viewer cannot draw headless (ImageRenderer cannot host its TabView), so
    /// this composes its header over the loaded page.
    func testMediaViewerHeaderOverALoadedWorkspaceImage() async throws {
        let client = PreviewGoatCoreClient()
        let url = try await client.loadWorkspaceMedia(threadID: "thr-ios-scaffold", path: "docs/build-matrix.png")
        let source = try XCTUnwrap(CGImageSourceCreateWithURL(url as CFURL, nil))
        let page = try XCTUnwrap(CGImageSourceCreateImageAtIndex(source, 0, nil))
        let message = "![Before](docs/before.png)\n\nAfter the fix:\n\n![Build matrix](docs/build-matrix.png)\n\n![Logs](https://example.com/logs.png)"
        let group = ThreadMarkdownImage.all(in: message)
        let gallery = try XCTUnwrap(ThreadMediaItem.viewerGallery(selected: group[1], group: group, canLoadWorkspace: true))
        XCTAssertEqual(gallery.items.count, 3)
        try write("media-viewer-workspace-image", height: 520) {
            ZStack(alignment: .top) {
                Color.black
                Image(decorative: page, scale: 1).resizable().scaledToFit().frame(maxHeight: .infinity)
                ThreadMediaViewerHeader(items: gallery.items, index: gallery.index, url: url, onClose: {})
            }
        }
    }
}

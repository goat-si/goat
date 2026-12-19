import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence renders for parity pass 6 (P6G2-10/11/12), Light and Dark; set THREAD_FEED_EVIDENCE_DIR to write PNGs.
@MainActor
final class ThreadMediaPass6RenderTests: XCTestCase {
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

    /// P6G2-10: a PDF and an audio link stay plain text beside a file link the file screen opens.
    func testPDFAndAudioLinksStayText() throws {
        try write("pdf-audio-links-in-prose") {
            ThreadMarkdownRendererView(markdown: "The [build report](docs/build-report.pdf) and the [voice note](media/standup.m4a) sit next to [the notes](docs/notes.md).")
                .environment(\.goatOpenFeedFile, { _, _ in })
                .environment(\.threadWorkspaceMediaLoader, { _ in URL(fileURLWithPath: "/tmp/x.png") })
                .padding(16)
        }
    }

    /// P6G2-11: the viewer header with the source caption, and the actions a workspace image offers, drawn as a list (the
    /// menu itself cannot render headless).
    func testViewerCaptionAndWorkspaceImageActions() async throws {
        let client = PreviewGoatCoreClient()
        let url = try await client.loadWorkspaceMedia(threadID: "thr-ios-scaffold", path: "docs/build-matrix.png")
        let source = try XCTUnwrap(CGImageSourceCreateWithURL(url as CFURL, nil))
        let page = try XCTUnwrap(CGImageSourceCreateImageAtIndex(source, 0, nil))
        let item = ThreadMediaItem(id: 0, title: "Build matrix", source: .workspace(path: "docs/build-matrix.png"), kind: .image)
        let context = ThreadMediaContext(workspaceRoot: "/Users/jun/Developer/goat", openFile: { _, _ in })
        try write("media-viewer-caption-and-actions", height: 640) {
            ZStack(alignment: .top) {
                Color.black
                Image(decorative: page, scale: 1).resizable().scaledToFit().frame(maxHeight: .infinity)
                VStack(alignment: .trailing, spacing: 12) {
                    ThreadMediaViewerHeader(items: [item], index: 0, url: url, context: context, onClose: {})
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(item.actions(workspaceRoot: context.workspaceRoot, canOpenFile: true).enumerated()), id: \.offset) { _, action in
                            Label(action.title, systemImage: action.systemImage)
                                .font(.body)
                                .foregroundStyle(.black)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.horizontal, 16)
                                .padding(.vertical, 11)
                        }
                    }
                    .frame(width: 250)
                    .background(RoundedRectangle(cornerRadius: 14).fill(Color(white: 0.95)))
                    .padding(.trailing, 12)
                }
            }
        }
    }

    /// P6G2-12: an exported Mermaid diagram's header has no source caption.
    func testMermaidViewerHeaderHasNoCaption() throws {
        let item = ThreadMediaItem(id: 0, title: "Mermaid diagram", source: .localExport(URL(fileURLWithPath: "/tmp/Mermaid diagram.png")), kind: .image)
        try write("mermaid-viewer-header", height: 200) {
            ZStack(alignment: .top) {
                Color.black
                ThreadMediaViewerHeader(items: [item], index: 0, url: nil, onClose: {})
            }
        }
    }
}

import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for P8A2-01 and L8-01, Light and Dark; set THREAD_FEED_EVIDENCE_DIR to write PNGs.
@MainActor
final class ThreadFeedPass8RenderTests: XCTestCase {
    private func write<V: View>(_ name: String, _ content: () -> V) throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let view = content()
                .frame(width: 393, alignment: .topLeading)
                .fixedSize(horizontal: false, vertical: true)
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

    /// P8A2-01: the PDF, audio and spreadsheet links read as text (no viewer yet), the image and the page stay links.
    func testWebMediaLinksInProse() throws {
        try write("web-media-links") {
            ThreadMarkdownRendererView(markdown: """
            The [release notes](https://x.dev/notes.pdf), the [stand-up](https://x.dev/standup.m4a) and the \
            [budget](https://x.dev/budget.xlsx) are attached; the [screenshot](https://x.dev/shot.png) and the \
            [docs page](https://x.dev/docs/start) open as before.
            """)
            .padding(16)
        }
    }
}

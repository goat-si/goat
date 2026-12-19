import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence renders for P5B1-07 and P5B1-08, Light and Dark; set THREAD_FEED_EVIDENCE_DIR to write PNGs.
@MainActor
final class ThreadFeedPass7RenderTests: XCTestCase {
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

    /// P5B1-07: a failed thumbnail offers a retry, then shows that it is retrying.
    func testFailedImageOffersRetry() throws {
        try write("image-tap-to-retry") {
            VStack(alignment: .leading, spacing: 12) {
                ThreadMarkdownRendererView(markdown: "The build matrix after the fix:")
                ThreadMarkdownImageUnavailableView(retrying: false)
                ThreadMarkdownImageUnavailableView(retrying: true)
            }
            .padding(16)
        }
    }

    /// P5B1-08: the long-press menu of a paragraph with a file link and a thread link, drawn as a list (a context menu cannot
    /// render headless).
    func testLinkMenusOfAParagraph() throws {
        let prose = "Read [the notes](docs/notes.md:12) and the [release thread](goat-thread://v1/thr_release)."
        let menus = ThreadFeedLinkMenu.menus(in: InlineMarkdownParser.parse(prose), workspaceRoot: "/Users/jun/Developer/goat", canOpenFile: true)
        XCTAssertEqual(menus.count, 2)
        try write("link-long-press-menu", height: 520) {
            VStack(alignment: .leading, spacing: 16) {
                ThreadMarkdownRendererView(markdown: prose)
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(menus) { menu in
                        Text(menu.title)
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .padding(.horizontal, 16)
                            .padding(.top, 10)
                            .padding(.bottom, 4)
                        ForEach(Array(menu.actions.enumerated()), id: \.offset) { _, action in
                            Label(action.title, systemImage: action.systemImage)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.horizontal, 16)
                                .padding(.vertical, 10)
                        }
                    }
                }
                .frame(width: 280)
                .background(RoundedRectangle(cornerRadius: 14).fill(Color.gray.opacity(0.15)))
            }
            .padding(16)
        }
    }
}

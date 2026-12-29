import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Draws thread feed content in Light and Dark and checks that each frame is populated. Set THREAD_FEED_EVIDENCE_DIR to
/// also write the PNGs.
@MainActor
protocol ThreadFeedEvidenceRendering: XCTestCase {}

extension ThreadFeedEvidenceRendering {
    func write<V: View>(_ name: String, height: CGFloat? = nil, file: StaticString = #filePath, line: UInt = #line, _ content: () -> V) throws {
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
            let image = try XCTUnwrap(renderer.cgImage, "\(name) \(suffix)", file: file, line: line)
            XCTAssertGreaterThan(image.height, 150, file: file, line: line)
            if let dir = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] {
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-\(name)-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil), file: file, line: line)
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination), file: file, line: line)
            }
        }
    }
}

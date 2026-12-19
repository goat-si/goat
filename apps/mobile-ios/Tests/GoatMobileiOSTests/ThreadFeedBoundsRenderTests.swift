import CoreGraphics
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// P18B-06: with the keyboard up and a pending card, the feed's room can be shorter than its empty or loading
/// placeholder. In RN those states sit inside the feed's list, which clips them; natively they must not draw outside
/// the feed's room, over the card title below or the header above.
@MainActor
final class ThreadFeedBoundsRenderTests: XCTestCase {
    func testAPlaceholderInAShortFeedDrawsNothingOutsideIt() throws {
        let palette = GoatColorPalette.resolved(for: .light)
        let feedHeight: CGFloat = 20, below: CGFloat = 120, above: CGFloat = 120
        let view = VStack(spacing: 0) {
            Color.clear.frame(height: above)
            ThreadFeedNonScrollingContent {
                ThreadFeedPlaceholderView(title: ThreadFeedPlaceholderView.empty.title, detail: ThreadFeedPlaceholderView.empty.detail)
            }
            .frame(height: feedHeight)
            Color.clear.frame(height: below)
        }
        .frame(width: 393)
        .background(Color.white)
        .environment(\.goatPalette, palette)
        .environment(\.colorScheme, .light)

        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        let image = try XCTUnwrap(renderer.cgImage)
        let scale = CGFloat(image.height) / (above + feedHeight + below)
        let top = Int((above - 1) * scale), bottom = Int((above + feedHeight + 1) * scale)
        XCTAssertEqual(inkRows(image, rows: 0..<top), 0, "The placeholder draws above the feed's room")
        XCTAssertEqual(inkRows(image, rows: bottom..<image.height), 0, "The placeholder draws below the feed's room")
    }

    /// Rows in `rows` holding a pixel darker than near-white.
    private func inkRows(_ image: CGImage, rows: Range<Int>) -> Int {
        let width = image.width, height = image.height
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        let context = CGContext(
            data: &pixels, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        )!
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        var count = 0
        for row in rows where row >= 0 && row < height {
            // CGContext rows start at the bottom; image rows start at the top.
            let base = (height - 1 - row) * width * 4
            for x in 0..<width {
                let i = base + x * 4
                if Int(pixels[i]) + Int(pixels[i + 1]) + Int(pixels[i + 2]) < 3 * 230 { count += 1; break }
            }
        }
        return count
    }
}

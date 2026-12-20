import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadMcpAppRenderTests: XCTestCase {
    func testInlinePlaceholdersAndConfirmations() throws {
        try ThreadMcpAppRenderFixtures.writeAll()
    }
}

@MainActor
private enum ThreadMcpAppRenderFixtures {
    static func writeAll() throws {
        for (name, message, reload) in [
            ("loading", "Loading app…", false),
            ("navigated", "The Preview app left its page and was stopped", true),
            ("failed", "Unable to load the Preview app", true),
        ] {
            try write(name) { ThreadMcpAppPlaceholder(message: message, reload: reload ? {} : nil) }
        }
        try write("paused") { ThreadMcpAppPausedCard(server: "Preview", restore: {}) }
        try write("closed") { ThreadMcpAppClosedCard(server: "Preview", reopen: {}) }
        for (name, title, detail, action) in [
            ("tool", "Allow Preview to run Update status?", "{\n  \"status\" : \"Ready\"\n}", "Allow"),
            ("link", "Open a link from Preview?", "https://example.test/", "Open"),
            ("message", "Send this message from Preview?", "Please review this.", "Send"),
            ("download", "Save a file from Preview?", "report.txt", "Save"),
        ] {
            let confirmation = ThreadMcpAppConfirmation(title: title, detail: detail, action: action)
            try write(name) { ThreadMcpAppConfirmationView(confirmation: confirmation, answer: { _ in }) }
        }
    }

    private static func write<V: View>(_ name: String, @ViewBuilder content: () -> V) throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let view = content().frame(width: 393, height: 260)
                .environment(\.goatPalette, palette).environment(\.colorScheme, scheme)
                .environment(\.threadFeedStaticRendering, true)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 3
            let image = try XCTUnwrap(renderer.cgImage, "\(name) \(suffix)")
            XCTAssertGreaterThan(image.width, 100)
            XCTAssertGreaterThan(image.height, 100)
            if let directory = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] {
                let url = URL(fileURLWithPath: directory).appendingPathComponent("headless-mcp-\(name)-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }
    }
}

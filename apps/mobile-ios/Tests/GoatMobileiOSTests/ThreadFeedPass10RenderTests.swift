import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for P10CD-05, Light and Dark: messages from the typed feed whose items carry no dates still show their
/// footer times. Set THREAD_FEED_EVIDENCE_DIR to write PNGs.
@MainActor
final class ThreadFeedPass10RenderTests: XCTestCase {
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

    func testTypedFeedMessagesShowTheirTimes() throws {
        let today = Calendar.current.startOfDay(for: Date()).addingTimeInterval(9 * 3600 + 41 * 60)
        func item(_ id: String, _ role: ThreadMessageRole, _ body: String) -> ThreadMessageItem {
            ThreadMessageItem(id: id, role: role, authorLabel: role == .user ? "You" : "GOAT", body: body, timestampLabel: "", isStreaming: false)
        }
        let user = item("u1", .user, "Why does the feed open partway up?")
        let reply = item("a1", .assistant, "It scrolled once to the last message, which the work log folds. It now lands at the newest row.")
        let feed = ThreadFeedSource(
            entries: [
                .message(ThreadFeedMessage(item: user, runID: "r1", createdAt: today)),
                .message(ThreadFeedMessage(item: reply, runID: "r1", phase: .finalAnswer, createdAt: today.addingTimeInterval(30), updatedAt: today.addingTimeInterval(95))),
            ],
            latestRun: ThreadFeedRun(runID: "r1", status: .completed, startedAt: today, completedAt: today.addingTimeInterval(95), turnEnded: true)
        )
        let resolved = ThreadFeedSourceResolver.resolve(feed: feed, messages: [user, reply], isStreamingActive: false)
        let rows = ThreadFeedPresenter.rows(for: resolved.source, disclosure: ThreadFeedDisclosure())
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        try write("typed-feed-message-times") {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(rows) { row in
                    ThreadFeedRowView(row: row, viewModel: model, disclose: { $0() }, onOpenThread: nil, onOpenTurnDiff: nil)
                }
            }
            .padding(16)
        }
    }
}

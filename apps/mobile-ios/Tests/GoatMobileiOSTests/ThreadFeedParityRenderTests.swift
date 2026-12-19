import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence renders for parity pass 4 on the thread feed (P4-LEAD-01, P4S5-01..04). Each case renders in
/// Light and Dark and checks the frame is populated; set THREAD_FEED_EVIDENCE_DIR to also write the PNGs.
@MainActor
final class ThreadFeedParityRenderTests: XCTestCase {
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

    func testEmptyThreadPlaceholder() throws {
        let empty = ThreadFeedPlaceholderView.empty
        try write("empty-thread", height: 420) {
            ThreadFeedPlaceholderView(title: empty.title, detail: empty.detail)
        }
    }

    private let longReply = (1...6).map { "Paragraph \($0): the suspension policy now drains the WAL before the app leaves the foreground, so a quiet relaunch finds no open handles and no checkpoint to replay." }
        .joined(separator: "\n\n")

    func testFoldedTurnKeepsASentMessageAndTheLongReplyOffersRead() async throws {
        let at = Date(timeIntervalSince1970: 1_800_000_000)
        func tool(_ id: String, _ seconds: Double) -> ThreadFeedSourceEntry {
            .activity(ThreadFeedActivity(
                id: id, createdAt: at.addingTimeInterval(seconds), runID: "r1", kind: .commandExecution, lifecycle: .completed,
                action: .command, label: "Ran swift test", callText: "swift test --filter Suspension", detail: "ok"
            ))
        }
        let entries: [ThreadFeedSourceEntry] = [
            .message(ThreadFeedMessage(
                item: ThreadMessageItem(id: "u1", role: .user, authorLabel: "You", body: "Verify the WAL quiesce.", timestampLabel: "12:41", isStreaming: false),
                runID: "r1", createdAt: at
            )),
            tool("t1", 4),
            .item(ThreadFeedRetainedItem(id: "sent-1", createdAt: at.addingTimeInterval(20), runID: "r1",
                                         content: .sentMessage(text: "Posted the quiesce result to **#ios-release**."))),
            tool("t2", 30),
            .message(ThreadFeedMessage(
                item: ThreadMessageItem(id: "a1", role: .assistant, authorLabel: "GOAT", body: longReply, timestampLabel: "12:42", isStreaming: false),
                runID: "r1", createdAt: at.addingTimeInterval(41),
                checkpoint: ThreadFeedCheckpoint(runID: "r1", fileCount: 2, additions: 6, deletions: 2)
            )),
        ]
        let source = ThreadFeedSource(
            entries: entries,
            latestRun: ThreadFeedRun(runID: "r1", status: .completed, startedAt: at, completedAt: at.addingTimeInterval(41), turnEnded: true)
        )
        let rows = ThreadFeedPresenter.rows(for: source, disclosure: ThreadFeedDisclosure())
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        try write("folded-turn-sent-message-and-read") {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(rows) { row in
                    // No review screen is registered in this render, so the diff stat draws without its chevron.
                    ThreadFeedRowView(row: row, viewModel: model, disclose: { $0() }, onOpenThread: nil, onOpenTurnDiff: nil)
                }
            }
            .padding(16)
        }
    }

    func testResponseReader() throws {
        try write("response-reader", height: 760) {
            ThreadResponseReaderView(text: "## Verification summary\n\n" + longReply)
        }
    }

    /// U3-28 / U3-29: the live visual card always shows Expand; its error banner sits under the card.
    /// The web view itself draws blank in headless renders.
    func testLiveVisualCardWithExpandAndErrorBanner() throws {
        try write("live-visual-expand-and-error") {
            VStack(alignment: .leading, spacing: 6) {
                LiveHtmlWebView(fragment: "<p>Build matrix</p>", title: "Build matrix", slotID: "evidence-live-visual", minHeight: 120, maxHeight: 120)
                LiveHtmlErrorBanner(message: "ReferenceError: chart is not defined", onFix: { _ in }, onDismiss: {})
            }
            .padding(16)
        }
    }
}

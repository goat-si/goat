import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence, Light and Dark: a settled turn with an answered question as one row. Set THREAD_FEED_EVIDENCE_DIR.
@MainActor
final class ThreadFeedPass11RenderTests: XCTestCase {
    func testAnsweredQuestionRow() throws {
        let at = Date(timeIntervalSince1970: 1_800_000_000)
        let user = ThreadMessageItem(id: "u1", role: .user, authorLabel: "You", body: "Pick the release channel", timestampLabel: "",
                                     isStreaming: false, createdAt: at, updatedAt: at)
        let reply = ThreadMessageItem(id: "a1", role: .assistant, authorLabel: "GOAT", body: "Compact it is. The Threads tab now uses the compact layout.",
                                      timestampLabel: "", isStreaming: false, createdAt: at.addingTimeInterval(8), updatedAt: at.addingTimeInterval(9))
        let source = ThreadFeedSource(
            entries: [
                .message(ThreadFeedMessage(item: user, runID: "r1", createdAt: at)),
                .activity(ThreadFeedActivity(
                    id: "q1", createdAt: at.addingTimeInterval(5), runID: "r1", kind: .userInputRequest, lifecycle: .completed,
                    action: .other, label: "Which layout should be used?", questionAnswer: "Compact"
                )),
                .message(ThreadFeedMessage(item: reply, runID: "r1", phase: .finalAnswer, createdAt: at.addingTimeInterval(8), updatedAt: at.addingTimeInterval(9))),
            ],
            latestRun: ThreadFeedRun(runID: "r1", status: .completed, startedAt: at, completedAt: at.addingTimeInterval(9), turnEnded: true)
        )
        let rows = ThreadFeedPresenter.rows(for: source, disclosure: ThreadFeedDisclosure())
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let view = VStack(alignment: .leading, spacing: 0) {
                ForEach(rows) { row in
                    ThreadFeedRowView(row: row, viewModel: model, disclose: { $0() }, onOpenThread: nil, onOpenTurnDiff: nil)
                }
            }
            .padding(16)
            .frame(width: 393, alignment: .topLeading)
            .fixedSize(horizontal: false, vertical: true)
            .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.threadFeedStaticRendering, true)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 3
            let image = try XCTUnwrap(renderer.cgImage)
            XCTAssertGreaterThan(image.height, 150)
            if let dir = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] {
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-answered-question-row-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }
    }
}

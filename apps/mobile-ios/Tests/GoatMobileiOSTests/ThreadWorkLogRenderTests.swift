import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless renders of the rebuilt work log for pull request evidence. Each case renders in Light and Dark and
/// checks the frame is populated; set THREAD_FEED_EVIDENCE_DIR to also write the PNGs.
@MainActor
final class ThreadWorkLogRenderTests: XCTestCase {
    private func viewModel(
        endsOnLiveThought: Bool = false,
        disclosure: (ThreadFeedState) -> Void = { _ in }
    ) async -> (ThreadDetailViewModel, ThreadDetailSnapshot) {
        var messages = PreviewGoatCoreFixtures.sampleMessagesByThreadID
        if endsOnLiveThought {
            // Without the streaming reply the running turn ends on its live thought.
            messages["thr-ios-scaffold"] = messages["thr-ios-scaffold"]?.filter { $0.id != "msg-3" }
        }
        let client = PreviewGoatCoreClient(snapshot: TestGoatCoreClient.sampleSnapshot, page2Threads: [], messagesByThreadID: messages)
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: client)
        await model.load()
        disclosure(model.feedState)
        guard case .loaded(let detail) = model.loadState else { fatalError("preview thread did not load") }
        return (model, detail)
    }

    private func render(_ name: String, model: ThreadDetailViewModel, detail: ThreadDetailSnapshot, rows: (([ThreadFeedRow]) -> [ThreadFeedRow])? = nil) throws {
        let resolved = ThreadFeedSourceResolver.resolve(feed: detail.feed, messages: detail.messages, isStreamingActive: detail.isStreamingActive)
        let allRows = model.feedState.rows(for: resolved)
        let shown = rows?(allRows) ?? allRows
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let content = VStack(alignment: .leading, spacing: 0) {
                ForEach(shown) { row in
                    ThreadFeedRowView(row: row, viewModel: model, disclose: { $0() }, onOpenThread: { _ in }, onOpenTurnDiff: { _ in })
                }
            }
            .padding(16)
            .frame(width: 393, alignment: .topLeading)
            // The feed's LazyVStack sizes each row at its ideal height. Without this the renderer shares one height
            // budget across the rows, the 256pt group box takes slack and a reply paragraph is cut to one line.
            .fixedSize(horizontal: false, vertical: true)
            .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.threadFeedStaticRendering, true)
            let renderer = ImageRenderer(content: content)
            renderer.scale = 3
            let image = try XCTUnwrap(renderer.cgImage, "\(name) \(suffix) did not render")
            XCTAssertEqual(image.width, 393 * 3)
            XCTAssertGreaterThan(image.height, 120)
            if let dir = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] {
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-\(name)-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }
    }

    func testCollapsedSettledTurnAndRunningTurn() async throws {
        let (model, detail) = await viewModel()
        try render("feed-collapsed-and-running", model: model, detail: detail)
    }

    func testRunningTurnEndingOnLiveThought() async throws {
        let (model, detail) = await viewModel(endsOnLiveThought: true)
        try render("feed-running-live-thought", model: model, detail: detail) { rows in
            Array(rows.drop { row in
                if case .message(let message) = row { return message.id != "msg-1b" }
                return true
            })
        }
    }

    func testSettledTurnOpenedWithEditDetails() async throws {
        let (model, detail) = await viewModel { state in
            state.toggleRunFold("run-1")
            state.toggleWorkGroup("work-group:r1-think")
            state.toggleWorkRow("r1-edit", standInGroupID: nil)
        }
        try render("feed-turn-expanded", model: model, detail: detail) { rows in
            Array(rows.prefix { row in
                if case .message(let message) = row { return message.id != "msg-1b" }
                return true
            })
        }
    }

    func testRunningTurnWithFailedCallAndSubagentsOpened() async throws {
        let (model, detail) = await viewModel { state in
            state.toggleWorkRow("subagents:r2-sub-a", standInGroupID: nil)
            state.toggleWorkGroup("work-group:r2-boot")
            state.toggleWorkRow("r2-pair", standInGroupID: nil)
        }
        try render("feed-running-failed-subagents", model: model, detail: detail) { rows in
            Array(rows.drop { row in
                if case .message(let message) = row { return message.id != "msg-1b" }
                return true
            })
        }
    }
}


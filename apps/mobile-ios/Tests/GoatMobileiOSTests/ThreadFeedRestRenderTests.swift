import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless renders for PR evidence (TICKET-10, TICKET-11, TICKET-12); set THREAD_FEED_EVIDENCE_DIR to write PNGs.
@MainActor
final class ThreadFeedRestRenderTests: XCTestCase {
    private func write<V: View>(_ name: String, _ content: @escaping (GoatColorPalette) -> V) throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let view = content(palette)
                .padding(16)
                .frame(width: 393, alignment: .topLeading)
                // The feed's LazyVStack sizes each row at its ideal height.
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

    func testPendingApprovalAndQuestionCards() async throws {
        // The keychain demo thread holds an approval and a two-question request (one multi-select, values apart from labels).
        let keychainVM = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await keychainVM.load()
        XCTAssertEqual(ThreadPendingRequests.approvals(in: keychainVM.messages).count, 1)
        let request = try XCTUnwrap(ThreadPendingRequests.questions(in: keychainVM.messages).first)
        XCTAssertEqual(request.questions.map(\.id), ["scope", "timing"])
        let scope = request.questions[0]
        var drafts: [String: ThreadUserInputDraftAnswer] = [:]
        drafts["scope"] = ThreadUserInputDraft.toggling("app", in: scope, draft: nil)
        drafts["scope"] = ThreadUserInputDraft.toggling("widget", in: scope, draft: drafts["scope"])
        keychainVM.pendingQuestionDrafts[request.decisionID] = drafts
        try write("pending-approval-and-questions") { _ in
            ThreadPendingRequestsView(viewModel: keychainVM)
        }
        // The single-question request on the scaffold thread, collapsed to its bar.
        let scaffoldVM = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        await scaffoldVM.load()
        let single = try XCTUnwrap(ThreadPendingRequests.questions(in: scaffoldVM.messages).first)
        try write("pending-question-single-and-collapsed") { _ in
            VStack(spacing: 12) {
                ThreadPendingQuestionCard(
                    request: single, isCollapsed: .constant(false), isResponding: false,
                    drafts: .constant([single.questions[0].id: ThreadUserInputDraftAnswer(selectedOptionValues: ["Grouped by project"])]),
                    onSubmit: { _ in }, onDismiss: {}
                )
                ThreadPendingQuestionCard(
                    request: request, isCollapsed: .constant(true), isResponding: false,
                    drafts: .constant([:]), onSubmit: { _ in }, onDismiss: {}
                )
            }
        }
    }

    func testRichFencesAndArtifactChip() throws {
        let tick = "\u{60}\u{60}\u{60}"
        let markdown = """
        Weekly build times:

        \(tick)chart-json
        {"type":"bar","title":"Build minutes","data":[{"label":"Mon","value":12},{"label":"Tue","value":9},{"label":"Wed","value":14}],"x":"label","y":"value"}
        \(tick)

        \(tick)mermaid
        graph TD
          A[Prompt] --> B[Work log]
          B --> C[Reply]
        \(tick)

        \(tick)live-html title="Build matrix"
        <table><tr><th>Target</th><th>Status</th></tr><tr><td>iOS</td><td>green</td></tr></table>
        \(tick)

        \(tick)html
        <b>stays code</b>
        \(tick)
        """
        try write("rich-fences-and-artifact-chip") { _ in
            VStack(alignment: .leading, spacing: 12) {
                ThreadMarkdownRendererView(markdown: markdown)
                TurnArtifactCardsStackView(
                    items: [GoatTurnArtifactItem(artifactId: "art_suspension_plan", title: "Suspension cutover plan")],
                    onOpen: { _ in }
                )
            }
        }
    }
}


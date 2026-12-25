#if canImport(AppKit) && !canImport(UIKit)
import AppKit
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 32: a piece of a reply builds only the reply again, also in the first chat an app opens. SwiftUI did not compare rows there.
@MainActor
final class Build32BotFirstChatTests: XCTestCase {
    func testAPieceOfAReplyBuildsOnlyTheReply() async throws {
        for chat in 1...2 {
            let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService()), start = GoatBotFullFixtures.referenceDate
            model.briefing = nil
            model.approvals = []
            model.replaceRows((0..<12).map { index in
                GoatBotChatRow(id: "r\(index)", kind: index.isMultiple(of: 2) ? .user : .bot, text: "Text \(index)", createdAt: start.addingTimeInterval(Double(index) * 60))
            })
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 393, height: 852), styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = NSHostingView(rootView: GoatBotChatView(viewModel: model).environment(\.goatPalette, .light))
            window.orderFront(nil)
            defer { window.close() }
            // discipline-allow: test-fixed-sleep real AppKit layout; no child process or deadline
            try await Task.sleep(for: .seconds(1))
            model.apply(.insertRow(GoatBotChatRow(id: "live", kind: .bot, text: "Hello", createdAt: start.addingTimeInterval(9_000), isStreaming: true)))
            // discipline-allow: test-fixed-sleep real AppKit layout; no child process or deadline
            try await Task.sleep(for: .seconds(0.6))
            var built: [String: Int] = [:]
            GoatBotFeedRowActions.onBuild = { built[$0, default: 0] += 1 }
            defer { GoatBotFeedRowActions.onBuild = nil }
            for piece in 0..<10 {
                model.apply(.appendText(rowID: "live", offset: 5 + piece * 11, text: " more words"))
                // discipline-allow: test-fixed-sleep real AppKit layout; no child process or deadline
                try await Task.sleep(for: .seconds(0.03))
            }
            XCTAssertGreaterThan(built["text:live"] ?? 0, 0, "chat \(chat)")
            XCTAssertEqual(built.filter { !$0.key.hasSuffix(":live") }, [:], "chat \(chat)")
        }
    }
}
#endif

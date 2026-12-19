import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#endif

/// Walk 3: with the keyboard up an iPhone leaves about 440 pt above it. The GOAT Bot screen must fit there with its
/// composer, or SwiftUI shifts the whole screen up and the keyboard covers the composer and the / tray.
@MainActor
final class GoatBotKeyboardFitTests: XCTestCase {
    #if canImport(AppKit)
    private func fittingHeight(_ viewModel: GoatBotFullViewModel, in height: CGFloat) -> CGFloat {
        let host = NSHostingController(rootView: GoatBotChatView(viewModel: viewModel).environment(\.goatPalette, .light))
        return host.sizeThatFits(in: CGSize(width: 390, height: height)).height
    }
    #endif

    /// The demo main chat (header, chat tabs, briefing, an approval, composer) fits above the keyboard.
    func testTheChatFitsAboveTheKeyboard() async throws {
        #if canImport(AppKit)
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        XCTAssertNotNil(viewModel.briefing)
        XCTAssertFalse(viewModel.approvals.isEmpty)
        for height: CGFloat in [440, 300, 200] {
            XCTAssertLessThanOrEqual(fittingHeight(viewModel, in: height), height, "fits in \(Int(height)) pt")
        }
        XCTAssertEqual(fittingHeight(viewModel, in: 844), 844)
        #else
        throw XCTSkip("Measures with NSHostingController")
        #endif
    }

    /// Device check at 0045d8d4a2: with the keyboard up, typing @ opens the 220 pt mention menu inside the composer;
    /// the screen must still fit, after the layout has settled without the menu first.
    func testTheChatFitsWithTheMentionMenuOpen() async throws {
        #if canImport(AppKit)
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        viewModel.triggerSources = GoatBotTriggerSources(
            machines: [GoatBotTriggerMachine(id: "m1", label: "mac-studio"), GoatBotTriggerMachine(id: "m2", label: "macbookpro2")],
            threads: (1...6).map { GoatBotTriggerThread(id: "t\($0)", title: "Thread \($0)", machine: nil) }
        )
        let host = NSHostingController(rootView: GoatBotChatView(viewModel: viewModel).environment(\.goatPalette, .light))
        host.view.frame = NSRect(x: 0, y: 0, width: 390, height: 440)
        func settle() {
            for _ in 0..<4 {
                host.view.layoutSubtreeIfNeeded()
                RunLoop.main.run(until: Date().addingTimeInterval(0.02))
            }
        }
        settle()
        viewModel.composerText = "@"
        XCTAssertFalse(viewModel.composerSuggestions.isEmpty)
        settle()
        XCTAssertLessThanOrEqual(host.sizeThatFits(in: CGSize(width: 390, height: 440)).height, 440)
        #else
        throw XCTSkip("Measures with NSHostingController")
        #endif
    }

    /// P11O-06: a taller composer (several lines) with the @ menu on a short screen (iPhone SE or mini leave about
    /// 350 pt above the keyboard). The header, chat tabs and composer keep their height; the menu takes what is left and
    /// scrolls, as RN caps it to the space left.
    func testTheMentionMenuGivesWayOnAShortScreenWithATallComposer() async throws {
        #if canImport(AppKit)
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        viewModel.triggerSources = GoatBotTriggerSources(
            machines: [GoatBotTriggerMachine(id: "m1", label: "mac-studio"), GoatBotTriggerMachine(id: "m2", label: "macbookpro2")],
            threads: (1...6).map { GoatBotTriggerThread(id: "t\($0)", title: "Thread \($0)", machine: nil) }
        )
        viewModel.composerText = "First line\nSecond line\nThird line\nFourth line\n@"
        XCTAssertEqual(viewModel.composerSuggestions.count, 6)
        for height: CGFloat in [350, 300] {
            XCTAssertLessThanOrEqual(fittingHeight(viewModel, in: height), height, "fits in \(Int(height)) pt")
        }
        #else
        throw XCTSkip("Measures with NSHostingController")
        #endif
    }
}

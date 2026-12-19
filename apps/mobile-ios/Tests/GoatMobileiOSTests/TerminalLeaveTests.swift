import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Leaving the terminal (RN `ThreadTerminalRouteScreen.tsx:660-672` handleBack, `useTerminalExitNavigation.ts:16-37`):
/// back when a screen sits underneath, otherwise the terminal's thread takes its place.
@MainActor
final class TerminalLeaveTests: XCTestCase {
    private let ref = GoatThreadRef(environmentId: "mac", threadId: "t1")

    private func navigator(columns: Bool) -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        for name in [GoatRouteName.threadTerminal, .thread] { registry.register(name) { _ in Text(name.rawValue) } }
        let navigator = GoatNavigator(registry: registry)
        navigator.usesColumns = columns
        return navigator
    }

    /// P7T2b-08: on iPad split view a terminal opened from the Terminals list is the detail column's root, so
    /// leaving it shows its thread there.
    func testTerminalAtTheSplitDetailRootLeavesForItsThread() {
        let nav = navigator(columns: true)
        nav.navigate(.threadTerminal(ref, terminal: .existing(terminalId: "term-1")))
        leaveTerminal(navigator: nav, thread: ref)
        XCTAssertEqual(nav.path, [.thread(.existing(ref))])
    }

    func testTerminalAboveItsThreadGoesBack() {
        let nav = navigator(columns: true)
        nav.navigate(.thread(.existing(ref)))
        nav.navigate(.threadTerminal(ref, terminal: .new))
        leaveTerminal(navigator: nav, thread: ref)
        XCTAssertEqual(nav.path, [.thread(.existing(ref))])
    }

    /// On the phone the tabs sit under the first page, so Back pops to them as RN's stack does.
    func testPhoneTerminalGoesBackToTheTabs() {
        let nav = navigator(columns: false)
        nav.navigate(.threadTerminal(ref, terminal: .new))
        leaveTerminal(navigator: nav, thread: ref)
        XCTAssertEqual(nav.path, [])
    }

    /// P7T2b-07: RN shows "Back to chat" in split view (`TerminalHeader.tsx:58-61`, `AppBar.tsx:78-81,133-140`).
    func testBackToChatShowsInSplitView() {
        XCTAssertTrue(terminalShowsBackToChat(navigator: navigator(columns: true), headerLayout: nil))
        XCTAssertFalse(terminalShowsBackToChat(navigator: navigator(columns: false), headerLayout: nil))
        XCTAssertTrue(terminalShowsBackToChat(navigator: nil, headerLayout: .padSplit))
        XCTAssertFalse(terminalShowsBackToChat(navigator: nil, headerLayout: nil))
    }
}

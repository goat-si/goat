import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Parity pass 6 rows for the GOAT Bot screen, the Decisions route and its row.
@MainActor
final class ParityPassSixTests: XCTestCase {
    /// P6G3-03 (and the dead control it caused): while the bot list cannot be read RN shows only the syncing line and
    /// Try again (GoatBotRouteScreen.tsx:267-286); no header that opens an empty Home, no composer.
    func testRosterRetryHidesTheHeaderAndComposer() async {
        let service = ScriptedGoatBotService()
        await service.setError("listBots", GoatBotServiceError.failed("Computer offline"))
        let viewModel = GoatBotFullViewModel(service: service)
        await viewModel.start()
        XCTAssertFalse(viewModel.showsChatChrome)
        let loaded = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        XCTAssertTrue(loaded.showsChatChrome)
    }

    /// P6G3-05: a requested bot that is not listed never falls back to another bot; RN says "This bot isn't
    /// available." (GoatBotRouteScreen.tsx:266-274).
    func testRequestedBotThatIsNotListedIsUnavailable() async {
        let viewModel = GoatBotFullViewModel(service: ScriptedGoatBotService())
        viewModel.requestedBotID = "bot-not-there"
        await viewModel.start()
        XCTAssertNil(viewModel.bot)
        XCTAssertTrue(viewModel.botUnavailable)
        XCTAssertFalse(viewModel.showsChatChrome)
        XCTAssertEqual(GoatBotChatCopy.botUnavailable, "This bot isn't available.")
    }

    func testRequestedBotThatIsListedOpens() async throws {
        let member = try XCTUnwrap(GoatBotFullFixtures.bots.last)
        let viewModel = GoatBotFullViewModel(service: ScriptedGoatBotService())
        viewModel.requestedBotID = member.id
        await viewModel.start()
        XCTAssertEqual(viewModel.bot?.id, member.id)
        XCTAssertFalse(viewModel.botUnavailable)
    }

    /// P6G3-02: the Decisions screen prints "Checking this decision before you answer." above the card, so its card
    /// body does not print it again (DecisionsRouteScreen.tsx:160-164). Inbox rows and Focus keep theirs.
    func testPausedLineIsPrintedOnceOnDecisions() {
        XCTAssertTrue(inboxBodyShowsPausedLine(presentation: .row))
        XCTAssertTrue(inboxBodyShowsPausedLine(presentation: .focus))
        XCTAssertFalse(inboxBodyShowsPausedLine(presentation: .decisions))
    }

    /// P6G3-01: in split view RN keeps the Decisions row above an empty thread list too (ThreadNavigationSidebar.tsx
    /// :775, 840, 854).
    func testDecisionsRowShowsInSplitViewWhetherOrNotThreadsAreListed() {
        XCTAssertTrue(ThreadsTabView.showsDecisionsRow(usesColumns: true))
        XCTAssertFalse(ThreadsTabView.showsDecisionsRow(usesColumns: false))
    }
}

import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 31: what happens around a bot's chat that opens in place of its thread. Computers named another way, sheets, Back, the chat
/// tab that was asked for, unsent text, and a cold start.
@MainActor
final class Build31BotChatOpeningTests: XCTestCase {
    private typealias Base = Build31BotThreadRoutingTests

    private func ref(_ thread: String, on machine: String = "") -> GoatThreadRef { GoatThreadRef(environmentId: machine, threadId: thread) }

    // MARK: - Computers named another way

    /// The "Sent to GOAT" card names the computer by its Pen node, and the phone knows it by another ID.
    func testANodeNamesThePairedComputer() {
        var resolver = BotThreadResolver(bots: Base.snapshot().bots, threads: [], machines: Base.snapshot().machines)
        XCTAssertEqual(resolver.resolve(ref("goat2-remote:node-1:thr_goat", on: Base.laptop)), .thread, "an unknown computer is never taken for another one")
        resolver.pairedID = { $0 == "node-1" ? Base.studio : $0 }
        let chat = BotConversation(botID: "bot-main", machineID: Base.studio, threadID: Base.session)
        XCTAssertEqual(resolver.resolve(ref("goat2-remote:node-1:thr_goat", on: Base.laptop)), .bot(chat))
        XCTAssertEqual(resolver.resolve(ref(Base.scoped(Base.session, on: "node-1"), on: "node-1")), .bot(chat))
        XCTAssertEqual(resolver.resolve(ref("goat2-remote:node-1:thr_worker", on: Base.laptop)), .thread)
    }

    func testAHubsBotOfAnotherComputerKeepsItsHub() {
        var relayed = Base.bot(on: "hub", session: nil)
        relayed.chatThreadIDs = ["goat2-remote:node-9:thr_far"]
        let resolver = BotThreadResolver(bots: [relayed], threads: [], machines: [Base.machine("hub", name: "Hub")])
        XCTAssertEqual(
            resolver.resolve(ref("goat2-remote:node-9:thr_far", on: "hub")), .bot(BotConversation(botID: "bot-main", machineID: "hub", threadID: "thr_far"))
        )
    }
}

private extension ScriptedGoatBotService {
    func setBots(_ listed: [GoatBotFullBot]) { bots = listed }
}

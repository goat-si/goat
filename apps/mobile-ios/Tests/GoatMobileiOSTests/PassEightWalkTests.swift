import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Findings from the keeper's walk of the Preview demo on an iPhone (trunk 4f0819c573 with #6664).
@MainActor
final class PassEightWalkTests: XCTestCase {
    /// Walk 2: a demo member opens in GOAT Bot. The roster tap names the member's machine, so the Preview GOAT Bot
    /// service lists the workspace roster's own members with their ids and machines (the main chat stays the demo's).
    func testEveryDemoRosterMemberOpensInGoatBot() async throws {
        let client = PreviewGoatCoreClient()
        let roster = PreviewGoatCoreFixtures.sampleBots
        let service = GoatBotRouteScreen.service(for: client)
        let members = BotRosterEntry.entries(from: roster).filter { $0.kind == .member }
        XCTAssertFalse(members.isEmpty)
        for entry in members {
            let bot = try XCTUnwrap(roster.first { $0.id == entry.id })
            let model = GoatBotFullViewModel(service: service)
            GoatBotRouteScreen.request(BotsOpenRouting.goatBotRoute(kind: .member, bot: bot), on: model)
            await model.start()
            XCTAssertEqual(model.bot?.id, bot.id, "\(bot.name) opens")
            XCTAssertEqual(model.bot?.machineID, bot.machineID)
            XCTAssertFalse(model.botUnavailable, "\(bot.name) is not 'This bot isn't available.'")
        }
    }

    /// Walk 2: the demo roster has rows below the pinned faces, one in each state the status line formats.
    func testDemoRosterShowsEachStatusOnARow() {
        let suite = "pass8.walk." + UUID().uuidString
        let defaults = try! XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let roster = PreviewGoatCoreFixtures.sampleBots
        let machines = PreviewGoatCoreFixtures.sampleSnapshot.machines
        let sections = BotsViewModel(pinStore: UserDefaultsBotPinStore(defaults: defaults), computerID: "mac-studio")
            .sections(for: roster)
        let rows = sections.unpinned.compactMap { entry in roster.first { $0.id == entry.id } }
        let lines = rows.map { BotStatusLine.resolve($0, isMain: false, now: Date(), machines: machines).subtitle }
        XCTAssertTrue(lines.contains { $0.hasPrefix("Working ") }, "a working row with its time: \(lines)")
        XCTAssertTrue(lines.contains { $0.hasSuffix(" need you") || $0.hasSuffix(" needs you") }, "an owned-ask row: \(lines)")
        XCTAssertTrue(lines.contains { $0.hasPrefix("Needs you · ") }, "a waiting row: \(lines)")
        XCTAssertTrue(rows.contains { !($0.latestAnswerExcerpt ?? "").isEmpty }
                      && lines.contains { line in rows.contains { goatBotPlainLine($0.latestAnswerExcerpt ?? "") == line && !line.isEmpty } },
                      "a latest-answer row: \(lines)")
    }

    /// P8A1-06 follow-up: @ lists threads newest first (RN useGoatBotTriggerSources.ts:93-102 sorts by updatedAt), a
    /// thread with no time last.
    func testMentionThreadsAreNewestFirst() throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        func thread(_ id: String, _ minutesAgo: Double?) -> ThreadSummary {
            ThreadSummary(id: id, title: id, projectName: "", machineName: "mac-studio", previewText: "", runState: .idle,
                          unreadCount: 0, isPinned: false, machineID: "mac-studio",
                          updatedAt: minutesAgo.map { base.addingTimeInterval(-$0 * 60) })
        }
        let machine = MachineSummary(id: "mac-studio", name: "mac-studio", transportLabel: "LAN", status: .online, activeThreadCount: 0)
        let snapshot = WorkspaceSnapshot(
            accountInitials: "J", activeMachine: machine, machines: [machine], bots: [],
            threads: [thread("old", 90), thread("unknown", nil), thread("new", 1), thread("mid", 30)],
            inboxItems: [], librarySections: []
        )
        let sources = try XCTUnwrap(GoatBotRouteScreen.triggerSources(snapshot))
        XCTAssertEqual(sources.threads.map(\.id), ["new", "mid", "old", "unknown"])
    }
}

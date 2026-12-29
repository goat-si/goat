import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 25, lane I6: live voice that needs WebRTC, command cards, new bots, fast replies, search, unread and the Board.
@MainActor
final class Build25BotsVoiceTests: XCTestCase {
    let bots = Build22BotsFullParityTests()

    // MARK: - Unread (BO-15)

    #if os(macOS)

    private func status(_ bot: BotRosterItem) -> BotStatusLine {
        .resolve(bot, isMain: false, now: Date(timeIntervalSince1970: 0), machineNamesByID: [:], locale: Locale(identifier: "en"))
    }

    // MARK: - Reading a screen

    func labels(_ view: AnyView, height: CGFloat = 900) -> [String] {
        let screen = Build25Screen(view, size: CGSize(width: 390, height: height))
        defer { screen.close() }
        return screen.labels
    }

    func picture(_ view: AnyView) throws -> Data {
        let screen = Build25Screen(view, size: CGSize(width: 390, height: 130))
        defer { screen.close() }
        return try XCTUnwrap(screen.picture)
    }
    #endif

    func bot(_ id: String = "helper", name: String = "Helper", unread: Int = 0, needsYou: Bool = false, excerpt: String? = nil) -> BotRosterItem {
        BotRosterItem(
            id: id, name: name, roleSummary: "", machineID: "env-1", activityState: .offline, needsYou: needsYou, unreadCount: unread,
            activeThreadID: "chat", latestAnswerExcerpt: excerpt
        )
    }

    /// One finished worker on the bot's computer.
    func withWork(_ model: GoatBotFullViewModel, machineID: String = Build22BotsFullParityTests.hub) -> GoatBotFullViewModel {
        model.setHomeWorkItems([GoatBotHomeWorkItem(thread: ThreadSummary(
            id: "thr-worker", title: "Fix the build", projectName: "goat", machineName: "Studio", previewText: "", runState: .idle,
            unreadCount: 0, isPinned: false, isArchived: false, isOwnedAgent: false, machineID: machineID, status: .ready, projectID: "p"
        ))])
        return model
    }
}

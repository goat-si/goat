import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 31: a bot's own conversation opens in Bot Chat from every place that opens a thread. The work a bot started keeps
/// opening as a thread.
@MainActor
final class Build31BotThreadRoutingTests: XCTestCase {
    static let studio = "env-studio"
    static let laptop = "env-laptop"
    static let session = "thr_goat"
    static let tab = "thr_goat_tab"
    static let worker = "thr_worker"

    static let goatChat = GoatRoute.goatBot(botId: "bot-main", rosterEnvironmentId: studio)

    static func scoped(_ thread: String, on machine: String = studio) -> String {
        HostScopedThreadID.format(environmentID: machine, threadID: thread)
    }

    static func page(_ thread: String, on machine: String = studio) -> GoatRoute {
        .thread(.existing(GoatThreadRef(environmentId: machine, threadId: scoped(thread, on: machine))))
    }

    static func machine(_ id: String, name: String) -> MachineSummary {
        MachineSummary(id: id, name: name, transportLabel: "", status: .online, activeThreadCount: 0)
    }

    static func bot(
        _ id: String = "bot-main", on machine: String = studio, session: String? = session, tabs: [String] = [], isMain: Bool = true
    ) -> BotRosterItem {
        var bot = BotRosterItem(
            id: id, name: id == "bot-main" ? "GOAT" : id, roleSummary: "", machineID: machine, activityState: .idle, needsYou: false,
            unreadCount: 0, activeThreadID: session.map { scoped($0, on: machine) }
        )
        bot.isMain = isMain
        bot.chatThreadIDs = [session].compactMap { $0 } + tabs
        return bot
    }

    static func thread(
        _ id: String, on machine: String = studio, botSession: Bool? = nil, botWorkKind: String? = nil, launchedBy: String? = nil,
        parent: String? = nil, sideChatOf: String? = nil
    ) -> ThreadSummary {
        ThreadSummary(
            id: scoped(id, on: machine), title: id, projectName: "", machineName: machine, previewText: "", runState: .idle, unreadCount: 0,
            isPinned: false, machineID: machine, botSession: botSession, botWorkKind: botWorkKind, launchedBy: launchedBy,
            lineageParentThreadID: parent, sideChatOfThreadID: sideChatOf, parentThreadID: parent
        )
    }

    static func snapshot(
        bots: [BotRosterItem] = [bot(tabs: [tab])],
        threads: [ThreadSummary] = [
            thread(session, botSession: true), thread(tab, botSession: true),
            thread(worker, botWorkKind: "coding", launchedBy: session, parent: session), thread("thr_plain"),
        ],
        machines: [MachineSummary] = [machine(studio, name: "Studio"), machine(laptop, name: "Laptop")]
    ) -> WorkspaceSnapshot {
        WorkspaceSnapshot(
            accountInitials: "G", activeMachine: machines.first, machines: machines, bots: bots, threads: threads, inboxItems: [], librarySections: []
        )
    }

    static func workspace(_ snapshot: WorkspaceSnapshot? = snapshot(), columns: Bool = false) -> WorkspaceViewModel {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { XCTFail("Unregistered route \($0.name.rawValue)") }
        )
        for name in [GoatRouteName.goatBot, .pullRequest, .decisions, .threadFile, .threadBackgroundWork] {
            navigator.registry.register(name) { _ in Text(name.rawValue) }
        }
        navigator.usesColumns = columns
        navigator.linkSchemes = ["goat2"]
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        if let snapshot { show(snapshot, in: workspace) }
        return workspace
    }

    static func show(_ snapshot: WorkspaceSnapshot, in workspace: WorkspaceViewModel) {
        workspace.applyPreparedSnapshotUpdate(WorkspaceViewModel.prepareSnapshotUpdate(
            previous: workspace.snapshot, previousTitles: [:], previousLiveToken: nil, wasHotShell: false,
            isCurrentlyLoaded: workspace.snapshot != nil, next: snapshot, nextLiveToken: nil
        ))
    }
}

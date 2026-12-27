import Foundation
import XCTest
@testable import GoatMobileiOSCore

// Shared fixtures for the Wave 12D test files.

let t0 = Date(timeIntervalSince1970: 1_800_000_000)

func thread(
    _ id: String,
    env: String = "env-1",
    approvals: Bool = false,
    input: Bool = false,
    run: String? = "running",
    endedAgo: TimeInterval? = nil,
    updatedAgo: TimeInterval = 0,
    title: String? = nil
) -> LocalActivityThread {
    LocalActivityThread(
        environmentID: env,
        threadID: id,
        threadTitle: title ?? "Thread \(id)",
        projectTitle: "goat2",
        hasPendingApprovals: approvals,
        hasPendingUserInput: input,
        runStatus: run,
        runEndedAt: endedAgo.map { t0.addingTimeInterval(-$0) },
        updatedAt: t0.addingTimeInterval(-updatedAgo)
    )
}

@MainActor
final class ManualScheduler: GoatTimerScheduling {
    struct Entry { let id: Int; let delay: TimeInterval; let action: @MainActor () -> Void }
    private(set) var entries: [Entry] = []
    private var nextID = 0

    func schedule(after delay: TimeInterval, _ action: @escaping @MainActor () -> Void) -> GoatScheduledTimer {
        nextID += 1
        entries.append(Entry(id: nextID, delay: delay, action: action))
        return GoatScheduledTimer(id: nextID)
    }

    func cancel(_ timer: GoatScheduledTimer) {
        entries.removeAll { $0.id == timer.id }
    }

    func fireAll() {
        let due = entries
        entries = []
        due.forEach { $0.action() }
    }
}

func item(_ id: String, _ phase: AgentActivityPhase, title: String = "Title", token: String? = nil) -> WatchActivityItem {
    WatchActivityItem(
        environmentID: "env-1",
        threadID: id,
        title: title,
        project: "goat2",
        phase: phase,
        status: LocalAgentActivity.statusLabel(phase),
        approvalID: token == nil ? nil : "req-\(id)",
        actionToken: token,
        approvalText: token == nil ? nil : "Run a command · make"
    )
}

import Foundation

struct BackgroundWorkRow: Identifiable {
    let item: ThreadBackgroundWork.Item
    var id: String { item.taskID }
    /// RN keeps a child thread only on subagent rows (`threadExecution.ts:814`).
    var childThreadID: String? { item.kind == .subagent ? item.childThreadID : nil }
    var kindLabel: String {
        switch item.kind {
        case .subagent: "Subagent"
        case .command: "Command"
        case .monitor: "Monitor"
        case .backgroundTask: "Background task"
        }
    }
    var symbol: String {
        if item.kind == .subagent { return "person.2" }
        if item.taskID.hasPrefix("pull-request-watch:") { return "eye" }
        return item.kind == .monitor ? "clock" : "terminal"
    }
}

struct BackgroundWorkPresentation {
    var title: String
    var rows: [BackgroundWorkRow]
}

/// RN threadExecution.ts:792–840 and ThreadBackgroundWorkSheet.tsx:31–46, 151–201.
func presentThreadBackgroundWork(_ work: ThreadBackgroundWork) -> BackgroundWorkPresentation? {
    guard !work.items.isEmpty else { return nil }
    let order: [ThreadBackgroundWork.Item.Kind] = [.subagent, .command, .monitor, .backgroundTask]
    let items = order.flatMap { kind in work.items.filter { $0.kind == kind } }
    let simple = items.map { FloatingWorkingStatusInput.Background.Item(taskId: $0.taskID, kind: $0.kind.rawValue, label: $0.label) }
    return .init(title: FloatingWorkingStatus.backgroundTitle(items: simple, waiting: items.contains(where: \.waiting)),
                 rows: items.map { BackgroundWorkRow(item: $0) })
}

/// RN floating-working-status.ts:282–399. Each target is stopped even if a sibling fails.
func stopThreadBackgroundWork(parent: String, work: ThreadBackgroundWork,
    interrupt: @Sendable @escaping (String) async -> FloatingWorkingStatus.StopResult) async -> FloatingWorkingStatus.StopResult {
    await FloatingWorkingStatus.stopBackgroundTargets(parent: parent,
        tasks: work.items.map { .init(kind: $0.kind.rawValue, childThreadID: $0.childThreadID, description: $0.description) },
        activeThreadBusy: work.parentBusy, delegateChildStopToParent: work.delegatesChildStopToParent, interrupt: interrupt)
}

func stopThreadBackgroundWork(environmentID: String, parent: String, work: ThreadBackgroundWork,
                              client: any GoatCoreClientProtocol) async -> FloatingWorkingStatus.StopResult {
    await stopThreadBackgroundWork(parent: parent, work: work) { id in
        do { try await client.interruptThreadTurn(environmentID: environmentID, threadID: id); return .init(failed: false) }
        catch is CancellationError { return .init(failed: true, interrupted: true) }
        catch { return .init(failed: true, detail: error.localizedDescription) }
    }
}

@MainActor
func backgroundWorkChildRoute(environmentID: String, childThreadID: String?, canDraw: (GoatRoute) -> Bool) -> GoatRoute? {
    guard let childThreadID else { return nil }
    let route = GoatRoute.thread(.existing(GoatThreadRef(environmentId: environmentID, threadId: childThreadID)))
    return canDraw(route) ? route : nil
}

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
    func localizedKindLabel(locale: Locale) -> String {
        switch item.kind {
        case .subagent: GoatL10n.sourceText("Subagent", locale: locale)
        case .command: GoatL10n.sourceText("Command", locale: locale)
        case .monitor: GoatL10n.sourceText("Monitor", locale: locale)
        case .backgroundTask: GoatL10n.sourceText("Background task", locale: locale)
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

@MainActor
func backgroundWorkChildRoute(environmentID: String, childThreadID: String?, canDraw: (GoatRoute) -> Bool) -> GoatRoute? {
    guard let childThreadID else { return nil }
    let route = GoatRoute.thread(.existing(GoatThreadRef(environmentId: environmentID, threadId: childThreadID)))
    return canDraw(route) ? route : nil
}

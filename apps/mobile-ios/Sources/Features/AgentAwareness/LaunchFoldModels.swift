import Foundation

public enum LaunchChildState: String, Sendable, Equatable { case attention, working, finished }
public enum LaunchLift: String, Sendable, Equatable { case approval, input, working, unseen }
public enum LaunchFoldConstants { public static let page = 25; public static let maxDots = 8; public static let indent = 16 }
public struct LaunchGroupSummary: Sendable, Equatable { public var count: Int; public var running: Int; public var attention: Int; public var states: [LaunchChildState]; public var text: String; public var dots: [LaunchChildState] }
public struct LaunchGroupLayout<Child: Sendable>: Sendable { public var shown: [Child]; public var hiddenCount: Int }
extension LaunchGroupLayout: Equatable where Child: Equatable {}

public func summarizeLaunchGroup(_ states: [LaunchChildState], unsent: Int = 0) -> LaunchGroupSummary {
    let running = states.filter { $0 == .working }.count
    let attention = states.filter { $0 == .attention }.count
    let count = states.count + unsent
    var parts = ["\(count) \(count == 1 ? "thread" : "threads")"]
    if running > 0 { parts.append("\(running) running") }
    if attention > 0 { parts.append("\(attention) \(attention == 1 ? "needs" : "need") you") }
    return LaunchGroupSummary(count: count, running: running, attention: attention, states: states, text: parts.joined(separator: " · "), dots: Array(states.prefix(LaunchFoldConstants.maxDots)))
}
public func foldsUnderLauncher(launchedByKind: String?, via: String?, isSubagentLineage: Bool, pinned: Bool) -> Bool { launchedByKind == "launch" && via != "delegate_task" && !isSubagentLineage && !pinned }
public func isRemoteDelegatedChild(launchedByKind: String?, via: String?, launcherEnvironmentID: String?, isSubagentLineage: Bool) -> Bool { launchedByKind == "launch" && via == "delegate_task" && launcherEnvironmentID != nil && !isSubagentLineage }
public func foldsUnderLauncherRow(launchedByKind: String?, via: String?, launcherEnvironmentID: String?, isSubagentLineage: Bool, pinned: Bool) -> Bool {
    foldsUnderLauncher(launchedByKind: launchedByKind, via: via, isSubagentLineage: isSubagentLineage, pinned: pinned) || (isRemoteDelegatedChild(launchedByKind: launchedByKind, via: via, launcherEnvironmentID: launcherEnvironmentID, isSubagentLineage: isSubagentLineage) && !pinned)
}
public func staysFoldedUnderLauncher(childLift: LaunchLift?, childSettled: Bool, launcherSnoozed: Bool, launcherSettled: Bool) -> Bool {
    if childLift != nil, launcherSnoozed { return false }
    let finished = childLift == nil || childLift == .unseen
    return !(finished && launcherSettled && !childSettled)
}
public func layoutLaunchGroup<Child: Sendable>(_ children: [Child], expanded: Bool, limit: Int = 25, routeIndex: Int? = nil, unsent: Int = 0) -> LaunchGroupLayout<Child> {
    guard expanded else { return LaunchGroupLayout(shown: [], hiddenCount: 0) }
    let bounded = max(limit, 0)
    var shown = Array(children.prefix(min(bounded, children.count)))
    if let routeIndex, routeIndex >= bounded, children.indices.contains(routeIndex) { shown.append(children[routeIndex]) }
    return LaunchGroupLayout(shown: shown, hiddenCount: children.count - shown.count + unsent)
}
public func launchMoreLabel(hidden: Int) -> (text: String, accessibility: String) {
    let next = min(LaunchFoldConstants.page, max(hidden, 0))
    return ("+\(next) more", "Show \(next) more of \(hidden) launched threads")
}

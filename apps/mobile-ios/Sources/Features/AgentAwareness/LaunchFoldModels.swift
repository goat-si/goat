import Foundation

public enum LaunchChildState: String, Sendable, Equatable { case attention, working, finished }
public enum LaunchLift: String, Sendable, Equatable { case approval, input, working, unseen }
public enum LaunchFoldConstants {
    public static let page = 25
    public static let maxDots = 8
    public static let indent = 16
    public static let maxIndent = 4
}
public struct LaunchGroupSummary: Sendable, Equatable { public var count: Int; public var running: Int; public var attention: Int; public var states: [LaunchChildState]; public var text: String; public var dots: [LaunchChildState] }
public struct LaunchGroupLayout<Child: Sendable>: Sendable { public var shown: [Child]; public var hiddenCount: Int }
extension LaunchGroupLayout: Equatable where Child: Equatable {}

public func summarizeLaunchGroup(_ states: [LaunchChildState], unsent: Int = 0) -> LaunchGroupSummary {
    let running = states.filter { $0 == .working }.count
    let attention = states.filter { $0 == .attention }.count
    let count = states.count + max(unsent, 0)
    return buildLaunchGroupSummary(count: count, running: running, attention: attention, states: states)
}

/// Summarizes loaded child states while rolling up host-authoritative `ThreadChildCounts` when larger
/// (preserving real launcher counts when root-paging or host caps omit quiet children).
public func summarizeLaunchGroup(_ states: [LaunchChildState], hostCounts: ThreadChildCounts) -> LaunchGroupSummary {
    var loadedRunning = 0
    var loadedAttention = 0
    for state in states {
        switch state {
        case .working: loadedRunning += 1
        case .attention: loadedAttention += 1
        case .finished: break
        }
    }
    let count = max(states.count, hostCounts.total)
    let running = max(loadedRunning, hostCounts.running)
    let attention = max(loadedAttention, hostCounts.needsYou)
    var displayStates = states
    let extraAttention = max(0, attention - loadedAttention)
    let extraRunning = max(0, running - loadedRunning)
    let extraFinished = max(0, count - states.count - extraAttention - extraRunning)
    if extraAttention > 0 || extraRunning > 0 || extraFinished > 0 {
        // Synthesize only up to maxDots visual dots (attention -> working -> finished) without allocating 1,000 elements.
        var dots: [LaunchChildState] = []
        dots.reserveCapacity(LaunchFoldConstants.maxDots)
        for _ in 0..<min(attention, LaunchFoldConstants.maxDots) {
            dots.append(.attention)
        }
        if dots.count < LaunchFoldConstants.maxDots {
            for _ in 0..<min(running, LaunchFoldConstants.maxDots - dots.count) {
                dots.append(.working)
            }
        }
        if dots.count < LaunchFoldConstants.maxDots {
            let finished = max(0, count - attention - running)
            for _ in 0..<min(finished, LaunchFoldConstants.maxDots - dots.count) {
                dots.append(.finished)
            }
        }
        displayStates = dots
    }
    return buildLaunchGroupSummary(count: count, running: running, attention: attention, states: displayStates)
}

private func buildLaunchGroupSummary(
    count: Int,
    running: Int,
    attention: Int,
    states: [LaunchChildState]
) -> LaunchGroupSummary {
    var parts = ["\(count) \(count == 1 ? "thread" : "threads")"]
    if running > 0 { parts.append("\(running) running") }
    if attention > 0 { parts.append("\(attention) \(attention == 1 ? "needs" : "need") you") }
    return LaunchGroupSummary(
        count: count,
        running: running,
        attention: attention,
        states: states,
        text: parts.joined(separator: " · "),
        dots: Array(states.prefix(LaunchFoldConstants.maxDots))
    )
}

private func launchLiftRank(_ lift: LaunchLift) -> Int {
    switch lift {
    case .approval: return 0
    case .input: return 1
    case .working: return 2
    case .unseen: return 3
    }
}

public func moreUrgentLaunchLift(_ left: LaunchLift?, _ right: LaunchLift?) -> LaunchLift? {
    guard let left else { return right }
    guard let right else { return left }
    return launchLiftRank(left) <= launchLiftRank(right) ? left : right
}

public func launchStateOfLift(_ lift: LaunchLift?) -> LaunchChildState {
    switch lift {
    case .approval, .input: return .attention
    case .working: return .working
    case .unseen, nil: return .finished
    }
}

/// RN `liftedPriorityRank` (`packages/client-runtime/src/state/launchFold.ts:396-400`).
public func liftedPriorityRank(_ ownRank: Int?, lift: LaunchLift?) -> Int? {
    if lift == .approval || lift == .input { return 0 }
    if lift == .working, ownRank == nil || ownRank == 2 { return 1 }
    if lift == .unseen { return ownRank ?? 2 }
    return ownRank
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

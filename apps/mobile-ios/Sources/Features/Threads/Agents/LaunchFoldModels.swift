import Foundation

public enum LaunchChildState: String, Sendable, Equatable { case attention, working, finished }
public enum LaunchLift: String, Sendable, Equatable { case approval, input, working, unseen }
public enum LaunchFoldConstants {
    public static let page = 25
    public static let maxDots = 8
    public static let indent = 16
    public static let maxIndent = 4
}
public struct LaunchGroupSummary: Sendable, Equatable {
    public var count: Int
    public var running: Int
    public var attention: Int
    public var states: [LaunchChildState]
    public var text: String
    public var dots: [LaunchChildState]
    /// Loaded direct children classified as subagents (`parent.threadId` / `lineageRelationship == "subagent"` / `delegate_task`).
    public var subagentCount: Int
    /// Loaded direct children classified as launched subthreads (`thread.launch` / organized child).
    public var subthreadCount: Int

    public init(
        count: Int,
        running: Int,
        attention: Int,
        states: [LaunchChildState],
        text: String,
        dots: [LaunchChildState],
        subagentCount: Int = 0,
        subthreadCount: Int = 0
    ) {
        self.count = count
        self.running = running
        self.attention = attention
        self.states = states
        self.text = text
        self.dots = dots
        self.subagentCount = max(0, subagentCount)
        self.subthreadCount = max(0, subthreadCount)
    }

    /// Single-kind icon when all classified children are of one kind; `nil` when mixed or unknown.
    public var soleChildKind: ThreadChildKind? {
        if subagentCount > 0 && subthreadCount == 0 && subagentCount == count { return .subagent }
        if subthreadCount > 0 && subagentCount == 0 && subthreadCount == count { return .subthread }
        return nil
    }

    /// Localized fold summary breaking down Subthreads vs Subagents cleanly in EN & KO
    /// (e.g. `"하위 스레드 3 · 서브에이전트 2"` / `"3 subthreads · 2 subagents"`).
    public func localizedDisplayText(locale: Locale = GoatL10n.activeLocale) -> String {
        let isKo = GoatL10n.isKoreanLocale(locale)
        var parts: [String] = []
        let classified = subagentCount + subthreadCount
        if classified > 0 && classified == count {
            if subthreadCount > 0 {
                parts.append(ThreadChildKind.subthread.localizedCountPhrase(count: subthreadCount, locale: locale))
            }
            if subagentCount > 0 {
                parts.append(ThreadChildKind.subagent.localizedCountPhrase(count: subagentCount, locale: locale))
            }
        } else if classified > 0 && count > classified {
            var breakdown: [String] = []
            if subthreadCount > 0 {
                breakdown.append(ThreadChildKind.subthread.localizedCountPhrase(count: subthreadCount, locale: locale))
            }
            if subagentCount > 0 {
                breakdown.append(ThreadChildKind.subagent.localizedCountPhrase(count: subagentCount, locale: locale))
            }
            let totalPhrase = isKo ? "스레드 \(count)" : "\(count) \(count == 1 ? "thread" : "threads")"
            parts.append("\(totalPhrase) (\(breakdown.joined(separator: " · ")))")
        } else {
            parts.append(isKo ? "스레드 \(count)" : "\(count) \(count == 1 ? "thread" : "threads")")
        }
        if running > 0 {
            parts.append(isKo ? "\(running)개 실행 중" : "\(running) running")
        }
        if attention > 0 {
            parts.append(isKo ? "\(attention)건 확인 필요" : "\(attention) \(attention == 1 ? "needs" : "need") you")
        }
        return parts.joined(separator: " · ")
    }
}
public struct LaunchGroupLayout<Child: Sendable>: Sendable { public var shown: [Child]; public var hiddenCount: Int }
extension LaunchGroupLayout: Equatable where Child: Equatable {}

public func summarizeLaunchGroup(
    _ states: [LaunchChildState],
    unsent: Int = 0,
    totalCount: Int? = nil,
    runningCount: Int? = nil,
    attentionCount: Int? = nil,
    unloadedCount: Int = 0,
    subagentCount: Int = 0,
    subthreadCount: Int = 0
) -> LaunchGroupSummary {
    let loadedRunning = states.filter { $0 == .working }.count
    let loadedAttention = states.filter { $0 == .attention }.count
    let inferredCount = states.count + max(max(unsent, 0), max(unloadedCount, 0))
    let count = max(max(totalCount ?? 0, 0), inferredCount)
    let attention = min(max(loadedAttention, max(attentionCount ?? 0, 0)), count)
    let running = min(max(loadedRunning, max(runningCount ?? 0, 0)), max(0, count - attention))
    var parts = ["\(count) \(count == 1 ? "thread" : "threads")"]
    if running > 0 { parts.append("\(running) running") }
    if attention > 0 { parts.append("\(attention) \(attention == 1 ? "needs" : "need") you") }
    let dots: [LaunchChildState]
    if !states.isEmpty {
        dots = Array(states.prefix(LaunchFoldConstants.maxDots))
    } else {
        let dotCount = min(LaunchFoldConstants.maxDots, count)
        let attentionDots = min(attention, dotCount)
        let workingDots = min(running, max(0, dotCount - attentionDots))
        let finishedDots = max(0, dotCount - attentionDots - workingDots)
        dots = Array(repeating: .attention, count: attentionDots)
            + Array(repeating: .working, count: workingDots)
            + Array(repeating: .finished, count: finishedDots)
    }
    return LaunchGroupSummary(
        count: count,
        running: running,
        attention: attention,
        states: states,
        text: parts.joined(separator: " · "),
        dots: dots,
        subagentCount: subagentCount,
        subthreadCount: subthreadCount
    )
}

/// Summarizes loaded child states while rolling up host-authoritative `ThreadChildCounts` when larger
/// (preserving real launcher counts when root-paging or host caps omit quiet children).
public func summarizeLaunchGroup(
    _ states: [LaunchChildState],
    hostCounts: ThreadChildCounts,
    subagentCount: Int = 0,
    subthreadCount: Int = 0
) -> LaunchGroupSummary {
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
        // Synthesize at most min(count, maxDots) visual dots (attention -> working -> finished).
        // Host `running` and `needsYou` can overlap on the same child (card.rs:294), so total dots never exceed `count`.
        let dotCap = min(count, LaunchFoldConstants.maxDots)
        var dots: [LaunchChildState] = []
        dots.reserveCapacity(dotCap)
        for _ in 0..<min(attention, dotCap) {
            dots.append(.attention)
        }
        if dots.count < dotCap {
            for _ in 0..<min(running, dotCap - dots.count) {
                dots.append(.working)
            }
        }
        if dots.count < dotCap {
            for _ in 0..<(dotCap - dots.count) {
                dots.append(.finished)
            }
        }
        displayStates = dots
    }
    return buildLaunchGroupSummary(
        count: count,
        running: running,
        attention: attention,
        states: displayStates,
        subagentCount: subagentCount,
        subthreadCount: subthreadCount
    )
}

private func buildLaunchGroupSummary(
    count: Int,
    running: Int,
    attention: Int,
    states: [LaunchChildState],
    subagentCount: Int = 0,
    subthreadCount: Int = 0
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
        dots: Array(states.prefix(LaunchFoldConstants.maxDots)),
        subagentCount: subagentCount,
        subthreadCount: subthreadCount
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
public func layoutLaunchGroup<Child: Sendable>(
    _ children: [Child],
    expanded: Bool,
    limit: Int = 25,
    routeIndex: Int? = nil,
    unsent: Int = 0,
    totalCount: Int? = nil,
    unloadedCount: Int = 0
) -> LaunchGroupLayout<Child> {
    guard expanded else { return LaunchGroupLayout(shown: [], hiddenCount: 0) }
    let bounded = max(limit, 0)
    var shown = Array(children.prefix(min(bounded, children.count)))
    if let routeIndex, routeIndex >= bounded, children.indices.contains(routeIndex) { shown.append(children[routeIndex]) }
    let loadedHidden = max(0, children.count - shown.count)
    let remainingUnloaded: Int
    if let totalCount {
        remainingUnloaded = max(0, totalCount - children.count)
    } else {
        remainingUnloaded = max(max(unsent, 0), max(unloadedCount, 0))
    }
    return LaunchGroupLayout(shown: shown, hiddenCount: loadedHidden + remainingUnloaded)
}
public func launchMoreLabel(hidden: Int) -> (text: String, accessibility: String) {
    let next = min(LaunchFoldConstants.page, max(hidden, 0))
    return ("+\(next) more", "Show \(next) more of \(hidden) launched threads")
}

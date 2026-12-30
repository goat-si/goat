import Foundation

public enum LaunchLift: String, Sendable, Equatable { case approval, input, working, unseen }
public enum LaunchFoldConstants {
    public static let page = 25
    public static let indent = 16
    public static let maxIndent = 4
}
public struct LaunchGroupLayout<Child: Sendable>: Sendable { public var shown: [Child]; public var hiddenCount: Int }
extension LaunchGroupLayout: Equatable where Child: Equatable {}

public func foldsUnderLauncher(launchedByKind: String?, via: String?, isSubagentLineage: Bool, pinned: Bool) -> Bool { launchedByKind == "launch" && via != "delegate_task" && !isSubagentLineage && !pinned }
public func isRemoteDelegatedChild(launchedByKind: String?, via: String?, launcherEnvironmentID: String?, isSubagentLineage: Bool) -> Bool { launchedByKind == "launch" && via == "delegate_task" && launcherEnvironmentID != nil && !isSubagentLineage }
public func foldsUnderLauncherRow(launchedByKind: String?, via: String?, launcherEnvironmentID: String?, isSubagentLineage: Bool, pinned: Bool) -> Bool {
    foldsUnderLauncher(launchedByKind: launchedByKind, via: via, isSubagentLineage: isSubagentLineage, pinned: pinned) || (isRemoteDelegatedChild(launchedByKind: launchedByKind, via: via, launcherEnvironmentID: launcherEnvironmentID, isSubagentLineage: isSubagentLineage) && !pinned)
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

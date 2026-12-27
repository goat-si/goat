import Foundation

/// One page of a project's threads, or of those without a project, on one machine. The planner in the core chooses it.
struct MainListRead: Sendable, Equatable {
    var token: UInt64
    /// Nil for the paired host itself.
    var nodeID: String?
    var groupKey: String
    /// Nil for the group of threads without a project.
    var projectID: String?
    var projectPageJSON: String
}

/// How much of the main list the phone holds.
struct MainListFill: Sendable, Equatable {
    var isComplete = true, isLoading = false, hasFailed = false

    static func + (left: MainListFill, right: MainListFill) -> MainListFill {
        MainListFill(
            isComplete: left.isComplete && right.isComplete, isLoading: left.isLoading || right.isLoading, hasFailed: left.hasFailed || right.hasFailed
        )
    }
}

/// Decides what to read next, how many reads run at once and where the fill ends. The rules are in the core.
protocol MainListFillPlanner: Sendable {
    /// A new connection reads every group again.
    func begin()
    func nextReads() -> [MainListRead]
    /// True when the group is read to its end, so that a row it no longer has can go.
    func finish(_ token: UInt64, cardPageJSON: String) -> Bool
    func fail(_ token: UInt64)
    func retry()
    /// Goes on beyond the limit, for a person who asked for more.
    func more()
    func state(nodeID: String?, isWholeHost: Bool) -> MainListFill
}

/// The page reads that are open. Their cards take the same way as every live card, in the order the host sent them. This only
/// notes which ones came, because a group that was read to its end no longer has the others.
final class LiveMainListReads: @unchecked Sendable {
    static let subIDPrefix = "main-list-"

    private struct Open {
        let environmentID: String, group: String
        let finish: @Sendable (Result<String, any Error>) -> Void
    }

    /// The rows a group had when its read began, and those that are still there for sure.
    private struct Group { let held: Set<String>; var present: Set<String> = [] }

    private let lock = NSLock()
    private var open: [String: Open] = [:]
    private var groups: [String: Group] = [:]

    static func groupID(environmentID: String, nodeID: String?, groupKey: String) -> String {
        [environmentID, nodeID ?? "", groupKey].joined(separator: "\u{0}")
    }

    /// Later pages of a group go on with what its first page began.
    func begin(
        subID: String, environmentID: String, group: String, held: () -> Set<String>,
        finish: @escaping @Sendable (Result<String, any Error>) -> Void
    ) {
        let isNew = lock.withLock { groups[group] == nil }
        let rows = isNew ? held() : []
        lock.withLock {
            if groups[group] == nil { groups[group] = Group(held: rows) }
            open[subID] = Open(environmentID: environmentID, group: group, finish: finish)
        }
    }

    /// Notes cards of a page, and live ones: a thread that changed meanwhile is there, whatever page it is on now.
    func note(_ scopedIDs: @autoclosure () -> [String], environmentID: String) {
        let keys = lock.withLock { Set(open.values.filter { $0.environmentID == environmentID }.map(\.group)) }
        guard !keys.isEmpty else { return }
        let ids = scopedIDs()
        lock.withLock { for key in keys { groups[key]?.present.formUnion(ids) } }
    }

    /// Takes the end of a page. The cards before it are left to the list.
    func take(_ frameType: String, root: [String: Any], rawJSON: String) -> Bool {
        guard let subID = root["subId"] as? String, subID.hasPrefix(Self.subIDPrefix) else { return false }
        switch frameType {
        case "card_page": lock.withLock { open.removeValue(forKey: subID) }?.finish(.success(rawJSON))
        case "error":
            let message = LiveHostCatalogStore.nonEmpty(root["message"]) ?? GoatL10n.sourceText("The computer could not list these threads.")
            fail(subID: subID, GoatCoreError.rpcFailure(message: message))
        default: return false
        }
        return true
    }

    func fail(subID: String, _ error: any Error) { lock.withLock { open.removeValue(forKey: subID) }?.finish(.failure(error)) }

    /// The rows that a group read to its end no longer has.
    func missing(group: String) -> Set<String> {
        lock.withLock { groups.removeValue(forKey: group) }.map { $0.held.subtracting($0.present) } ?? []
    }

    /// A read that failed says nothing about the rows it did not reach.
    func forget(group: String) { lock.withLock { _ = groups.removeValue(forKey: group) } }

    func disconnect(environmentID: String) {
        let lost = lock.withLock { () -> [Open] in
            let ids = open.filter { $0.value.environmentID == environmentID }.map(\.key)
            let prefix = environmentID + "\u{0}"
            groups = groups.filter { !$0.key.hasPrefix(prefix) }
            return ids.compactMap { open.removeValue(forKey: $0) }
        }
        lost.forEach { $0.finish(.failure(GoatCoreError.environmentOffline(environmentID: environmentID))) }
    }
}

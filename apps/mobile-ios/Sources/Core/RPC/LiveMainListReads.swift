import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// How much of the main list the phone holds.
struct MainListFill: Sendable, Equatable {
    /// Every thread is here, so a number made from the list is exact.
    var isComplete = true
    var isLoading = false, hasFailed = false
    /// Beyond the limit of the background fill the next threads wait for a tap.
    var canLoadMore = false
    /// A host sends only its active threads first, and the fill brings the others.
    var isUsed = false
}

/// The end of a page: its threads, where the next one begins and the oldest update time among them.
struct MainListPage: Sendable, Equatable {
    var threadIDs: [String] = []
    var nextCursor: String?
    var oldestMs: Int64?
}

/// The page reads that are open. Their cards take the same way as every live card, in the order the host sent them. This only
/// notes which ones came, because a group that was read to its end no longer has the others.
final class LiveMainListReads: @unchecked Sendable {
    /// Not the prefix of a sheet: the core would then not save the cards.
    static let subIDPrefix = "main-list-"

    private struct Open {
        let group: FfiFillGroupId
        let finish: @Sendable (Result<MainListPage, any Error>) -> Void
        var page = MainListPage()
    }

    /// The rows a group had when its read began, and those that are still there for sure.
    private struct Group { var held: Set<String> = [], present: Set<String> = [] }

    private let lock = NSLock()
    private var open: [String: Open] = [:]
    private var groups: [FfiFillGroupId: Group] = [:]
    /// By host, the threads it sent live or removed since it began to read a group. A page that was made before that is older.
    private var changed: [String: Set<String>] = [:]
    /// The same from the thread's own computer, whose word also counts for pages of a computer that links to it.
    private var changedByOwner: Set<String> = []

    /// Later pages of a group go on with what its first page began.
    func begin(
        subID: String, group: FfiFillGroupId, held: () -> Set<String>, finish: @escaping @Sendable (Result<MainListPage, any Error>) -> Void
    ) {
        // Known first, so that a card that comes while the rows are looked up counts as present.
        let isNew = lock.withLock { () -> Bool in
            guard groups[group] == nil else { return false }
            groups[group] = Group()
            return true
        }
        let rows = isNew ? held() : []
        lock.withLock {
            if isNew { groups[group]?.held = rows }
            open[subID] = Open(group: group, finish: finish)
        }
    }

    /// Notes cards of a page, and live ones: a thread that changed meanwhile is there, whatever page it is on now. That also counts
    /// between two pages, and when another computer sent the card.
    /// Returns the cards for the list.
    func note(_ cards: [[String: Any]], subID: String?, environmentID: String, scopedIDs: @autoclosure () -> [String]) -> [[String: Any]] {
        guard lock.withLock({ !groups.isEmpty }) else { return cards }
        let ids = scopedIDs()
        lock.withLock { for key in groups.keys { groups[key]?.present.formUnion(ids) } }
        guard let subID, subID.hasPrefix(Self.subIDPrefix) else {
            noteChanged(ids, environmentID: environmentID)
            return cards
        }
        let threadIDs = cards.compactMap { LiveHostCatalogStore.nonEmpty($0["id"]) }
        let oldest = cards.compactMap { LiveGoatCoreClientFrames.parseRFC3339Ms($0["updatedAt"] as? String) }.min()
        lock.withLock {
            guard var page = open[subID]?.page else { return }
            page.threadIDs += threadIDs
            page.oldestMs = [page.oldestMs, oldest].compactMap { $0 }.min()
            open[subID]?.page = page
        }
        let newer = lock.withLock { changedByOwner.union(changed[environmentID] ?? []) }
        guard !newer.isEmpty, ids.count == cards.count else { return cards }
        return zip(cards, ids).filter { !newer.contains($0.1) }.map(\.0)
    }

    /// A page that is on its way may still have the thread. It stays away until the host sends it again, which is live.
    func noteRemoved(_ scopedID: String, environmentID: String) { noteChanged([scopedID], environmentID: environmentID) }

    private func noteChanged(_ ids: [String], environmentID: String) {
        lock.withLock {
            guard !groups.isEmpty else { return }
            changedByOwner.formUnion(ids.filter { HostScopedThreadID.environmentID(from: $0) == environmentID })
            if groups.keys.contains(where: { $0.hostId == environmentID }) { changed[environmentID, default: []].formUnion(ids) }
        }
    }

    private func clearChangesLocked() {
        let hosts = Set(groups.keys.map(\.hostId))
        changed = changed.filter { hosts.contains($0.key) }
        if hosts.isEmpty { changedByOwner = [] }
    }

    /// Takes the end of a page, and what still comes of one that nobody waits for: it was asked for before a reset or gave up, and
    /// its group is read again. The cards of an open page are left to the list.
    func take(_ frameType: String, root: [String: Any]) -> Bool {
        guard let subID = root["subId"] as? String, subID.hasPrefix(Self.subIDPrefix) else { return false }
        switch frameType {
        case "card_changed", "cards_changed": return lock.withLock { open[subID] == nil }
        case "card_page":
            guard let read = lock.withLock({ open.removeValue(forKey: subID) }) else { return true }
            var page = read.page
            page.nextCursor = LiveHostCatalogStore.nonEmpty((root["pages"] as? [[String: Any]])?.first?["before"])
            read.finish(.success(page))
        case "error":
            let message = LiveHostCatalogStore.nonEmpty(root["message"]) ?? GoatL10n.sourceText("The computer could not list these threads.")
            fail(subID: subID, GoatCoreError.rpcFailure(message: message))
        default: return false
        }
        return true
    }

    func fail(subID: String, _ error: any Error) { lock.withLock { open.removeValue(forKey: subID) }?.finish(.failure(error)) }

    /// The rows that a group read to its end no longer has.
    func missing(from group: FfiFillGroupId) -> Set<String> {
        lock.withLock {
            defer { clearChangesLocked() }
            return groups.removeValue(forKey: group)
        }.map { $0.held.subtracting($0.present) } ?? []
    }

    /// A host, or a machine that is linked to it, with the id the phone uses for it.
    struct Source {
        let hostID: String, node: (id: String, machineID: String)?
        init(hostID: String, node: (id: String, machineID: String)? = nil) { (self.hostID, self.node) = (hostID, node) }
        func has(_ group: FfiFillGroupId) -> Bool { group.hostId == hostID && (node == nil || group.nodeId == node?.id) }
    }

    /// For a source that starts over: its groups are read again from their first page. What it sent before is older than those pages.
    /// A page that failed is asked for again, and the ones before it still count.
    func forget(_ source: Source) {
        lock.withLock {
            groups = groups.filter { !source.has($0.key) }
            if let node = source.node {
                changed[source.hostID] = changed[source.hostID]?.filter { HostScopedThreadID.environmentID(from: $0) != node.machineID }
            } else {
                changed[source.hostID] = nil
                changedByOwner = changedByOwner.filter { HostScopedThreadID.environmentID(from: $0) != source.hostID }
            }
            clearChangesLocked()
        }
    }

    /// Ends the open pages of a source that starts over.
    func end(_ source: Source) {
        forget(source)
        let lost = lock.withLock { open.filter { source.has($0.value.group) }.map(\.key).compactMap { open.removeValue(forKey: $0) } }
        lost.forEach { $0.finish(.failure(GoatCoreError.environmentOffline(environmentID: $0.group.hostId))) }
    }
}

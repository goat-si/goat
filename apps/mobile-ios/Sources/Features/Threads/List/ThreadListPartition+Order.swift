import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// What orders the threads of the main list (web `SidebarOrganizePanel.tsx` `THREAD_SORT_OPTIONS`, under web's names).
public enum ThreadListSort: String, Codable, CaseIterable, Sendable, Identifiable {
    case lastActivity = "updated_at", created = "created_at"

    public var id: String { rawValue }

    /// An order that a later version saved reads as the default one, and leaves the other saved choices alone.
    public init(from decoder: any Decoder) throws {
        self = ThreadListSort(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .lastActivity
    }
}

extension ThreadListPartition {
    /// The order of Settled. The rule is in the core, which the web's own cases check.
    static func ordered(_ threads: [ThreadSummary], by sort: ThreadListSort) -> [ThreadSummary] {
        guard threads.count > 1 else { return threads }
        func ms(_ date: Date?) -> Int64? { date.map { Int64(saturating: ($0.timeIntervalSince1970 * 1000).rounded()) } }
        let places = orderThreads(
            threads: threads.map {
                FfiOrderedThread(id: HostScopedThreadID.rawThreadID(from: $0.id), createdMs: ms($0.createdAt), updatedMs: ms($0.cardUpdatedAt ?? $0.updatedAt))
            },
            order: sort == .created ? .created : .lastActivity
        )
        return places.map { threads[Int($0)] }
    }
}

extension ThreadsViewModel {
    /// Saved on this phone.
    var sort: ThreadListSort {
        get { preferences.sort }
        set { preferences.sort = newValue }
    }
}

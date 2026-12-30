import Foundation

/// The Threads list: which rows it has, in which section, and in what order. The rules are in the shared core
/// (crates/goat2-client-core/src/domains/thread_groups), which Android uses too. ThreadListPartition+Core.swift calls it.
public enum ThreadListPartition {
    /// Ordinary rows on page 1.
    public static let previewCount = 10
    /// Ordinary rows that each Show more adds.
    public static let pageCount = 20
}

/// Builds layouts and remembers the last good one, which stays on screen when the core fails.
final class ThreadListLayoutBuilder: @unchecked Sendable {
    /// What the person chose to see. A layout of another choice is no answer to this one.
    private struct Scope: Equatable { let machineID, projectName: String?, isSearch, isByProject: Bool }

    private let partition: @Sendable (ThreadListPartitionInput) -> ThreadListLayout
    private let lock = NSLock()
    private var lastGood: (scope: Scope, layout: ThreadListLayout)?

    init(partition: @escaping @Sendable (ThreadListPartitionInput) -> ThreadListLayout = { ThreadListPartition.build($0) }) {
        self.partition = partition
    }

    func build(_ input: ThreadListPartitionInput) -> ThreadListLayout {
        let layout = partition(input)
        let scope = Scope(
            machineID: input.machineID, projectName: input.projectName,
            isSearch: !input.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, isByProject: input.projectView != nil
        )
        return lock.withLock {
            guard layout.hasFailed else {
                lastGood = (scope, layout)
                return layout
            }
            guard let lastGood, lastGood.scope == scope else {
                GoatCoreLog.error("thread list: the core failed on \(input.threads.count) threads, and there is no earlier list to show")
                return layout
            }
            GoatCoreLog.error("thread list: the core failed on \(input.threads.count) threads, so the last good list stays")
            var kept = lastGood.layout
            kept.hasFailed = true
            return kept
        }
    }
}

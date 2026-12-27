import Foundation

/// The rows of the main list that page reads keep up to date.
extension LiveGoatCoreClientFrames {
    /// Threads under no other one that wait for nobody. The page reads bring them, so a first answer without them says nothing.
    static func isQuietMainRow(_ thread: ThreadSummary) -> Bool {
        thread.isTopLevelRoot && !thread.isArchived && thread.botSession != true && thread.botID == nil && thread.sideChatOfThreadID == nil
            && ![.approval, .input, .working, .waiting].contains(thread.status)
    }

    /// The rows that the phone holds of one group.
    func heldMainRows(environmentID: String, machineID: String, projectID: String?) -> Set<String> {
        lock.withLock {
            Set((cardsByEnv[environmentID] ?? [:]).filter { _, entry in
                let thread = entry.summary
                return thread.machineID == machineID && Self.isQuietMainRow(thread) && (projectID ?? "") == thread.projectID
            }.keys)
        }
    }

    /// Removes rows that their group no longer has, except a pinned, running or open one. True when a row went.
    func dropMainRows(_ missing: Set<String>, environmentID: String) -> Set<String> {
        let gone = lock.withLock {
            missing.filter { id in
                guard let thread = cardsByEnv[environmentID]?[id]?.summary else { return false }
                return Self.isQuietMainRow(thread) && !thread.isPinned
            }
        }.filter { id in
            shouldNotifyCardThreadChanged?(HostScopedThreadID.environmentID(from: id) ?? environmentID, HostScopedThreadID.rawThreadID(from: id)) != true
        }
        guard !gone.isEmpty else { return [] }
        removeHeldCards(Array(gone), environmentID: environmentID)
        return gone
    }
}

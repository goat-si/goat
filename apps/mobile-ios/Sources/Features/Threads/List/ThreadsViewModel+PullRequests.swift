import Foundation

/// The row badge's data (P6G4-12). RN reads the thread shell's `pullRequests`; `FfiThreadSummary` has none, so the
/// list asks `loadThreadLinkedPullRequests` for each listed thread (missing host field: the thread's pull request
/// links on the list summary).
extension ThreadsViewModel {
    /// Per-thread TTL for linked PR lookups so sheet dismissals and list updates do not
    /// re-storm 24 `thread_pull_request` RPCs across 21 hosts within 60 seconds.
    public static let linkedPullRequestTTL: TimeInterval = 60

    /// Changes whenever the rows' lifecycle and pull request links must be read again: other threads listed, or a
    /// workspace update (RN re-reads the thread shell on every update).
    public func rowDataKey(threads: [ThreadSummary]) -> String {
        threads.map(\.id).joined(separator: ",") + "|\(hostRevision)|\(rowDataToken)|\(liveLifecycleToken)"
    }

    /// Separate key for slower per-thread PR link lookups so rapid live `card_changed` frames refresh
    /// fast in-memory lifecycle state without cancelling or spamming PR RPCs.
    public func pullRequestsDataKey(threads: [ThreadSummary]) -> String {
        threads.map(\.id).joined(separator: ",") + "|\(rowDataToken)"
    }

    /// A sheet closed or a pushed screen popped: what it did (link or unlink a pull request, settle, rename) may not
    /// reach the workspace snapshot, so the rows read their data again (RN re-reads the thread shell on every update).
    public func noteNavigation(presentations: Int, pathDepth: Int) {
        let previous = navigationDepth
        navigationDepth = (presentations, pathDepth)
        if presentations < previous.presentations || pathDepth < previous.path { rowDataToken &+= 1 }
    }

    /// Invalidates cached PR TTL timestamps for a specific thread (or all threads if `threadID == nil`).
    public func invalidateLinkedPullRequests(for threadID: String? = nil) {
        if let threadID {
            linkedPullRequestLoadedAt.removeValue(forKey: threadID)
        } else {
            linkedPullRequestLoadedAt.removeAll()
        }
    }

    /// Reads the listed rows' lifecycle and linked pull requests again (first load, workspace update, refresh).
    public func refreshRowData(threads: [ThreadSummary], client: any GoatCoreClientProtocol) async {
        await loadLifecycle(threads: threads, client: client)
        await loadLinkedPullRequests(threads: threads, client: client, forceRefresh: true)
    }

    public func loadLinkedPullRequests(
        threads: [ThreadSummary],
        client: any GoatCoreClientProtocol,
        forceRefresh: Bool = false
    ) async {
        linkedPullRequestGeneration &+= 1
        let generation = linkedPullRequestGeneration
        let currentNow = now()
        // Cap concurrent & total `thread_pull_request` RPCs so 21 machines / 1,000+ threads never
        // exhaust Rust `rpc_pending_requests (limit 256)` (`P0-09`), and enforce a 60s per-thread TTL
        // so unrelated sheet/navigation pops do not re-fetch all 24 threads.
        let topRefs = threads
            .filter { !$0.isArchived }
            .sorted { ($0.updatedAt ?? .distantPast) > ($1.updatedAt ?? .distantPast) }
            .prefix(24)
            .map { GoatThreadRef(environmentId: $0.machineID, threadId: $0.id) }
        let refs: [GoatThreadRef]
        if forceRefresh {
            refs = topRefs
        } else {
            refs = topRefs.filter { ref in
                guard linkedPullRequests[ref.threadId] != nil,
                      let fetchedAt = linkedPullRequestLoadedAt[ref.threadId] else {
                    return true
                }
                return currentNow.timeIntervalSince(fetchedAt) >= Self.linkedPullRequestTTL
            }
        }
        guard !refs.isEmpty else {
            lastPRLoadedRowDataToken = rowDataToken
            return
        }
        var fetched: [(String, [ThreadLinkedPullRequestRecord])] = []
        let maxConcurrent = 3
        await withTaskGroup(of: (String, [ThreadLinkedPullRequestRecord]?).self) { group in
            var idx = 0
            func enqueue() {
                guard idx < refs.count else { return }
                let ref = refs[idx]
                idx += 1
                group.addTask { (ref.threadId, try? await client.loadThreadLinkedPullRequests(thread: ref)) }
            }
            for _ in 0..<min(maxConcurrent, refs.count) { enqueue() }
            for await (id, links) in group {
                if let links {
                    fetched.append((id, links))
                }
                enqueue()
            }
        }
        guard generation == linkedPullRequestGeneration, !Task.isCancelled else { return }
        lastPRLoadedRowDataToken = rowDataToken
        var updatedLinks = linkedPullRequests
        for (id, links) in fetched {
            updatedLinks[id] = links
            linkedPullRequestLoadedAt[id] = currentNow
        }
        if linkedPullRequests != updatedLinks {
            linkedPullRequests = updatedLinks
        }
    }
}

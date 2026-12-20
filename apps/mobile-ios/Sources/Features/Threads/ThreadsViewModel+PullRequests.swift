import Foundation

/// The row badge's data (P6G4-12). RN reads the thread shell's `pullRequests`; `FfiThreadSummary` has none, so the
/// list asks `loadThreadLinkedPullRequests` for each listed thread (missing host field: the thread's pull request
/// links on the list summary).
extension ThreadsViewModel {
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
        let forceRefreshAll = forceRefresh || lastPRLoadedRowDataToken != rowDataToken
        // Cap concurrent & total `thread_pull_request` RPCs so 19+ machines / 300+ threads never
        // exhaust Rust `rpc_pending_requests (limit 256)` (`P0-09`), and reuse cached entries when
        // only list membership changed without an explicit refresh/navigation return.
        let topRefs = threads
            .filter { !$0.isArchived }
            .sorted { ($0.updatedAt ?? .distantPast) > ($1.updatedAt ?? .distantPast) }
            .prefix(24)
            .map { GoatThreadRef(environmentId: $0.machineID, threadId: $0.id) }
        let refs = forceRefreshAll
            ? topRefs
            : topRefs.filter { linkedPullRequests[$0.threadId] == nil }
        guard !refs.isEmpty else {
            lastPRLoadedRowDataToken = rowDataToken
            return
        }
        var loaded = linkedPullRequests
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
                if let links { loaded[id] = links }
                enqueue()
            }
        }
        guard generation == linkedPullRequestGeneration, !Task.isCancelled else { return }
        lastPRLoadedRowDataToken = rowDataToken
        linkedPullRequests = loaded
    }
}

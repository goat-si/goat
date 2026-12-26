import Foundation

extension PreviewGoatCoreClient {
    // MARK: - Thread chrome

    /// Deterministic header data for previews and demos: reads the same `previewGitStatusUnsafe(for:)` source
    /// as `loadThreadGitStatus` (P14B-06) so the header Git menu and Git overview sheet always agree for both
    /// seeded and unseeded threads. The project is the thread record's own so Preview has one project-id space
    /// (P10T1-10); an unknown thread has none.
    public func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot {
        try checkForcedError()
        // The demo has no repository behind its threads, so the header offers nothing that needs one.
        if demoMode != nil { return ThreadChromeSnapshot(threadID: threadID) }
        let (projectId, liveStatus): (String?, ThreadGitStatusSnapshot) = lock.withLock {
            (resolvedPreviewProjectIDUnsafe(for: threadID), previewGitStatusUnsafe(for: threadID))
        }

        let openCR: ThreadOpenChangeRequest? = liveStatus.pr.flatMap { pr in
            guard pr.state == "open", let number = pr.number, let url = pr.url else { return nil }
            return ThreadOpenChangeRequest(number: number, url: url)
        }
        let gitStatus = ThreadGitStatusSummary(
            isRepo: liveStatus.isRepo,
            refName: liveStatus.refName,
            hasWorkingTreeChanges: liveStatus.hasWorkingTreeChanges,
            changedFileCount: liveStatus.workingTreeFiles.count,
            aheadCount: liveStatus.aheadCount,
            behindCount: liveStatus.behindCount,
            aheadOfDefaultCount: liveStatus.aheadOfDefaultCount,
            hasUpstream: liveStatus.hasUpstream,
            hasPrimaryRemote: liveStatus.hasPrimaryRemote,
            isDefaultRef: liveStatus.isDefaultRef,
            openChangeRequest: openCR,
            terminology: ChangeRequestTerminology.forProvider(liveStatus.sourceControlProviderKind),
            canCreateChangeRequest: liveStatus.sourceControlProviderKind != .unknown
        )

        return ThreadChromeSnapshot(
            threadID: threadID,
            projectId: projectId,
            currentBranch: liveStatus.refName,
            gitStatus: gitStatus,
            gitPullSupported: liveStatus.capabilities.gitPullSupported,
            canWriteSourceControl: liveStatus.capabilities.canWriteSourceControl,
            canOpenFiles: true,
            canOpenTerminal: true,
            canOperateTerminal: true,
            projectScripts: [
                ThreadProjectScript(id: "test", label: "Test", command: "pnpm test", symbolName: "flask"),
                ThreadProjectScript(id: "dev", label: "Dev server", command: "pnpm dev"),
            ],
            terminalSessions: [
                ThreadTerminalSessionSummary(id: "term-1", displayLabel: "Terminal 1", subtitle: "Running · goat2", isLive: true),
            ],
            board: ThreadBoardEntrySummary(boardID: "board-\(threadID)", needsYou: 1, active: 2),
            sideChat: .mainThread(canOpen: true),
            canReadComputerUseHistory: true,
            followAvailable: true
        )
    }
}

extension PreviewGoatCoreClient: ThreadHistorySearchClient {
    public var supportsHistorySearch: Bool { true }

    public func searchThreadHistory(
        environmentID: String?,
        threadID: String,
        query: String,
        scope: HistorySearchScope
    ) async throws -> HistorySearchResult {
        try checkForcedError()
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 2 else { return .empty }
        let hits: [HistorySearchHit] = lock.withLock {
            let candidateThreadIDs: [String]
            switch scope {
            case .thread, .subtree:
                candidateThreadIDs = [threadID]
            case .all:
                candidateThreadIDs = Array(messagesByThreadID.keys).sorted()
            }
            var results: [HistorySearchHit] = []
            let allThreads = snapshot.threads + page2Threads + Array(sideChatChildByParentID.values) + agentChildren.all
            for tid in candidateThreadIDs {
                let summary = allThreads.first(where: { $0.id == tid })
                let title = summary?.title ?? tid
                if scope == .all, title.localizedCaseInsensitiveContains(trimmed) {
                    results.append(HistorySearchHit(
                        threadId: tid,
                        title: title,
                        source: .title,
                        snippet: title,
                        messageId: nil,
                        messageCreatedAt: nil,
                        hostName: summary?.machineName
                    ))
                }
                for message in messagesByThreadID[tid] ?? [] where !message.body.isEmpty {
                    guard message.body.localizedCaseInsensitiveContains(trimmed) else { continue }
                    let source: HistorySearchHitSource = message.role == .user ? .user : .assistant
                    results.append(HistorySearchHit(
                        threadId: tid,
                        title: title,
                        source: source,
                        snippet: message.body,
                        messageId: message.id,
                        messageCreatedAt: nil,
                        hostName: summary?.machineName
                    ))
                    if results.count >= HistorySearchWire.pageSize {
                        return results
                    }
                }
            }
            return results
        }
        return HistorySearchResult(hits: hits, localOnly: scope != .all, truncated: false, indexComplete: true)
    }
}

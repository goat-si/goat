import Foundation

extension PreviewGoatCoreClient {
    // MARK: - Thread chrome

    /// Deterministic header data for previews and demos: reads the live `reviewAndGit` status when a thread
    /// is seeded or mutated (so header quick actions stay in sync after Git actions), falling back to a
    /// feature branch with local changes and two commits ahead. The project is the thread record's own so
    /// Preview has one project-id space (P10T1-10); an unknown thread has none.
    public func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot {
        try checkForcedError()
        let (projectId, liveStatus): (String?, ThreadGitStatusSnapshot?) = lock.withLock {
            let allThreads = snapshot.threads + page2Threads + Array(sideChatChildByParentID.values) + agentChildren.all
            let resolvedProjectID = allThreads.first(where: { $0.id == threadID })?.projectID
            let nonEmptyProjectID = resolvedProjectID.flatMap { $0.isEmpty ? nil : $0 }
            return (nonEmptyProjectID, reviewAndGit.statusByThread[threadID])
        }

        let branch: String?
        let gitStatus: ThreadGitStatusSummary
        let gitPullSupported: Bool
        let canWriteSourceControl: Bool

        if let liveStatus {
            branch = liveStatus.refName
            let openCR: ThreadOpenChangeRequest? = liveStatus.pr.flatMap { pr in
                guard pr.state == "open", let number = pr.number, let url = pr.url else { return nil }
                return ThreadOpenChangeRequest(number: number, url: url)
            }
            gitStatus = ThreadGitStatusSummary(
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
            gitPullSupported = liveStatus.capabilities.gitPullSupported
            canWriteSourceControl = liveStatus.capabilities.canWriteSourceControl
        } else {
            let defaultBranch = "goat/thread-chrome"
            branch = defaultBranch
            gitStatus = ThreadGitStatusSummary(
                refName: defaultBranch,
                hasWorkingTreeChanges: true,
                changedFileCount: 3,
                aheadCount: 2,
                hasUpstream: true,
                hasPrimaryRemote: true,
                openChangeRequest: nil
            )
            gitPullSupported = true
            canWriteSourceControl = true
        }

        return ThreadChromeSnapshot(
            threadID: threadID,
            projectId: projectId,
            currentBranch: branch,
            gitStatus: gitStatus,
            gitPullSupported: gitPullSupported,
            canWriteSourceControl: canWriteSourceControl,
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

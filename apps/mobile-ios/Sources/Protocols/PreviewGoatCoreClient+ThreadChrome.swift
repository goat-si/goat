import Foundation

extension PreviewGoatCoreClient {
    // MARK: - Thread chrome

    /// Deterministic header data for previews and demos: a feature branch with local changes and two
    /// commits ahead, a project with scripts, one running terminal and a board. The project is the thread
    /// record's own, so the Preview has one project-id space (P10T1-10); an unknown thread has none.
    public func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot {
        try checkForcedError()
        let projectId: String? = lock.withLock {
            let allThreads = snapshot.threads + page2Threads + Array(sideChatChildByParentID.values)
            guard let projectID = allThreads.first(where: { $0.id == threadID })?.projectID,
                  !projectID.isEmpty else { return nil }
            return projectID
        }
        let branch: String
        let openCR: ThreadOpenChangeRequest?
        switch threadID {
        case "thr-keychain":
            branch = "goat2_nt_ios_s12_pull_requests"
            openCR = ThreadOpenChangeRequest(number: 6528, url: "https://github.com/goat-si/goat/pull/6528")
        case "thr-ci-nightly":
            branch = "feat/cellular-backoff"
            openCR = ThreadOpenChangeRequest(number: 6540, url: "https://github.com/goat-si/pen/pull/6540")
        default:
            branch = "goat/thread-chrome"
            openCR = nil
        }
        return ThreadChromeSnapshot(
            threadID: threadID,
            projectId: projectId,
            currentBranch: branch,
            gitStatus: ThreadGitStatusSummary(
                refName: branch,
                hasWorkingTreeChanges: threadID != "thr-keychain",
                changedFileCount: threadID == "thr-keychain" ? 0 : 3,
                aheadCount: threadID == "thr-keychain" ? 0 : 2,
                hasUpstream: true,
                hasPrimaryRemote: true,
                openChangeRequest: openCR
            ),
            gitPullSupported: true,
            canWriteSourceControl: true,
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

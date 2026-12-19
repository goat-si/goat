import Foundation

extension PreviewGoatCoreClient {
    // MARK: - Thread chrome

    /// Deterministic header data for previews and demos: a feature branch with local changes and two
    /// commits ahead, a project with scripts, one running terminal and a board.
    public func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot {
        try checkForcedError()
        return ThreadChromeSnapshot(
            threadID: threadID,
            projectId: "proj-goat",
            currentBranch: "goat/thread-chrome",
            gitStatus: ThreadGitStatusSummary(
                refName: "goat/thread-chrome",
                hasWorkingTreeChanges: true,
                changedFileCount: 3,
                aheadCount: 2,
                hasUpstream: true,
                hasPrimaryRemote: true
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

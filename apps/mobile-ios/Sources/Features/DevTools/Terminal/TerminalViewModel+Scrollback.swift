import Foundation

/// Keeps the text a terminal holds in memory within its own scrollback limit.
extension TerminalViewModel {
    static func clampedSnapshot(_ snap: TerminalSnapshot) -> TerminalSnapshot {
        TerminalSnapshot(
            revision: snap.revision,
            activeSessionID: snap.activeSessionID,
            resizeDebounceMs: snap.resizeDebounceMs,
            sessions: snap.sessions.map(clampedSession)
        )
    }

    static func clampedSession(_ session: TerminalSessionItem) -> TerminalSessionItem {
        let cap = max(1, session.metadata.scrollbackLimit)
        guard session.outputLines.count > cap else { return session }
        let bounded = Array(session.outputLines.suffix(cap))
        return TerminalSessionItem(
            sessionID: session.sessionID,
            environmentID: session.environmentID,
            threadID: session.threadID,
            cwd: session.cwd,
            worktreePath: session.worktreePath,
            status: session.status,
            exitCode: session.exitCode,
            dimensions: session.dimensions,
            metadata: TerminalMetadata(
                title: session.metadata.title,
                scrollbackLines: bounded.count,
                scrollbackLimit: session.metadata.scrollbackLimit,
                altScreen: session.metadata.altScreen,
                bellCount: session.metadata.bellCount,
                lastOutputAtMs: session.metadata.lastOutputAtMs
            ),
            reconnectGeneration: session.reconnectGeneration,
            cursor: session.cursor,
            outputLines: bounded
        )
    }
}

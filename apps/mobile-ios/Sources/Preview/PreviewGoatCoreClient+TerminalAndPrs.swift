import Foundation

extension PreviewGoatCoreClient {
    // MARK: - Terminal

    public func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error> {
        try checkForcedError()
        let exists = lock.withLock { devSurfaces.terminalSessions.contains { $0.sessionID == sessionID } }
        guard exists else { throw GoatCoreError.rpcFailure(message: "Terminal session not found.") }
        let recording = "\u{1B}[?1049h\u{1B}[2J\u{1B}[H\u{1B}[36mGOAT terminal\u{1B}[0m\u{1B}[2;1H\u{1B}[32m✓ Connected\u{1B}[0m\u{1B}[?1049l\u{1B}[36mdev@goat\u{1B}[0m ~/workspace % \u{1B}[32mswift test\u{1B}[0m\r\nAll tests passed.\r\n$ "
        return AsyncThrowingStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            continuation.yield(Data(recording.utf8))
            continuation.finish()
        }
    }

    public func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
        try checkForcedError()
        return lock.withLock {
            TerminalSnapshot(
                revision: devSurfaces.terminalRevision,
                activeSessionID: devSurfaces.activeTerminalSessionID,
                sessions: devSurfaces.terminalSessions
            )
        }
    }

    public func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        try checkForcedError()
        return try lock.withLock {
            guard devSurfaces.terminalSessions.contains(where: { $0.sessionID == sessionID }) else {
                throw GoatCoreError.rpcFailure(message: "Terminal session '\(sessionID)' not found.")
            }
            devSurfaces.activeTerminalSessionID = sessionID
            devSurfaces.terminalRevision &+= 1
            return TerminalSnapshot(
                revision: devSurfaces.terminalRevision,
                activeSessionID: devSurfaces.activeTerminalSessionID,
                sessions: devSurfaces.terminalSessions
            )
        }
    }

    public func createTerminalSession(
        threadID: String?,
        cwd: String?,
        title: String?
    ) async throws -> TerminalSessionItem {
        try checkForcedError()
        return lock.withLock {
            devSurfaces.nextLineCounter += 1
            let id = "term-\(devSurfaces.nextLineCounter)"
            let resolvedCwd = cwd ?? "/Users/jun/Developer/goat"
            let session = TerminalSessionItem(
                sessionID: id,
                environmentID: snapshot.activeMachine?.id ?? "mac-studio",
                threadID: threadID ?? "thr-ios-scaffold",
                cwd: resolvedCwd,
                status: .running,
                metadata: TerminalMetadata(
                    title: title ?? "zsh · \(devSurfaces.terminalSessions.count + 1)",
                    scrollbackLines: 1,
                    scrollbackLimit: 500
                ),
                outputLines: [
                    TerminalOutputLine(id: "\(id)-boot", text: "\u{1B}[32mConnected to \(resolvedCwd)\u{1B}[0m"),
                ]
            )
            devSurfaces.terminalSessions.append(session)
            devSurfaces.activeTerminalSessionID = id
            devSurfaces.terminalRevision &+= 1
            return session
        }
    }

    public func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem {
        try checkForcedError()
        return try lock.withLock {
            guard let idx = devSurfaces.terminalSessions.firstIndex(where: { $0.sessionID == sessionID }) else {
                throw GoatCoreError.rpcFailure(message: "Terminal session '\(sessionID)' not found.")
            }
            let current = devSurfaces.terminalSessions[idx]
            guard current.status.isInteractive else {
                throw GoatCoreError.rpcFailure(message: "Session '\(current.metadata.title)' is \(current.status.label.lowercased()). Reconnect before sending input.")
            }
            var lines = current.outputLines
            let appendedTexts = Self.simulateTerminalOutput(for: input, cwd: current.cwd)
            for text in appendedTexts {
                devSurfaces.nextLineCounter += 1
                lines.append(TerminalOutputLine(id: "ln-\(devSurfaces.nextLineCounter)", text: text))
            }
            let cap = max(1, current.metadata.scrollbackLimit)
            if lines.count > cap {
                lines = Array(lines.suffix(cap))
            }
            let updatedMeta = TerminalMetadata(
                title: current.metadata.title,
                scrollbackLines: lines.count,
                scrollbackLimit: current.metadata.scrollbackLimit,
                altScreen: current.metadata.altScreen,
                bellCount: current.metadata.bellCount,
                lastOutputAtMs: current.metadata.lastOutputAtMs
            )
            let updated = TerminalSessionItem(
                sessionID: current.sessionID,
                environmentID: current.environmentID,
                threadID: current.threadID,
                cwd: current.cwd,
                status: current.status,
                exitCode: current.exitCode,
                dimensions: current.dimensions,
                metadata: updatedMeta,
                reconnectGeneration: current.reconnectGeneration,
                cursor: TerminalCursor(epoch: current.cursor.epoch, byteOffset: current.cursor.byteOffset + UInt64(input.utf8.count)),
                outputLines: lines
            )
            devSurfaces.terminalSessions[idx] = updated
            devSurfaces.terminalRevision &+= 1
            return updated
        }
    }

    public func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem {
        try checkForcedError()
        return try lock.withLock {
            guard let idx = devSurfaces.terminalSessions.firstIndex(where: { $0.sessionID == sessionID }) else {
                throw GoatCoreError.rpcFailure(message: "Terminal session '\(sessionID)' not found.")
            }
            let current = devSurfaces.terminalSessions[idx]
            let updated = TerminalSessionItem(
                sessionID: current.sessionID,
                environmentID: current.environmentID,
                threadID: current.threadID,
                cwd: current.cwd,
                status: current.status,
                exitCode: current.exitCode,
                dimensions: current.dimensions,
                metadata: TerminalMetadata(
                    title: current.metadata.title,
                    scrollbackLines: 0,
                    scrollbackLimit: current.metadata.scrollbackLimit,
                    altScreen: current.metadata.altScreen,
                    bellCount: current.metadata.bellCount,
                    lastOutputAtMs: current.metadata.lastOutputAtMs
                ),
                reconnectGeneration: current.reconnectGeneration,
                cursor: current.cursor,
                outputLines: []
            )
            devSurfaces.terminalSessions[idx] = updated
            devSurfaces.terminalRevision &+= 1
            return updated
        }
    }

    public func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
        try checkForcedError()
        return try lock.withLock {
            guard let idx = devSurfaces.terminalSessions.firstIndex(where: { $0.sessionID == sessionID }) else {
                throw GoatCoreError.rpcFailure(message: "Terminal session '\(sessionID)' not found.")
            }
            let current = devSurfaces.terminalSessions[idx]
            let nextGen = current.reconnectGeneration + 1
            devSurfaces.nextLineCounter += 1
            var lines = current.outputLines
            lines.append(TerminalOutputLine(id: "ln-\(devSurfaces.nextLineCounter)", text: "\u{1B}[32mReconnected (generation \(nextGen))\u{1B}[0m"))
            let cap = max(1, current.metadata.scrollbackLimit)
            if lines.count > cap { lines = Array(lines.suffix(cap)) }
            let updated = TerminalSessionItem(
                sessionID: current.sessionID,
                environmentID: current.environmentID,
                threadID: current.threadID,
                cwd: current.cwd,
                status: .running,
                exitCode: nil,
                dimensions: current.dimensions,
                metadata: TerminalMetadata(
                    title: current.metadata.title,
                    scrollbackLines: lines.count,
                    scrollbackLimit: current.metadata.scrollbackLimit,
                    altScreen: current.metadata.altScreen,
                    bellCount: current.metadata.bellCount,
                    lastOutputAtMs: current.metadata.lastOutputAtMs
                ),
                reconnectGeneration: nextGen,
                cursor: TerminalCursor(epoch: current.cursor.epoch + 1, byteOffset: current.cursor.byteOffset),
                outputLines: lines
            )
            devSurfaces.terminalSessions[idx] = updated
            devSurfaces.terminalRevision &+= 1
            return updated
        }
    }

    public func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        try checkForcedError()
        return try lock.withLock {
            guard devSurfaces.terminalSessions.contains(where: { $0.sessionID == sessionID }) else {
                throw GoatCoreError.rpcFailure(message: "Terminal session '\(sessionID)' not found.")
            }
            devSurfaces.terminalSessions.removeAll { $0.sessionID == sessionID }
            if devSurfaces.activeTerminalSessionID == sessionID {
                devSurfaces.activeTerminalSessionID = devSurfaces.terminalSessions.first?.sessionID
            }
            devSurfaces.terminalRevision &+= 1
            return TerminalSnapshot(
                revision: devSurfaces.terminalRevision,
                activeSessionID: devSurfaces.activeTerminalSessionID,
                sessions: devSurfaces.terminalSessions
            )
        }
    }

    public func terminalAccess(environmentID: String) async throws -> TerminalAccess {
        try checkForcedError()
        return TerminalAccess(canRead: true, canOperate: true, isMac: true)
    }

    public func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot {
        try checkForcedError()
        return lock.withLock {
            if !devSurfaces.terminalSessions.contains(where: { $0.sessionID == terminalID }) {
                let session = TerminalSessionItem(
                    sessionID: terminalID, environmentID: snapshot.activeMachine?.id ?? "preview",
                    threadID: threadID ?? "preview", cwd: "/workspace", status: .running,
                    metadata: TerminalMetadata(title: terminalID, scrollbackLines: 0), outputLines: []
                )
                devSurfaces.terminalSessions.append(session)
            }
            devSurfaces.activeTerminalSessionID = terminalID
            devSurfaces.terminalRevision &+= 1
            return TerminalSnapshot(revision: devSurfaces.terminalRevision, activeSessionID: terminalID,
                                    sessions: devSurfaces.terminalSessions)
        }
    }

    public func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem {
        try checkForcedError()
        return try lock.withLock {
            guard cols > 0, rows > 0, let index = devSurfaces.terminalSessions.firstIndex(where: { $0.sessionID == sessionID }) else {
                throw GoatCoreError.rpcFailure(message: "Invalid terminal or dimensions")
            }
            let old = devSurfaces.terminalSessions[index]
            let updated = TerminalSessionItem(sessionID: old.sessionID, environmentID: old.environmentID,
                threadID: old.threadID, cwd: old.cwd, status: old.status, exitCode: old.exitCode,
                dimensions: TerminalDimensions(cols: cols, rows: rows), metadata: old.metadata,
                reconnectGeneration: old.reconnectGeneration, cursor: old.cursor, outputLines: old.outputLines)
            devSurfaces.terminalSessions[index] = updated
            devSurfaces.terminalRevision &+= 1
            return updated
        }
    }

    public func runTerminalProjectScript(threadID: String?, scriptID: String) async throws -> TerminalSnapshot {
        try checkForcedError()
        guard scriptID == "build" else { throw GoatCoreError.rpcFailure(message: "Project script not found.") }
        return try await openTerminal(threadID: threadID, terminalID: "preview-script-build")
    }

    public func loadTerminalLauncherSnapshot() async throws -> TerminalLauncherSnapshot {
        try checkForcedError()
        return lock.withLock {
            guard !snapshot.machines.isEmpty else {
                return TerminalLauncherSnapshot(
                    machines: [],
                    threads: [],
                    executionConfig: TerminalLauncherExecutionConfig(primaryEnvironmentId: nil)
                )
            }
            let primaryId = snapshot.activeMachine?.id ?? snapshot.machines.first?.id ?? "mac-studio"
            let primaryName = snapshot.activeMachine?.name ?? snapshot.machines.first?.name ?? "Mac Studio"
            let directMachines: [TerminalLauncherMachineInfo] = snapshot.machines.map { machine in
                TerminalLauncherMachineInfo(
                    id: machine.id,
                    nodeId: machine.id,
                    label: machine.name,
                    transportEnvironmentId: machine.id,
                    isAwake: machine.status == .online || machine.status == .degraded,
                    canOperateTerminal: true
                )
            }
            let linkedMachine = TerminalLauncherMachineInfo(
                id: TerminalLauncherLogic.remoteMachineKey(environmentId: primaryId, nodeId: "cc-05"),
                nodeId: "cc-05",
                label: "cc-05",
                transportEnvironmentId: primaryId,
                isAwake: true,
                canOperateTerminal: true
            )
            let allMachines = directMachines + [linkedMachine]
            let demoThreads: [TerminalLauncherThreadInfo] = [
                TerminalLauncherThreadInfo(
                    threadId: "thr-ios-scaffold",
                    environmentId: primaryId,
                    projectId: "proj-goat",
                    worktreePath: "/Users/jun/Developer/goat",
                    projectWorkspaceRoot: "/Users/jun/Developer/goat",
                    updatedAtMs: 1_766_100_000_000
                ),
                TerminalLauncherThreadInfo(
                    threadId: "thr-mobile-ios",
                    environmentId: primaryId,
                    projectId: "proj-goat-ios",
                    worktreePath: "/Users/jun/Developer/goat/apps/mobile-ios",
                    projectWorkspaceRoot: "/Users/jun/Developer/goat",
                    updatedAtMs: 1_766_050_000_000
                ),
                TerminalLauncherThreadInfo(
                    threadId: "goat2-remote:cc-05:thr-remote-1",
                    environmentId: primaryId,
                    remoteMachineNodeId: "cc-05",
                    projectId: "proj-srv",
                    worktreePath: "/home/dev/goat-relay",
                    projectWorkspaceRoot: "/home/dev/goat-relay",
                    updatedAtMs: 1_766_000_000_000
                ),
            ]
            var modelOptions: [String: [TerminalLauncherModelOption]] = [:]
            for machine in directMachines {
                modelOptions[machine.id] = [
                    TerminalLauncherModelOption(
                        selection: TerminalLauncherModelSelection(instanceId: "codex", model: "gpt-5.4"),
                        isDefault: true
                    ),
                ]
            }
            var listedByThread: [String: [String]] = [:]
            for session in devSurfaces.terminalSessions {
                let key = TerminalLauncherSnapshot.threadKey(
                    environmentId: session.environmentID,
                    threadId: session.threadID
                )
                listedByThread[key, default: []].append(session.sessionID)
            }
            return TerminalLauncherSnapshot(
                machines: allMachines,
                threads: demoThreads,
                executionConfig: TerminalLauncherExecutionConfig(
                    primaryEnvironmentId: primaryId,
                    localNodeId: primaryId,
                    localName: primaryName,
                    hubNodeId: primaryId,
                    fleetKnown: true,
                    defaultExecutionMachineSetting: "last",
                    settingsKnown: true,
                    settingsReadFailed: false
                ),
                modelOptionsByEnvironmentId: modelOptions,
                listedTerminalIdsByThreadKey: listedByThread
            )
        }
    }

    public func createTerminalBackingThread(_ request: CreateTerminalBackingThreadRequest) async throws -> String {
        try checkForcedError()
        return request.threadId
    }

    public func openTerminal(
        environmentID: String,
        threadID: String?,
        terminalID: String,
        cwd: String?,
        initialInput: String?
    ) async throws -> TerminalSnapshot {
        try checkForcedError()
        return lock.withLock {
            let resolvedCwd = cwd ?? "/workspace"
            if !devSurfaces.terminalSessions.contains(where: { $0.sessionID == terminalID }) {
                var lines: [TerminalOutputLine] = [
                    TerminalOutputLine(id: "\(terminalID)-boot", text: "\u{1B}[32mConnected to \(resolvedCwd)\u{1B}[0m"),
                ]
                if let initialInput, !initialInput.isEmpty {
                    devSurfaces.nextLineCounter += 1
                    let trimmed = initialInput.trimmingCharacters(in: .whitespacesAndNewlines)
                    lines.append(TerminalOutputLine(id: "ln-\(devSurfaces.nextLineCounter)", text: "% \(trimmed)"))
                }
                let session = TerminalSessionItem(
                    sessionID: terminalID,
                    environmentID: environmentID,
                    threadID: threadID ?? "preview",
                    cwd: resolvedCwd,
                    status: .running,
                    metadata: TerminalMetadata(title: terminalID, scrollbackLines: lines.count),
                    outputLines: lines
                )
                devSurfaces.terminalSessions.append(session)
            }
            devSurfaces.activeTerminalSessionID = terminalID
            devSurfaces.terminalRevision &+= 1
            return TerminalSnapshot(
                revision: devSurfaces.terminalRevision,
                activeSessionID: terminalID,
                sessions: devSurfaces.terminalSessions
            )
        }
    }

    // MARK: - Pull Requests

    public func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot {
        try checkForcedError()
        return lock.withLock {
            let all = devSurfaces.prOrder.compactMap { devSurfaces.prDetailsByID[$0]?.summary }
            let needle = filter.searchQuery?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
            let filtered = all.filter { item in
                if let state = filter.state, item.state != state { return false }
                if let repo = filter.repo, !repo.isEmpty, item.repo != repo { return false }
                if filter.watchedOnly && !item.watched { return false }
                if !needle.isEmpty {
                    let matchTitle = item.title.lowercased().contains(needle)
                    let matchAuthor = item.author.lowercased().contains(needle)
                    let matchRef = item.headRef.lowercased().contains(needle)
                    let matchNum = "#\(item.number)".contains(needle)
                    if !matchTitle && !matchAuthor && !matchRef && !matchNum { return false }
                }
                return true
            }
            return PrSnapshot(
                revision: devSurfaces.prRevision,
                filter: filter,
                totalCount: all.count,
                watchedCount: all.filter(\.watched).count,
                items: filtered
            )
        }
    }

    public func loadPullRequestDetail(prID: String) async throws -> PrDetailItem {
        try checkForcedError()
        return try lock.withLock {
            guard let detail = devSurfaces.prDetailsByID[prID] else {
                throw GoatCoreError.rpcFailure(message: "Pull request '\(prID)' not found.")
            }
            return detail
        }
    }

    public func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem {
        try checkForcedError()
        return try lock.withLock {
            guard let detail = devSurfaces.prDetailsByID[prID] else {
                throw GoatCoreError.rpcFailure(message: "Pull request '\(prID)' not found.")
            }
            let s = detail.summary
            let nextSummary = PrSummaryItem(
                prID: s.prID, repo: s.repo, number: s.number, title: s.title, author: s.author,
                state: s.state, mergeable: s.mergeable, headRef: s.headRef, baseRef: s.baseRef,
                headSHA: s.headSHA, observedSeq: s.observedSeq + 1, watched: watched,
                checkRollup: s.checkRollup, commentCount: s.commentCount,
                unresolvedCommentCount: s.unresolvedCommentCount, changedFilesCount: s.changedFilesCount,
                additions: s.additions, deletions: s.deletions, updatedAtMs: s.updatedAtMs
            )
            devSurfaces.prDetailsByID[prID] = PrDetailItem(
                summary: nextSummary, body: detail.body, url: detail.url,
                checks: detail.checks, reviewComments: detail.reviewComments
            )
            devSurfaces.prRevision &+= 1
            return nextSummary
        }
    }

    public func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem {
        try checkForcedError()
        return try lock.withLock {
            guard let detail = devSurfaces.prDetailsByID[prID] else {
                throw GoatCoreError.rpcFailure(message: "Pull request '\(prID)' not found.")
            }
            let s = detail.summary
            let expectedSHA: String
            switch action {
            case .merge(_, let sha), .approve(let sha), .requestChanges(_, let sha), .close(let sha), .reopen(let sha):
                expectedSHA = sha
            }
            guard expectedSHA == s.headSHA else {
                throw GoatCoreError.rpcFailure(message: "Head SHA changed on remote (expected \(expectedSHA.prefix(7)), current \(s.headSHA.prefix(7))). Refresh before acting.")
            }
            var nextState = s.state
            var nextComments = detail.reviewComments
            switch action {
            case .merge:
                guard s.state == .open else {
                    throw GoatCoreError.rpcFailure(message: "Only open pull requests can be merged (current state: \(s.state.rawValue)).")
                }
                guard s.mergeable == .mergeable else {
                    throw GoatCoreError.rpcFailure(message: "Cannot merge PR #\(s.number): \(s.mergeable.label).")
                }
                guard s.checkRollup.state != .failing else {
                    throw GoatCoreError.rpcFailure(message: "Cannot merge PR #\(s.number) while required checks are failing.")
                }
                nextState = .merged
            case .approve:
                nextComments.append(PrReviewCommentItem(
                    commentID: "rc-app-\(nextComments.count + 1)", author: "You",
                    body: "Approved PR #\(s.number) at \(s.headSHA.prefix(7)).",
                    resolved: true, createdAtMs: s.updatedAtMs + 1, event: .approve
                ))
            case .requestChanges(let body, _):
                let trimmed = body.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !trimmed.isEmpty else {
                    throw GoatCoreError.rpcFailure(message: "Provide feedback when requesting changes.")
                }
                nextComments.append(PrReviewCommentItem(
                    commentID: "rc-req-\(nextComments.count + 1)", author: "You",
                    body: trimmed, resolved: false, createdAtMs: s.updatedAtMs + 1, event: .requestChanges
                ))
            case .close:
                guard s.state == .open || s.state == .draft else {
                    throw GoatCoreError.rpcFailure(message: "PR #\(s.number) cannot be closed from \(s.state.rawValue).")
                }
                nextState = .closed
            case .reopen:
                guard s.state == .closed else {
                    throw GoatCoreError.rpcFailure(message: "Only closed pull requests can be reopened.")
                }
                nextState = .open
            }
            let nextSummary = PrSummaryItem(
                prID: s.prID, repo: s.repo, number: s.number, title: s.title, author: s.author,
                state: nextState, mergeable: nextState == .merged ? .unknown : s.mergeable,
                headRef: s.headRef, baseRef: s.baseRef, headSHA: s.headSHA,
                observedSeq: s.observedSeq + 1, watched: s.watched, checkRollup: s.checkRollup,
                commentCount: nextComments.count,
                unresolvedCommentCount: nextComments.filter { !$0.resolved }.count,
                changedFilesCount: s.changedFilesCount, additions: s.additions, deletions: s.deletions,
                updatedAtMs: s.updatedAtMs + 1
            )
            let updated = PrDetailItem(
                summary: nextSummary, body: detail.body, url: detail.url,
                checks: detail.checks, reviewComments: nextComments
            )
            devSurfaces.prDetailsByID[prID] = updated
            devSurfaces.prRevision &+= 1
            return updated
        }
    }

    private static func simulateTerminalOutput(for input: String, cwd: String) -> [String] {
        switch input {
        case "\u{03}": return ["^C"]
        case "\t": return ["[tab-complete] apps/  crates/  README.md"]
        case "\u{1B}": return ["^[ (ESC)"]
        case "\u{1B}[A": return ["[history↑] swift test"]
        case "\u{1B}[B": return ["[history↓]"]
        case "\u{1B}[C", "\u{1B}[D": return ["[cursor]"]
        default:
            let trimmed = input.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed == "pwd" { return ["% pwd", cwd] }
            return ["% \(trimmed)", "\u{1B}[32mok\u{1B}[0m (\(trimmed))"]
        }
    }
}

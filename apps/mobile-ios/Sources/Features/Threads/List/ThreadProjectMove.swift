import Foundation

/// Moving a thread to a project of its computer, or out of its project (#7315, web `projectMove.tsx`). The host checks every move again.
enum ThreadProjectMove {
    /// What a host names in its hello when a phone may move threads there.
    static let capability = "ui_thread_control.set_project/1"

    /// Bots, subagents, side chats and archived threads keep their place.
    static func isMovable(_ thread: ThreadSummary) -> Bool {
        ThreadParentRules.isParentRow(thread) && thread.botSession != true
    }

    /// Why the host would refuse to move the thread now. Nil when it would not.
    static func blockedReason(_ thread: ThreadSummary, _ locale: Locale) -> String? {
        if thread.worksInWorktree { return Copy.blockedWorktree(locale) }
        switch thread.status {
        case .approval, .input, .request, .working: return Copy.blockedRunning(locale)
        case .waiting, .failed, .limited, .ready: return nil
        }
    }

    /// The live projects whose name or folder holds the search text, by name.
    static func targets(in projects: [NewTaskProjectOption], query: String) -> [NewTaskProjectOption] {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return projects.filter { project in
            !project.isArchived && !project.isScratch
                && (term.isEmpty || project.title.localizedCaseInsensitiveContains(term) || project.workspaceRoot.localizedCaseInsensitiveContains(term))
        }
        .sorted {
            let order = $0.title.localizedCaseInsensitiveCompare($1.title)
            return order == .orderedSame ? $0.id < $1.id : order == .orderedAscending
        }
    }

    /// The texts of web `projectMove.json`.
    enum Copy {
        static func menu(_ locale: Locale) -> String { ThreadOrganizeCopy.text("Move to project…", "프로젝트로 이동…", locale) }
        static func title(_ locale: Locale) -> String { menu(locale).replacingOccurrences(of: "…", with: "") }
        static func search(_ locale: Locale) -> String { ThreadOrganizeCopy.text("Search projects", "프로젝트 검색", locale) }
        static func none(_ locale: Locale) -> String { ThreadOrganizeCopy.text("No project", "프로젝트 없음", locale) }
        static func noneDetail(_ locale: Locale) -> String { ThreadOrganizeCopy.text("Works in the default folder", "기본 폴더에서 작업합니다", locale) }
        static func loading(_ locale: Locale) -> String { ThreadOrganizeCopy.text("Loading projects…", "프로젝트를 불러오는 중…", locale) }
        static func noMatch(_ locale: Locale) -> String { ThreadOrganizeCopy.text("No projects match", "맞는 프로젝트가 없습니다", locale) }
        static func failed(_ locale: Locale) -> String { ThreadOrganizeCopy.text("Could not move the thread", "스레드를 이동할 수 없습니다", locale) }
        static func blockedRunning(_ locale: Locale) -> String {
            ThreadOrganizeCopy.text("Stop this thread before moving it.", "이동하려면 먼저 스레드를 중지해 주세요.", locale)
        }
        static func blockedWorktree(_ locale: Locale) -> String {
            ThreadOrganizeCopy.text(
                "This thread works in a worktree of its project. Switch it to the project folder first.",
                "이 스레드는 프로젝트의 워크트리에서 작업 중입니다. 먼저 프로젝트 폴더로 바꿔 주세요.", locale
            )
        }
        static func note(_ locale: Locale) -> String {
            ThreadOrganizeCopy.text(
                "The messages stay. The working folder changes to the project's. Agents other than Codex continue in a new session with the recent history.",
                "메시지는 그대로 있고 작업 폴더만 프로젝트 폴더로 바뀝니다. Codex가 아닌 에이전트는 최근 기록을 가지고 새 세션에서 이어집니다.", locale
            )
        }
    }
}

protocol ThreadProjectMoveClient: Sendable {
    /// Whether the computer that reaches the thread moves threads for a phone. Drawing a row asks this.
    func offersProjectMove(threadID: String) -> Bool
    /// Nil takes the thread out of its project.
    func setThreadProject(threadID: String, projectID: String?) async throws
}

extension LiveGoatCoreClient: ThreadProjectMoveClient {
    func offersProjectMove(threadID: String) -> Bool {
        guard let environmentID = frames.threadList.lifecycleRecord(forScopedID: threadID)?.transportEnvironmentID
            ?? HostScopedThreadID.environmentID(from: threadID) else { return false }
        return frames.fleetPages.announces(ThreadProjectMove.capability, environmentID: environmentID)
    }

    func setThreadProject(threadID: String, projectID: String?) async throws {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        // The contract wants an explicit null for no project.
        var payload: [String: Any] = ["threadId": target.wireThreadID, "projectId": projectID ?? NSNull()]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "set_thread_project",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload), clientRequestID: UUID().uuidString
        )
    }
}

extension CutoverGatedGoatCoreClient: ThreadProjectMoveClient {
    func offersProjectMove(threadID: String) -> Bool {
        (readyForwardingTarget as? any ThreadProjectMoveClient)?.offersProjectMove(threadID: threadID) ?? false
    }

    func setThreadProject(threadID: String, projectID: String?) async throws {
        try await gated("moving a thread to a project") { underlying in
            guard let moving = underlying as? any ThreadProjectMoveClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: "setThreadProject")
            }
            try await moving.setThreadProject(threadID: threadID, projectID: projectID)
        }
    }
}

extension DeferredLiveGoatCoreClient: ThreadProjectMoveClient {
    func offersProjectMove(threadID: String) -> Bool {
        (resolvedClientIfReady() as? any ThreadProjectMoveClient)?.offersProjectMove(threadID: threadID) ?? false
    }

    func setThreadProject(threadID: String, projectID: String?) async throws {
        guard let moving = resolveForPenPairing() as? any ThreadProjectMoveClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "setThreadProject")
        }
        try await moving.setThreadProject(threadID: threadID, projectID: projectID)
    }
}

import Foundation

/// EN/KO copy of the organize actions (`apps/web/src/i18n/translations/{en,ko}/sidebar.json` `sidebar.move.*`).
enum ThreadOrganizeCopy {
    static func text(_ english: String, _ korean: String, _ locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.isKoreanLocale(locale) ? korean : english
    }

    static var tryAgain: String { text("Try again.", "다시 시도하세요.") }
    static func moveUnder(_ locale: Locale) -> String { text("Move under thread…", "다른 스레드 아래로 이동…", locale) }
    static func moveToTopLevel(_ locale: Locale) -> String { text("Move to top level", "최상위로 이동", locale) }
    static func moveFailed(_ locale: Locale) -> String { text("Could not move thread", "스레드를 이동할 수 없습니다", locale) }
    static func moveToGroup(_ locale: Locale) -> String { text("Move to group", "그룹으로 이동", locale) }
    static func removeFromGroup(_ title: String, _ locale: Locale) -> String { text("Remove from \(title)", "\(title)에서 제거", locale) }
    static func newGroupWithThread(_ locale: Locale) -> String { text("New group…", "새 그룹…", locale) }
    static func arrange(_ locale: Locale) -> String { text("Arrange threads…", "스레드 정렬…", locale) }
    static func newThreadOnBranch(_ locale: Locale) -> String { text("New thread on branch", "이 브랜치에서 새 스레드", locale) }
    static func branchFailed(_ locale: Locale) -> String {
        text("Could not start a thread on this branch", "이 브랜치에서 스레드를 시작할 수 없습니다", locale)
    }
}

/// Which rows may move under which (port of `apps/web/src/sidebar/threadParent.ts`). The host checks every move again
/// (`crates/goat2-host-ports/src/thread_actions/display_parent.rs`).
enum ThreadParentRules {
    /// Archived threads, side chats and subagents keep their place.
    static func isParentRow(_ thread: ThreadSummary) -> Bool {
        !thread.isArchived && isBlank(thread.sideChatOfThreadID) && isBlank(thread.parentThreadID)
    }

    /// Whether the thread sits under another one now, so it can go back to the top level.
    static func hasDisplayParent(_ thread: ThreadSummary) -> Bool {
        switch thread.organizedParent {
        case .detached: return false
        case .parent(let id): return !id.isEmpty
        case .unspecified: return !isBlank(thread.launchOrigin?.threadID) || !isBlank(thread.launchedBy)
        }
    }

    /// Walks up from `target`: a chain that reaches `source` would be a circle. The phone may not have loaded an
    /// ancestor; the walk then stops and the host decides.
    static func canNest(_ source: ThreadSummary, under target: ThreadSummary, lookup: (String) -> ThreadSummary?) -> Bool {
        guard isParentRow(source), isParentRow(target), source.machineID == target.machineID else { return false }
        var seen: Set<String> = [HostScopedThreadID.rawThreadID(from: source.id)]
        var current = target
        while seen.count <= 256 {
            guard seen.insert(HostScopedThreadID.rawThreadID(from: current.id)).inserted else { return false }
            let next: String?
            if let owner = current.parentThreadID, !owner.isEmpty {
                next = owner
            } else {
                switch current.organizedParent {
                case .parent(let id): next = id
                case .detached: next = nil
                case .unspecified:
                    if let machine = current.launchOrigin?.environmentID, !machine.isEmpty, machine != source.machineID { return false }
                    next = current.launchOrigin?.threadID
                }
            }
            guard let next, !next.isEmpty else { return true }
            let raw = HostScopedThreadID.rawThreadID(from: next)
            if seen.contains(raw) { return false }
            guard let parent = lookup(raw) else { return true }
            current = parent
        }
        return false
    }

    /// The picker's rows, newest first, without the thread's current parent.
    static func candidates(for source: ThreadSummary, in threads: [ThreadSummary], query: String) -> [ThreadSummary] {
        var byRawID: [String: ThreadSummary] = [:]
        for thread in threads where thread.machineID == source.machineID {
            byRawID[HostScopedThreadID.rawThreadID(from: thread.id)] = thread
        }
        var currentParent: String?
        if case .parent(let id) = source.organizedParent { currentParent = HostScopedThreadID.rawThreadID(from: id) }
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return byRawID.filter { raw, thread in
            raw != currentParent && thread.botSession != true
                && (term.isEmpty || thread.title.localizedCaseInsensitiveContains(term) || raw.localizedCaseInsensitiveContains(term))
                && canNest(source, under: thread, lookup: { byRawID[$0] })
        }
        .values
        .sorted { lhs, rhs in
            let left = lhs.updatedAt ?? .distantPast
            let right = rhs.updatedAt ?? .distantPast
            return left != right ? left > right : lhs.id < rhs.id
        }
    }

    private static func isBlank(_ value: String?) -> Bool { value?.isEmpty ?? true }
}

/// One group in a row's Move to group menu.
public struct ThreadRowGroupOption: Hashable, Sendable {
    public let groupID: String
    public let title: String
    public let isMember: Bool

    public init(groupID: String, title: String, isMember: Bool) {
        self.groupID = groupID
        self.title = title
        self.isMember = isMember
    }
}

/// What the live attention strip shows of the feed.
enum ThreadAttentionProjection {
    /// The newest event per thread. History the host replayed from before the app started is old news (web
    /// `coordinator.ts:606-607`), except a question or approval its thread still waits on. Once the thread's row is
    /// loaded it decides: an answered ask and a result the person has seen leave the strip.
    static func visible(
        events: [ThreadAttentionEventRecord], replayedIDs: Set<String>, threads: [ThreadSummary]
    ) -> [ThreadAttentionEventRecord] {
        guard !events.isEmpty else { return [] }
        let threadByID = Dictionary(threads.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        var shown = Set<String>()
        return events.filter { event in
            guard shown.insert(event.scopedThreadID).inserted else { return false }
            let isReplayed = replayedIDs.contains(event.id)
            guard let thread = threadByID[event.scopedThreadID] else { return !isReplayed }
            guard !thread.isArchived else { return false }
            switch event.kind {
            case .question, .approval, .signIn: return thread.status == .approval || thread.status == .input || thread.status == .request
            case .finished, .failed: return !isReplayed && thread.unreadCount > 0
            case .unknown: return !isReplayed
            }
        }
    }
}

/// Where New thread on branch starts (RN `HomeRouteScreen.tsx:144-157` passes the thread's branch and worktree).
enum ThreadBranchDraft {
    enum Failure: LocalizedError {
        case branchMissing(String)

        var errorDescription: String? {
            switch self {
            case .branchMissing(let name):
                return ThreadOrganizeCopy.text(
                    "The branch “\(name)” is no longer in this project.", "“\(name)” 브랜치가 이 프로젝트에 더 이상 없습니다."
                )
            }
        }
    }

    /// The project folder to read branches from; nil hides the action.
    static func projectFolder(of thread: ThreadSummary) -> String? {
        guard !thread.projectID.isEmpty,
              let root = thread.projectWorkspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines), !root.isEmpty else { return nil }
        return root
    }

    /// The checked-out branch starts in the project folder and a branch with its own worktree starts there. Any other
    /// branch starts a new worktree from it, so the project folder never changes branch behind the person's back.
    /// A worktree is reused only for a project at its repository root (`checkoutNewTaskBranch`).
    static func workspace(
        branch name: String, folder: String, environmentID: String, client: any GoatCoreClientProtocol
    ) async throws -> NewTaskWorkspaceSelection {
        var cursor: Int?
        repeat {
            let page = try await client.loadNewTaskBranches(
                environmentId: environmentID, cwd: folder, query: String(name.prefix(256)), refKind: .local,
                cursor: cursor, refresh: cursor == nil
            )
            if var branch = page.refs.first(where: { $0.name == name && !$0.isRemote }) {
                if branch.current {
                    branch.worktreePath = nil
                    return NewTaskWorkspaceSelection(mode: .local, branch: branch)
                }
                if let path = branch.worktreePath, !path.isEmpty, page.isAtRepositoryRoot == true {
                    return NewTaskWorkspaceSelection(mode: .local, branch: branch, worktreePath: path)
                }
                return NewTaskWorkspaceSelection(mode: .worktree, branch: branch)
            }
            guard let next = page.nextCursor, next != cursor else { break }
            cursor = next
        } while true
        throw Failure.branchMissing(name)
    }
}

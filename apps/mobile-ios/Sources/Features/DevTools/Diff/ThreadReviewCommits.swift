import Foundation

/// Reads one commit of the thread's branch for review.
public protocol GoatThreadReviewCommitClientProtocol: Sendable {
    /// The branch's commits that are not in its base, newest first. The host answers only for these.
    func loadReviewCommits(thread: GoatThreadRef) async throws -> LocalGitCommitListSnapshot
    /// The changes of one commit against its first parent.
    func loadCommitReviewSection(thread: GoatThreadRef, commit: LocalGitCommitRecord) async throws -> ThreadReviewSectionPayload
}

extension ThreadReviewSectionPayload {
    static let commitIDPrefix = "commit:"

    static func commitID(_ sha: String) -> String { commitIDPrefix + sha }

    /// The full SHA of a commit section. Commits share the branch kind: both are a range that offers no staging.
    var commitSHA: String? { Self.commitSHA(fromID: id) }
    var isCommit: Bool { commitSHA != nil }

    static func commitSHA(fromID id: String?) -> String? {
        guard let id, id.hasPrefix(commitIDPrefix) else { return nil }
        let sha = String(id.dropFirst(commitIDPrefix.count))
        // The host takes only a full object ID (client_frame_threads_git.rs, commit_sha).
        return [40, 64].contains(sha.count) && sha.allSatisfy(\.isHexDigit) ? sha : nil
    }

    static func commitPlaceholder(_ commit: LocalGitCommitRecord) -> ThreadReviewSectionPayload {
        ThreadReviewSectionPayload(
            id: commitID(commit.sha), kind: .branchRange, title: commit.reviewTitle, subtitle: commit.reviewSubtitle
        )
    }
}

extension LocalGitCommitRecord {
    var shortSHA: String { String(sha.prefix(7)) }
    var reviewTitle: String {
        let subject = subject.trimmingCharacters(in: .whitespacesAndNewlines)
        return subject.isEmpty ? shortSHA : subject
    }
    var reviewSubtitle: String { [shortSHA, author].filter { !$0.isEmpty }.joined(separator: " · ") }
}

extension LiveGoatCoreClient: GoatThreadReviewCommitClientProtocol {
    public func loadReviewCommits(thread: GoatThreadRef) async throws -> LocalGitCommitListSnapshot {
        let threadID = HostScopedThreadID.parse(thread.threadId) != nil
            ? thread.threadId
            : HostScopedThreadID.format(environmentID: thread.environmentId, threadID: thread.threadId)
        return try await loadVcsCommits(threadID: threadID, runID: nil)
    }

    public func loadCommitReviewSection(thread: GoatThreadRef, commit: LocalGitCommitRecord) async throws -> ThreadReviewSectionPayload {
        let context = try resolveGitThreadContext(thread)
        let list = ThreadDiffList(root: try await performThreadDiffRPC(
            "vcs_diff", context: context, payload: ["scope": "commit", "commitSha": commit.sha, "ignoreWhitespace": false]
        ))
        // An older host does not know the scope and may answer with another one.
        guard list.scope == nil || list.scope == "commit" else {
            throw GoatCoreError.rpcFailure(message: FilesL10n.text(
                "Update GOAT on this computer to review one commit.", ko: "커밋 하나를 리뷰하려면 이 컴퓨터의 GOAT를 업데이트하세요."
            ))
        }
        try list.requireReady(orElse: FilesL10n.text("Couldn't read this commit", ko: "이 커밋을 읽지 못했어요"))
        return try await reviewSection(
            id: ThreadReviewSectionPayload.commitID(commit.sha), kind: .branchRange, title: commit.reviewTitle,
            subtitle: commit.reviewSubtitle, list: list, context: context
        )
    }
}

extension GoatCoreClientForwarding {
    private func reviewCommitClient(_ operation: String) async throws -> any GoatThreadReviewCommitClientProtocol {
        guard let client = try await forwardingTarget(operation: operation) as? any GoatThreadReviewCommitClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return client
    }

    public func loadReviewCommits(thread: GoatThreadRef) async throws -> LocalGitCommitListSnapshot {
        try await reviewCommitClient("loading commits").loadReviewCommits(thread: thread)
    }

    public func loadCommitReviewSection(thread: GoatThreadRef, commit: LocalGitCommitRecord) async throws -> ThreadReviewSectionPayload {
        try await reviewCommitClient("loading a commit").loadCommitReviewSection(thread: thread, commit: commit)
    }
}

extension CutoverGatedGoatCoreClient: GoatThreadReviewCommitClientProtocol {}
extension DeferredLiveGoatCoreClient: GoatThreadReviewCommitClientProtocol {}

// MARK: - Review

extension ThreadReviewViewModel {
    private var commitClient: (any GoatThreadReviewCommitClientProtocol)? { client as? any GoatThreadReviewCommitClientProtocol }

    private var selectedCommitID: String? {
        ThreadReviewSectionPayload.commitSHA(fromID: storedSectionID).map(ThreadReviewSectionPayload.commitID)
    }

    /// The open commit stays a section while the review is read again. One that was opened earlier may be gone from the
    /// branch by now, and then its section says so.
    var openCommitSection: ThreadReviewSectionPayload? {
        guard commitClient != nil, let sha = ThreadReviewSectionPayload.commitSHA(fromID: selectedCommitID) else { return nil }
        return sections.first { $0.id == selectedCommitID } ?? .commitPlaceholder(commitRecord(sha))
    }

    private func commitRecord(_ sha: String) -> LocalGitCommitRecord {
        commits.first { $0.sha == sha } ?? LocalGitCommitRecord(sha: sha, subject: "", author: "", committedAt: "")
    }

    public func selectCommit(_ commit: LocalGitCommitRecord) {
        let placeholder = ThreadReviewSectionPayload.commitPlaceholder(commit)
        // One commit is open at a time.
        let others = sections.filter { !$0.isCommit || $0.id == placeholder.id }
        showSections(others.contains { $0.id == placeholder.id } ? others : others + [placeholder])
        selectSection(placeholder.id)
    }

    /// Reads the list for the menu. Without it the other sections still work, so a failure is only named there.
    func loadCommits(isCurrent: () -> Bool) async {
        guard let commitClient else { return }
        do {
            let list = try await commitClient.loadReviewCommits(thread: thread)
            guard !Task.isCancelled, isCurrent() else { return }
            commits = list.commits.filter { ThreadReviewSectionPayload.commitSHA(fromID: ThreadReviewSectionPayload.commitID($0.sha)) != nil }
            commitsErrorMessage = nil
            nameOpenCommit()
        } catch {
            guard !Task.isCancelled, !(error is CancellationError), isCurrent() else { return }
            commitsErrorMessage = error.localizedDescription
        }
    }

    /// A commit opened from an earlier visit has only its SHA until the list arrives.
    private func nameOpenCommit() {
        guard let index = sections.firstIndex(where: \.isCommit), let sha = sections[index].commitSHA,
              let commit = commits.first(where: { $0.sha == sha }) else { return }
        let section = sections[index]
        guard section.title != commit.reviewTitle || section.subtitle != commit.reviewSubtitle else { return }
        sections[index] = ThreadReviewSectionPayload(
            id: section.id, kind: section.kind, title: commit.reviewTitle, subtitle: commit.reviewSubtitle, diff: section.diff,
            diffHash: section.diffHash, files: section.files, truncated: section.truncated, baseRef: section.baseRef,
            headRef: section.headRef, loadedPaths: section.loadedPaths, isPatchCut: section.isPatchCut,
            oversizedPaths: section.oversizedPaths
        )
    }

    /// Reads the open commit's diff. Its last diff stays on screen while it is read again.
    func loadSelectedCommit(again: Bool = false) async {
        guard let commitClient, let section = selectedSection, let sha = section.commitSHA, again || section.diff == nil,
              !loadingSectionIDs.contains(section.id) else { return }
        let id = section.id
        loadingSectionIDs.insert(id)
        sectionErrors[id] = nil
        defer { loadingSectionIDs.remove(id) }
        do {
            let loaded = try await commitClient.loadCommitReviewSection(thread: thread, commit: commitRecord(sha))
            replaceSection(with: loaded)
            nameOpenCommit()
        } catch is CancellationError {
            return
        } catch {
            guard !Task.isCancelled, let current = sections.first(where: { $0.id == id }) else { return }
            sectionErrors[id] = error.localizedDescription
            if current.diff != nil, selectedSectionID == id { reportSectionError(error.localizedDescription) }
        }
    }
}

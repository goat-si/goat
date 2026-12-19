import Foundation

/// In-memory backing store for RN Review & Git surfaces on `PreviewGoatCoreClient`.
final class PreviewReviewAndGitBacking: @unchecked Sendable {
    var statusByThread: [String: ThreadGitStatusSnapshot] = [:]
    var branchesByThread: [String: [ThreadGitBranchEntry]] = [:]
    var reviewSectionsByThread: [String: [ThreadReviewSectionPayload]] = [:]
    var appendedReviewCommentsByThread: [String: [String]] = [:]
    var appendedReviewCommentAttachmentsByThread: [String: [ThreadReviewCommentImageAttachment]] = [:]

    init() {
        let defaultStatus = Self.sampleDirtyGitStatus()
        statusByThread["thr-ios-scaffold"] = defaultStatus
        branchesByThread["thr-ios-scaffold"] = Self.sampleBranches()
        reviewSectionsByThread["thr-ios-scaffold"] = Self.sampleReviewSections()
        seedPullRequestDemoThreads()
    }

    func status(for threadId: String) -> ThreadGitStatusSnapshot {
        statusByThread[threadId] ?? Self.sampleDirtyGitStatus()
    }

    func branches(for threadId: String) -> [ThreadGitBranchEntry] {
        branchesByThread[threadId] ?? Self.sampleBranches()
    }

    func reviewSections(for threadId: String) -> [ThreadReviewSectionPayload] {
        reviewSectionsByThread[threadId] ?? Self.sampleReviewSections()
    }

    static func sampleDirtyGitStatus() -> ThreadGitStatusSnapshot {
        ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "feat/ios-review-git",
            isDefaultRef: false,
            hasPrimaryRemote: true,
            hasUpstream: true,
            hasWorkingTreeChanges: true,
            workingTreeFiles: [
                ThreadGitWorkingTreeFile(path: "Sources/Features/Review/ThreadReviewScreen.swift", insertions: 14, deletions: 4),
                ThreadGitWorkingTreeFile(path: "Tests/GoatMobileiOSTests/ThreadReviewTests.swift", insertions: 18, deletions: 0),
            ],
            aheadCount: 1,
            behindCount: 0,
            aheadOfDefaultCount: 2,
            pr: nil,
            sourceControlProviderKind: .github,
            worktreePath: "/Users/dev/goat/worktrees/feat-ios-review-git",
            capabilities: ThreadGitCapabilities()
        )
    }

    static func sampleCleanMainNoOriginStatus() -> ThreadGitStatusSnapshot {
        ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "main",
            isDefaultRef: true,
            hasPrimaryRemote: false,
            hasUpstream: false,
            hasWorkingTreeChanges: false,
            workingTreeFiles: [],
            aheadCount: 0,
            behindCount: 0,
            aheadOfDefaultCount: 0,
            pr: nil,
            sourceControlProviderKind: .github,
            worktreePath: nil,
            capabilities: ThreadGitCapabilities()
        )
    }

    static func sampleBranches() -> [ThreadGitBranchEntry] {
        [
            ThreadGitBranchEntry(
                name: "feat/ios-review-git",
                current: true,
                isDefault: false,
                isRemote: false,
                worktreePath: "/Users/dev/goat/worktrees/feat-ios-review-git"
            ),
            ThreadGitBranchEntry(
                name: "main",
                current: false,
                isDefault: true,
                isRemote: false,
                worktreePath: nil
            ),
            ThreadGitBranchEntry(
                name: "feat/other-worktree",
                current: false,
                isDefault: false,
                isRemote: false,
                worktreePath: "/Users/dev/goat/worktrees/other"
            ),
            ThreadGitBranchEntry(
                name: "fix/composer-drafts",
                current: false,
                isDefault: false,
                isRemote: false,
                worktreePath: nil
            ),
        ]
    }

    static func sampleReviewSections() -> [ThreadReviewSectionPayload] {
        let samplePatch = """
        diff --git a/Sources/Features/Review/ThreadReviewScreen.swift b/Sources/Features/Review/ThreadReviewScreen.swift
        index 1111111..2222222 100644
        --- a/Sources/Features/Review/ThreadReviewScreen.swift
        +++ b/Sources/Features/Review/ThreadReviewScreen.swift
        @@ -12,6 +12,9 @@ public struct ThreadReviewScreen: View {
             let ref: GoatThreadRef
             @State private var viewModel: ThreadReviewViewModel
        -    let legacyTitle = "Diff Viewer"
        +    var headerTitle: String {
        +        viewModel.selectedSection?.title ?? "Review changes"
        +    }
             public var body: some View {
                 content
             }
        diff --git a/Tests/GoatMobileiOSTests/ThreadReviewTests.swift b/Tests/GoatMobileiOSTests/ThreadReviewTests.swift
        new file mode 100644
        index 0000000..3333333
        --- /dev/null
        +++ b/Tests/GoatMobileiOSTests/ThreadReviewTests.swift
        @@ -0,0 +1,5 @@
        +import XCTest
        +
        +final class ThreadReviewTests: XCTestCase {
        +    func testEmptyStateMatchesRN() {}
        +}
        """

        let turnPatch = """
        diff --git a/Sources/Features/Review/ThreadReviewScreen.swift b/Sources/Features/Review/ThreadReviewScreen.swift
        index 1111111..2222222 100644
        --- a/Sources/Features/Review/ThreadReviewScreen.swift
        +++ b/Sources/Features/Review/ThreadReviewScreen.swift
        @@ -12,4 +12,6 @@ public struct ThreadReviewScreen: View {
             let ref: GoatThreadRef
        -    let legacyTitle = "Diff Viewer"
        +    var headerTitle: String {
        +        viewModel.selectedSection?.title ?? "Review changes"
        +    }
         }
        """

        return [
            ThreadReviewSectionPayload(
                id: "turn:2",
                kind: .turn,
                title: "Turn 2",
                subtitle: "1 file changed",
                diff: turnPatch,
                diffHash: "turn-2-hash"
            ),
            ThreadReviewSectionPayload(
                id: "git:branch-range",
                kind: .branchRange,
                title: "Changes",
                subtitle: "main ... feat/ios-review-git",
                diff: samplePatch,
                diffHash: "branch-range-hash",
                files: [
                    ThreadReviewFileStat(path: "Sources/Features/Review/ThreadReviewScreen.swift", additions: 3, deletions: 1),
                    ThreadReviewFileStat(path: "Tests/GoatMobileiOSTests/ThreadReviewTests.swift", additions: 5, deletions: 0),
                ],
                baseRef: "main",
                headRef: "feat/ios-review-git"
            ),
            ThreadReviewSectionPayload(
                id: "git:working-tree",
                kind: .workingTree,
                title: "Working tree",
                subtitle: "Staged, unstaged, and untracked files",
                diff: samplePatch,
                diffHash: "working-tree-hash",
                files: [
                    ThreadReviewFileStat(path: "Sources/Features/Review/ThreadReviewScreen.swift", additions: 3, deletions: 1),
                    ThreadReviewFileStat(path: "Tests/GoatMobileiOSTests/ThreadReviewTests.swift", additions: 5, deletions: 0),
                ]
            ),
        ]
    }
}

extension PreviewGoatCoreClient {
    public func configurePreviewGitStatus(_ status: ThreadGitStatusSnapshot, for threadId: String) {
        lock.withLock {
            reviewAndGit.statusByThread[threadId] = status
        }
    }

    public func configurePreviewGitBranches(_ branches: [ThreadGitBranchEntry], for threadId: String) {
        lock.withLock {
            reviewAndGit.branchesByThread[threadId] = branches
        }
    }

    public func configurePreviewReviewSections(_ sections: [ThreadReviewSectionPayload], for threadId: String) {
        lock.withLock {
            reviewAndGit.reviewSectionsByThread[threadId] = sections
        }
    }

    public func previewAppendedReviewComments(for threadId: String) -> [String] {
        lock.withLock {
            reviewAndGit.appendedReviewCommentsByThread[threadId] ?? []
        }
    }

    public func loadThreadReview(thread: GoatThreadRef) async throws -> ThreadReviewSnapshot {
        try checkForcedError()
        return lock.withLock {
            let offline = simulateOfflineForThreadIDsUnsafe.contains(thread.threadId)
            let status = reviewAndGit.status(for: thread.threadId)
            let comments = reviewAndGit.appendedReviewCommentsByThread[thread.threadId] ?? []
            return ThreadReviewSnapshot(
                thread: thread,
                sections: reviewAndGit.reviewSections(for: thread.threadId),
                pendingReviewCommentCount: comments.count,
                isEnvironmentConnected: !offline,
                environmentLabel: snapshot.activeMachine?.name ?? thread.environmentId,
                gitStatus: status
            )
        }
    }

    public func appendReviewCommentDraft(thread: GoatThreadRef, formattedComment: String) async throws {
        try await appendReviewCommentDraft(thread: thread, formattedComment: formattedComment, attachments: [])
    }

    public func appendReviewCommentDraft(
        thread: GoatThreadRef,
        formattedComment: String,
        attachments: [ThreadReviewCommentImageAttachment]
    ) async throws {
        try checkForcedError()
        lock.withLock {
            reviewAndGit.appendedReviewCommentsByThread[thread.threadId, default: []].append(formattedComment)
            if !attachments.isEmpty {
                reviewAndGit.appendedReviewCommentAttachmentsByThread[thread.threadId, default: []]
                    .append(contentsOf: attachments)
            }
        }
    }

    public func previewReviewDraftAttachments(for threadId: String) -> [ThreadReviewCommentImageAttachment] {
        lock.withLock {
            reviewAndGit.appendedReviewCommentAttachmentsByThread[threadId] ?? []
        }
    }

    public func loadThreadGitStatus(thread: GoatThreadRef) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            reviewAndGit.status(for: thread.threadId)
        }
    }

    public func loadThreadGitBranches(thread: GoatThreadRef, cursor: String?) async throws -> ThreadGitBranchPage {
        try checkForcedError()
        return lock.withLock {
            let all = reviewAndGit.branches(for: thread.threadId)
            let pageSize = 20
            let offset = cursor.flatMap(Int.init) ?? 0
            let slice = Array(all.dropFirst(offset).prefix(pageSize))
            let next = offset + slice.count < all.count ? String(offset + slice.count) : nil
            return ThreadGitBranchPage(branches: slice, nextCursor: next)
        }
    }

    public func runThreadGitAction(
        thread: GoatThreadRef,
        input: ThreadGitActionRequest
    ) async throws -> ThreadGitActionOutcome {
        try await previewGitActionPause()
        return try lock.withLock {
            let current = reviewAndGit.status(for: thread.threadId)
            guard current.capabilities.canWriteSourceControl else {
                throw GoatCoreError.rpcFailure(message: "This connection cannot change source control.")
            }
            var refName = current.refName
            var isDefaultRef = current.isDefaultRef
            if input.featureBranch {
                refName = "feature/update"
                isDefaultRef = false
            }
            var remainingFiles = current.workingTreeFiles
            var ahead = current.aheadCount
            var aheadOfDefault = current.aheadOfDefaultCount ?? current.aheadCount
            var pr = current.pr
            var hasUpstream = current.hasUpstream

            switch input.action {
            case .commit:
                if let paths = input.filePaths {
                    let chosen = Set(paths)
                    remainingFiles.removeAll { chosen.contains($0.path) }
                } else {
                    remainingFiles = []
                }
                ahead += 1
                aheadOfDefault += 1
            case .push:
                ahead = 0
                hasUpstream = true
            case .createPR:
                ahead = 0
                hasUpstream = true
                pr = ThreadGitPullRequestInfo(
                    number: 6599,
                    state: "open",
                    url: "https://github.com/goat-si/goat/pull/6599",
                    title: input.commitMessage ?? "Updates on \(refName ?? "branch")"
                )
            case .commitPush:
                remainingFiles = []
                ahead = 0
                aheadOfDefault += 1
                hasUpstream = true
            case .commitPushPR:
                remainingFiles = []
                ahead = 0
                aheadOfDefault += 1
                hasUpstream = true
                pr = ThreadGitPullRequestInfo(
                    number: 6599,
                    state: "open",
                    url: "https://github.com/goat-si/goat/pull/6599",
                    title: input.commitMessage ?? "Updates on \(refName ?? "branch")"
                )
            }

            let updated = ThreadGitStatusSnapshot(
                isRepo: current.isRepo,
                refName: refName,
                isDefaultRef: isDefaultRef,
                hasPrimaryRemote: current.hasPrimaryRemote,
                hasUpstream: hasUpstream,
                hasWorkingTreeChanges: !remainingFiles.isEmpty,
                workingTreeFiles: remainingFiles,
                aheadCount: ahead,
                behindCount: current.behindCount,
                aheadOfDefaultCount: aheadOfDefault,
                pr: pr,
                sourceControlProviderKind: current.sourceControlProviderKind,
                worktreePath: current.worktreePath,
                capabilities: current.capabilities
            )
            reviewAndGit.statusByThread[thread.threadId] = updated
            return ThreadGitActionOutcome(summary: Self.previewGitToastTitle(input.action, hadPullRequest: current.pr != nil), updatedStatus: updated, prURL: Self.previewGitResultPRURL(input.action, pr: pr))
        }
    }

    public func pullThreadGitBranch(thread: GoatThreadRef) async throws -> ThreadGitActionOutcome {
        try await previewGitActionPause()
        return lock.withLock {
            let current = reviewAndGit.status(for: thread.threadId)
            let updated = ThreadGitStatusSnapshot(
                isRepo: current.isRepo,
                refName: current.refName,
                isDefaultRef: current.isDefaultRef,
                hasPrimaryRemote: current.hasPrimaryRemote,
                hasUpstream: current.hasUpstream,
                hasWorkingTreeChanges: current.hasWorkingTreeChanges,
                workingTreeFiles: current.workingTreeFiles,
                aheadCount: current.aheadCount,
                behindCount: 0,
                aheadOfDefaultCount: current.aheadOfDefaultCount,
                pr: current.pr,
                sourceControlProviderKind: current.sourceControlProviderKind,
                worktreePath: current.worktreePath,
                capabilities: current.capabilities
            )
            reviewAndGit.statusByThread[thread.threadId] = updated
            return ThreadGitActionOutcome(summary: "Pulled latest changes", updatedStatus: updated)
        }
    }

    public func createThreadGitBranch(
        thread: GoatThreadRef,
        branchName: String
    ) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            let current = reviewAndGit.status(for: thread.threadId)
            var branches = reviewAndGit.branches(for: thread.threadId).map {
                ThreadGitBranchEntry(
                    name: $0.name,
                    current: false,
                    isDefault: $0.isDefault,
                    isRemote: $0.isRemote,
                    worktreePath: $0.worktreePath == current.worktreePath ? nil : $0.worktreePath
                )
            }
            branches.insert(
                ThreadGitBranchEntry(
                    name: branchName,
                    current: true,
                    isDefault: false,
                    isRemote: false,
                    worktreePath: current.worktreePath
                ),
                at: 0
            )
            reviewAndGit.branchesByThread[thread.threadId] = branches
            let updated = ThreadGitStatusSnapshot(
                isRepo: current.isRepo,
                refName: branchName,
                isDefaultRef: false,
                hasPrimaryRemote: current.hasPrimaryRemote,
                hasUpstream: false,
                hasWorkingTreeChanges: current.hasWorkingTreeChanges,
                workingTreeFiles: current.workingTreeFiles,
                aheadCount: current.aheadCount,
                behindCount: 0,
                aheadOfDefaultCount: current.aheadOfDefaultCount,
                pr: nil,
                sourceControlProviderKind: current.sourceControlProviderKind,
                worktreePath: current.worktreePath,
                capabilities: current.capabilities
            )
            reviewAndGit.statusByThread[thread.threadId] = updated
            return updated
        }
    }

    public func checkoutThreadGitBranch(
        thread: GoatThreadRef,
        branchName: String
    ) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            let current = reviewAndGit.status(for: thread.threadId)
            let branches = reviewAndGit.branches(for: thread.threadId).map { entry in
                let isTarget = entry.name == branchName
                return ThreadGitBranchEntry(
                    name: entry.name,
                    current: isTarget,
                    isDefault: entry.isDefault,
                    isRemote: entry.isRemote,
                    worktreePath: isTarget ? current.worktreePath : (entry.worktreePath == current.worktreePath ? nil : entry.worktreePath)
                )
            }
            let targetIsDefault = branches.first(where: { $0.name == branchName })?.isDefault ?? (branchName == "main")
            reviewAndGit.branchesByThread[thread.threadId] = branches
            let updated = ThreadGitStatusSnapshot(
                isRepo: current.isRepo,
                refName: branchName,
                isDefaultRef: targetIsDefault,
                hasPrimaryRemote: current.hasPrimaryRemote,
                hasUpstream: current.hasUpstream,
                hasWorkingTreeChanges: current.hasWorkingTreeChanges,
                workingTreeFiles: current.workingTreeFiles,
                aheadCount: current.aheadCount,
                behindCount: current.behindCount,
                aheadOfDefaultCount: current.aheadOfDefaultCount,
                pr: current.pr,
                sourceControlProviderKind: current.sourceControlProviderKind,
                worktreePath: current.worktreePath,
                capabilities: current.capabilities
            )
            reviewAndGit.statusByThread[thread.threadId] = updated
            return updated
        }
    }

    public func createThreadGitWorktree(
        thread: GoatThreadRef,
        input: ThreadGitCreateWorktreeInput
    ) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            let current = reviewAndGit.status(for: thread.threadId)
            let newPath = "/Users/dev/goat/worktrees/\(input.newBranch.replacingOccurrences(of: "/", with: "-"))"
            var branches = reviewAndGit.branches(for: thread.threadId).map {
                ThreadGitBranchEntry(
                    name: $0.name,
                    current: false,
                    isDefault: $0.isDefault,
                    isRemote: $0.isRemote,
                    worktreePath: $0.worktreePath
                )
            }
            branches.insert(
                ThreadGitBranchEntry(
                    name: input.newBranch,
                    current: true,
                    isDefault: false,
                    isRemote: false,
                    worktreePath: newPath
                ),
                at: 0
            )
            reviewAndGit.branchesByThread[thread.threadId] = branches
            let updated = ThreadGitStatusSnapshot(
                isRepo: current.isRepo,
                refName: input.newBranch,
                isDefaultRef: false,
                hasPrimaryRemote: current.hasPrimaryRemote,
                hasUpstream: false,
                hasWorkingTreeChanges: false,
                workingTreeFiles: [],
                aheadCount: 0,
                behindCount: 0,
                aheadOfDefaultCount: 0,
                pr: nil,
                sourceControlProviderKind: current.sourceControlProviderKind,
                worktreePath: newPath,
                capabilities: current.capabilities
            )
            reviewAndGit.statusByThread[thread.threadId] = updated
            return updated
        }
    }

    public func linkThreadPullRequest(thread: GoatThreadRef, reference: String) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            let current = reviewAndGit.status(for: thread.threadId)
            let repo = current.repository ?? "goat-si/goat"
            let trimmed = reference.trimmingCharacters(in: .whitespacesAndNewlines)
            let parsed = ThreadGitPullRequestRouting.parseChangeRequestURL(trimmed)
            let numStr = trimmed.hasPrefix("#") ? String(trimmed.dropFirst()) : trimmed
            let number = parsed?.number ?? Int(numStr) ?? 1
            let resolvedRepo = parsed?.repository ?? repo
            let url = parsed != nil ? trimmed : "https://github.com/\(resolvedRepo)/pull/\(number)"
            var links = current.linkedPullRequests
            if !links.contains(where: { $0.url == url }) {
                links.insert(
                    ThreadGitLinkedPullRequest(
                        repository: resolvedRepo,
                        number: number,
                        url: url,
                        title: "Linked pull request #\(number)",
                        state: "open",
                        source: "manual",
                        projectId: current.projectId
                    ),
                    at: 0
                )
            }
            let updated = Self.replacingLinkedPullRequests(links, in: current)
            reviewAndGit.statusByThread[thread.threadId] = updated
            return updated
        }
    }

    public func unlinkThreadPullRequest(thread: GoatThreadRef, url: String) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            let current = reviewAndGit.status(for: thread.threadId)
            let links = current.linkedPullRequests.filter { $0.url != url }
            let updated = Self.replacingLinkedPullRequests(links, in: current)
            reviewAndGit.statusByThread[thread.threadId] = updated
            return updated
        }
    }

    public func setThreadPullRequestWatch(
        thread: GoatThreadRef,
        url: String,
        watching: Bool
    ) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            let current = reviewAndGit.status(for: thread.threadId)
            let links = current.linkedPullRequests.map { link -> ThreadGitLinkedPullRequest in
                guard link.url == url else { return link }
                return ThreadGitLinkedPullRequest(
                    repository: link.repository, number: link.number, url: link.url,
                    title: link.title, state: link.state, isDraft: link.isDraft,
                    checksState: link.checksState, additions: link.additions, deletions: link.deletions,
                    isWatching: watching, hasConflicts: link.hasConflicts, source: link.source,
                    stackSize: link.stackSize, depth: link.depth, projectId: link.projectId
                )
            }
            let updated = Self.replacingLinkedPullRequests(links, in: current)
            reviewAndGit.statusByThread[thread.threadId] = updated
            return updated
        }
    }

    private static func replacingLinkedPullRequests(
        _ links: [ThreadGitLinkedPullRequest],
        in status: ThreadGitStatusSnapshot
    ) -> ThreadGitStatusSnapshot {
        ThreadGitStatusSnapshot(
            isRepo: status.isRepo, refName: status.refName, isDefaultRef: status.isDefaultRef,
            hasPrimaryRemote: status.hasPrimaryRemote, hasUpstream: status.hasUpstream,
            hasWorkingTreeChanges: status.hasWorkingTreeChanges, workingTreeFiles: status.workingTreeFiles,
            aheadCount: status.aheadCount, behindCount: status.behindCount,
            aheadOfDefaultCount: status.aheadOfDefaultCount, pr: status.pr,
            sourceControlProviderKind: status.sourceControlProviderKind, worktreePath: status.worktreePath,
            projectId: status.projectId, repository: status.repository,
            linkedPullRequests: links, capabilities: status.capabilities
        )
    }
}

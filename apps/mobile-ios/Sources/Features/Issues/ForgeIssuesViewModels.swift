import Foundation
import Observation

// MARK: - Forge Issues List ViewModel

@Observable
@MainActor
public final class ForgeIssuesListViewModel {
    public let client: any ForgeIssuesClientProtocol

    public var projects: [ForgeIssueProjectOption] = []
    public var selectedProjectID: String?
    public var stateFilter: ForgeIssueState = .open
    public var searchQuery: String = ""
    public var labelsText: String = ""
    public var assignedToMe: Bool = false

    public private(set) var items: [ForgeIssueListItem] = []
    public private(set) var hasMore: Bool = false
    public private(set) var incomplete: Bool = false
    public private(set) var nextPage: Int?
    public private(set) var nextOffset: Int?
    public private(set) var isLoading: Bool = false
    public private(set) var isLoadingMore: Bool = false
    public private(set) var errorMessage: String?
    public private(set) var createdNotice: ForgeIssueCreatedReceipt?

    // Create issue sheet state
    public private(set) var createCapabilities: ForgeIssueWriteCapabilities?
    public private(set) var createCandidates: ForgeIssueWriteCandidates?
    public private(set) var isCreating: Bool = false
    public private(set) var createErrorMessage: String?

    private var searchGeneration: UInt64 = 0
    private var createGeneration: UInt64 = 0

    public init(
        client: any ForgeIssuesClientProtocol,
        initialProjects: [ForgeIssueProjectOption]? = nil
    ) {
        self.client = client
        let resolved = initialProjects ?? client.availableIssueProjects()
        self.projects = resolved
        self.selectedProjectID = resolved.first?.id
    }

    public var selectedProject: ForgeIssueProjectOption? {
        if let id = selectedProjectID, let match = projects.first(where: { $0.id == id }) {
            return match
        }
        return projects.first
    }

    public var canCreateIssue: Bool {
        selectedProject != nil && (resolvedRepositoryForCreate != nil)
    }

    public var resolvedRepositoryForCreate: (host: String, repository: String)? {
        if let project = selectedProject, let repo = project.repository, !repo.isEmpty {
            return (project.host, repo)
        }
        if let first = items.first {
            return (first.host, first.repository)
        }
        return nil
    }

    public func refreshProjects() {
        let fresh = client.availableIssueProjects()
        if !fresh.isEmpty {
            projects = fresh
            if selectedProjectID == nil || !fresh.contains(where: { $0.id == selectedProjectID }) {
                selectedProjectID = fresh.first?.id
            }
        }
    }

    public func resetForProjectChange() {
        searchGeneration &+= 1
        items = []
        hasMore = false
        incomplete = false
        nextPage = nil
        nextOffset = nil
        isLoading = false
        isLoadingMore = false
        errorMessage = nil
        createdNotice = nil
    }

    public func load(reset: Bool = true) async {
        refreshProjects()
        guard let project = selectedProject else {
            items = []
            hasMore = false
            nextPage = nil
            nextOffset = nil
            return
        }
        if reset {
            searchGeneration &+= 1
            isLoading = true
            isLoadingMore = false
            hasMore = false
            nextPage = nil
            nextOffset = nil
            errorMessage = nil
        } else {
            guard !isLoading, !isLoadingMore, hasMore, let nextPage else { return }
            _ = nextPage
            isLoadingMore = true
        }
        let gen = searchGeneration
        defer {
            if gen == searchGeneration {
                isLoading = false
                isLoadingMore = false
            }
        }
        let parsedLabels = labelsText
            .split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        let input = ForgeIssueSearchInput(
            state: stateFilter,
            query: searchQuery,
            labels: parsedLabels,
            assignedToMe: assignedToMe,
            page: reset ? 1 : (nextPage ?? 1),
            offset: reset ? nil : nextOffset
        )
        do {
            let page = try await client.searchForgeIssues(
                environmentID: project.environmentId,
                cwd: project.workspaceRoot,
                input: input,
                threadID: nil
            )
            guard gen == searchGeneration, !Task.isCancelled else { return }
            if reset {
                items = page.items
            } else {
                let existing = Set(items.map(\.id))
                items.append(contentsOf: page.items.filter { !existing.contains($0.id) })
            }
            hasMore = page.hasMore && page.nextPage != nil
            incomplete = page.incomplete
            nextPage = page.nextPage
            nextOffset = page.nextOffset
            errorMessage = nil
        } catch {
            guard gen == searchGeneration, !Task.isCancelled else { return }
            errorMessage = error.localizedDescription
        }
    }

    public func prepareCreate() async {
        createGeneration &+= 1
        let gen = createGeneration
        createErrorMessage = nil
        createCapabilities = nil
        createCandidates = nil
        guard let project = selectedProject, let repo = resolvedRepositoryForCreate else { return }
        let placeholder = ForgeIssueRef(host: repo.host, repository: repo.repository, number: 1)
        do {
            let caps = try await client.loadForgeIssueWriteCapabilities(
                environmentID: project.environmentId,
                cwd: project.workspaceRoot,
                issue: placeholder,
                threadID: nil
            )
            guard gen == createGeneration, !Task.isCancelled else { return }
            createCapabilities = caps
            if caps.metadata {
                let candidates = try? await client.loadForgeIssueWriteCandidates(
                    environmentID: project.environmentId,
                    cwd: project.workspaceRoot,
                    issue: placeholder,
                    expectedAccountID: caps.accountId,
                    query: nil,
                    threadID: nil
                )
                guard gen == createGeneration, !Task.isCancelled else { return }
                createCandidates = candidates
            }
        } catch {
            guard gen == createGeneration, !Task.isCancelled else { return }
            createErrorMessage = error.localizedDescription
        }
    }

    public func searchCreateCandidates(query: String) async {
        guard let project = selectedProject,
              let repo = resolvedRepositoryForCreate,
              let caps = createCapabilities,
              caps.metadata else { return }
        createGeneration &+= 1
        let gen = createGeneration
        let placeholder = ForgeIssueRef(host: repo.host, repository: repo.repository, number: 1)
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            let candidates = try await client.loadForgeIssueWriteCandidates(
                environmentID: project.environmentId,
                cwd: project.workspaceRoot,
                issue: placeholder,
                expectedAccountID: caps.accountId,
                query: trimmed.isEmpty ? nil : trimmed,
                threadID: nil
            )
            guard gen == createGeneration, !Task.isCancelled else { return }
            createCandidates = candidates
        } catch {
            guard gen == createGeneration, !Task.isCancelled else { return }
            createErrorMessage = error.localizedDescription
        }
    }

    @discardableResult
    public func createIssue(
        title: String,
        body: String,
        labels: [String],
        assignees: [String]
    ) async -> ForgeIssueCreatedReceipt? {
        guard let project = selectedProject,
              let repo = resolvedRepositoryForCreate,
              let caps = createCapabilities,
              caps.create,
              !isCreating else {
            return nil
        }
        isCreating = true
        createErrorMessage = nil
        defer { isCreating = false }
        do {
            let receipt = try await client.createForgeIssue(
                environmentID: project.environmentId,
                cwd: project.workspaceRoot,
                host: repo.host,
                repository: repo.repository,
                expectedAccountID: caps.accountId,
                title: title,
                body: body,
                labels: labels.isEmpty ? nil : labels,
                assignees: assignees.isEmpty ? nil : assignees,
                threadID: nil
            )
            createdNotice = receipt
            await load(reset: true)
            return receipt
        } catch {
            createErrorMessage = error.localizedDescription
            return nil
        }
    }
}

// MARK: - Forge Issue Detail ViewModel

@Observable
@MainActor
public final class ForgeIssueDetailViewModel {
    public let environmentID: String
    public let cwd: String
    public let issueRef: ForgeIssueRef
    public let threadID: String?
    public let client: any ForgeIssuesClientProtocol

    public private(set) var detail: ForgeIssueDetail?
    public private(set) var comments: [ForgeIssueComment] = []
    public private(set) var currentCommentPage: Int?
    public private(set) var latestCommentPage: Int?
    public private(set) var hasOlderComments: Bool = false
    public private(set) var capabilities: ForgeIssueWriteCapabilities?

    public private(set) var isLoading: Bool = false
    public private(set) var isLoadingComments: Bool = false
    public private(set) var isSubmitting: Bool = false
    public private(set) var errorMessage: String?
    public private(set) var actionErrorMessage: String?

    let comment: UnsentText
    public var draftComment: String {
        get { comment.text }
        set { comment.text = newValue }
    }

    public private(set) var editCandidates: ForgeIssueWriteCandidates?
    private var editCandidatesGeneration: UInt64 = 0

    private var commentPages: [(page: Int, items: [ForgeIssueComment])] = []
    private var loadGeneration: UInt64 = 0
    private var commentsGeneration: UInt64 = 0
    private static let maxRetainedCommentPages = 3

    public init(
        environmentID: String,
        cwd: String,
        issueRef: ForgeIssueRef,
        threadID: String? = nil,
        client: any ForgeIssuesClientProtocol
    ) {
        self.environmentID = environmentID
        self.cwd = cwd
        self.issueRef = issueRef
        self.threadID = threadID
        self.client = client
        comment = .box("issue:\(environmentID):\(issueRef.host)/\(issueRef.repository)#\(issueRef.number)")
    }

    /// False until the computer has answered, so that an empty list does not pass for an issue without comments.
    public private(set) var hasLoadedComments = false
    public var oldestLoadedCommentPage: Int? { commentPages.first?.page }
    public var newestLoadedCommentPage: Int? { commentPages.last?.page }

    public var hasNewerComments: Bool {
        guard let newest = newestLoadedCommentPage, let latest = latestCommentPage else { return false }
        return newest < latest
    }

    public func loadAll() async {
        loadGeneration &+= 1
        commentsGeneration &+= 1
        let gen = loadGeneration
        isLoading = true
        errorMessage = nil
        defer {
            if gen == loadGeneration { isLoading = false }
        }
        do {
            async let detailTask = client.loadForgeIssueDetail(
                environmentID: environmentID,
                cwd: cwd,
                issue: issueRef,
                threadID: threadID
            )
            async let commentsResultTask: Result<ForgeIssueCommentPage, any Error> = Self.captureResult { [client, environmentID, cwd, issueRef, threadID] in
                try await client.loadForgeIssueComments(
                    environmentID: environmentID,
                    cwd: cwd,
                    issue: issueRef,
                    page: 0,
                    threadID: threadID
                )
            }
            async let capsTask: ForgeIssueWriteCapabilities? = try? await client.loadForgeIssueWriteCapabilities(
                environmentID: environmentID,
                cwd: cwd,
                issue: issueRef,
                threadID: threadID
            )
            let loadedDetail = try await detailTask
            let commentsResult = await commentsResultTask
            let loadedCaps = await capsTask
            guard gen == loadGeneration, !Task.isCancelled else { return }
            detail = loadedDetail
            switch commentsResult {
            case .success(let page):
                let actual = page.page ?? 1
                commentPages = [(page: actual, items: page.items)]
                hasLoadedComments = true
                rebuildFlattenedComments()
                currentCommentPage = actual
                latestCommentPage = actual
                hasOlderComments = page.hasOlder || actual > 1
                actionErrorMessage = nil
            case .failure(let commentError):
                hasLoadedComments = false
                actionErrorMessage = commentError.localizedDescription
            }
            capabilities = loadedCaps
        } catch {
            guard gen == loadGeneration, !Task.isCancelled else { return }
            hasLoadedComments = false
            errorMessage = error.localizedDescription
        }
    }

    private nonisolated static func captureResult<T: Sendable>(
        _ operation: @Sendable () async throws -> T
    ) async -> Result<T, any Error> {
        do { return .success(try await operation()) } catch { return .failure(error) }
    }

    public func loadComments(page: Int, direction: String = "older") async {
        guard page >= 1, !isLoadingComments else { return }
        commentsGeneration &+= 1
        let gen = commentsGeneration
        isLoadingComments = true
        actionErrorMessage = nil
        defer {
            if gen == commentsGeneration { isLoadingComments = false }
        }
        do {
            let result = try await client.loadForgeIssueComments(
                environmentID: environmentID,
                cwd: cwd,
                issue: issueRef,
                page: page,
                threadID: threadID
            )
            guard gen == commentsGeneration, !Task.isCancelled else { return }
            let actual = result.page ?? page
            var merged = commentPages.filter { $0.page != actual }
            merged.append((page: actual, items: result.items))
            merged.sort { $0.page < $1.page }
            if merged.count > Self.maxRetainedCommentPages {
                if direction == "older" {
                    merged = Array(merged.prefix(Self.maxRetainedCommentPages))
                } else {
                    merged = Array(merged.suffix(Self.maxRetainedCommentPages))
                }
            }
            commentPages = merged
            hasLoadedComments = true
            rebuildFlattenedComments()
            currentCommentPage = actual
            let oldest = commentPages.first?.page ?? actual
            hasOlderComments = oldest > 1
        } catch {
            guard gen == commentsGeneration, !Task.isCancelled else { return }
            actionErrorMessage = error.localizedDescription
        }
    }

    private func rebuildFlattenedComments() {
        var seen = Set<UInt64>()
        var flattened: [ForgeIssueComment] = []
        for entry in commentPages {
            for comment in entry.items where seen.insert(comment.id).inserted {
                flattened.append(comment)
            }
        }
        comments = flattened
    }

    @discardableResult
    public func postComment() async -> Bool {
        let body = comment.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !body.isEmpty, !comment.isSending, let caps = capabilities, caps.comment, !isSubmitting else { return false }
        isSubmitting = true
        actionErrorMessage = nil
        defer { isSubmitting = false }
        do {
            let posted: Void? = try await comment.send { text in
                try await client.commentOnForgeIssue(
                    environmentID: environmentID,
                    cwd: cwd,
                    issue: issueRef,
                    expectedAccountID: caps.accountId,
                    body: text,
                    threadID: threadID
                )
            }
            guard posted != nil else { return false }
            await loadAll()
            return true
        } catch {
            actionErrorMessage = error.localizedDescription
            return false
        }
    }

    @discardableResult
    public func setState(_ nextState: ForgeIssueState, reason: ForgeIssueStateReason?) async -> Bool {
        guard let caps = capabilities, !isSubmitting else { return false }
        if nextState == .closed && !caps.close { return false }
        if nextState == .open && !caps.reopen { return false }
        isSubmitting = true
        actionErrorMessage = nil
        defer { isSubmitting = false }
        do {
            try await client.setForgeIssueState(
                environmentID: environmentID,
                cwd: cwd,
                issue: issueRef,
                expectedAccountID: caps.accountId,
                state: nextState,
                stateReason: reason,
                threadID: threadID
            )
            await loadAll()
            return true
        } catch {
            actionErrorMessage = error.localizedDescription
            return false
        }
    }

    var linkContext: ForgeLinkContext {
        let projects = client.availableIssueProjects()
        let current = projects.first { $0.environmentId == environmentID && $0.workspaceRoot == cwd }
        return ForgeLinkContext(
            environmentID: environmentID, projectID: current?.projectId, host: issueRef.host, threadID: threadID, projects: projects
        )
    }

    /// The host replaces the whole set and takes at most 30 names, so saving more would drop the rest.
    public var hasTooMuchMetadata: Bool {
        guard let detail else { return false }
        return max(detail.labels.count, detail.assignees.count) > ForgeIssueCandidateChips.limit
    }

    public var canEditMetadata: Bool {
        guard let caps = capabilities, detail != nil else { return false }
        return caps.update && caps.metadata && !hasTooMuchMetadata
    }

    public func loadEditCandidates(query: String? = nil) async {
        guard canEditMetadata, let caps = capabilities else { return }
        editCandidatesGeneration &+= 1
        let gen = editCandidatesGeneration
        actionErrorMessage = nil
        do {
            let found = try await client.loadForgeIssueWriteCandidates(
                environmentID: environmentID, cwd: cwd, issue: issueRef, expectedAccountID: caps.accountId,
                query: query, threadID: threadID
            )
            guard gen == editCandidatesGeneration, !Task.isCancelled else { return }
            editCandidates = found
        } catch {
            guard gen == editCandidatesGeneration, !Task.isCancelled else { return }
            actionErrorMessage = error.localizedDescription
        }
    }

    @discardableResult
    public func update(title: String?, body: String?, labels: [String]? = nil, assignees: [String]? = nil) async -> Bool {
        guard let caps = capabilities, caps.update, !isSubmitting else { return false }
        guard (labels == nil && assignees == nil) || canEditMetadata else { return false }
        // Never overwrite a truncated issue body from a partial client prefix.
        let safeBody: String? = (detail?.bodyTruncated == true) ? nil : body
        guard title != nil || safeBody != nil || labels != nil || assignees != nil else { return false }
        isSubmitting = true
        actionErrorMessage = nil
        defer { isSubmitting = false }
        do {
            try await client.updateForgeIssue(
                environmentID: environmentID,
                cwd: cwd,
                issue: issueRef,
                expectedAccountID: caps.accountId,
                title: title,
                body: safeBody,
                labels: labels,
                assignees: assignees,
                threadID: threadID
            )
            await loadAll()
            return true
        } catch {
            actionErrorMessage = error.localizedDescription
            return false
        }
    }
}

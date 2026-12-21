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
            errorMessage = nil
        } else {
            guard hasMore, let nextPage, !isLoadingMore else { return }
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
            createCapabilities = caps
            if caps.metadata {
                createCandidates = try? await client.loadForgeIssueWriteCandidates(
                    environmentID: project.environmentId,
                    cwd: project.workspaceRoot,
                    issue: placeholder,
                    expectedAccountID: caps.accountId,
                    query: nil,
                    threadID: nil
                )
            }
        } catch {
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

    public var draftComment: String = ""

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
    }

    public var hasNewerComments: Bool {
        guard let current = currentCommentPage, let latest = latestCommentPage else { return false }
        return current < latest
    }

    public func loadAll() async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            async let detailTask = client.loadForgeIssueDetail(
                environmentID: environmentID,
                cwd: cwd,
                issue: issueRef,
                threadID: threadID
            )
            async let commentsTask: ForgeIssueCommentPage? = try? await client.loadForgeIssueComments(
                environmentID: environmentID,
                cwd: cwd,
                issue: issueRef,
                page: 0,
                threadID: threadID
            )
            async let capsTask: ForgeIssueWriteCapabilities? = try? await client.loadForgeIssueWriteCapabilities(
                environmentID: environmentID,
                cwd: cwd,
                issue: issueRef,
                threadID: threadID
            )
            detail = try await detailTask
            if let page = await commentsTask {
                comments = page.items
                currentCommentPage = page.page ?? 1
                latestCommentPage = page.page ?? 1
                hasOlderComments = page.hasOlder || ((page.page ?? 1) > 1)
            }
            capabilities = await capsTask
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func loadComments(page: Int) async {
        guard page >= 1, !isLoadingComments else { return }
        isLoadingComments = true
        actionErrorMessage = nil
        defer { isLoadingComments = false }
        do {
            let result = try await client.loadForgeIssueComments(
                environmentID: environmentID,
                cwd: cwd,
                issue: issueRef,
                page: page,
                threadID: threadID
            )
            comments = result.items
            let actual = result.page ?? page
            currentCommentPage = actual
            hasOlderComments = result.hasOlder || actual > 1
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    @discardableResult
    public func postComment() async -> Bool {
        let body = draftComment.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !body.isEmpty, let caps = capabilities, caps.comment, !isSubmitting else { return false }
        isSubmitting = true
        actionErrorMessage = nil
        defer { isSubmitting = false }
        do {
            try await client.commentOnForgeIssue(
                environmentID: environmentID,
                cwd: cwd,
                issue: issueRef,
                expectedAccountID: caps.accountId,
                body: draftComment,
                threadID: threadID
            )
            draftComment = ""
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

    @discardableResult
    public func update(title: String?, body: String?) async -> Bool {
        guard let caps = capabilities, caps.update, !isSubmitting else { return false }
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
                body: body,
                labels: nil,
                assignees: nil,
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

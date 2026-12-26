import Foundation
import Observation

/// Empty, loading, or error state shown by the new-task branch picker when no rows are visible.
public enum NewTaskBranchEmptyState: Equatable, Sendable {
    case loading
    case error(String)
    case noMatches
    case empty

    public var message: String {
        switch self {
        case .loading:
            return GoatL10n.sourceText("Loading branches…")
        case .error(let message):
            return message
        case .noMatches:
            return GoatL10n.sourceText("No matching branches")
        case .empty:
            return GoatL10n.sourceText("No branches available")
        }
    }

    public var showsRetryButton: Bool {
        if case .error = self {
            return true
        }
        return false
    }
}

/// Pure state and pagination logic for the new-task branch picker
/// (RN `NewTaskContextPickerScreens.tsx:363-625`, `usePaginatedBranches`).
@MainActor
@Observable
public final class NewTaskBranchListModel {
    public typealias DebounceScheduler = @MainActor (_ delay: TimeInterval, _ work: @escaping @MainActor () -> Void) -> Void

    /// RN `BRANCH_SEARCH_DEBOUNCE_MS = 150`.
    public static let searchDebounceSeconds: TimeInterval = 0.15

    public static let defaultDebounceScheduler: DebounceScheduler = { delay, work in
        Task { @MainActor in
            let nanoseconds = UInt64(max(0, delay) * 1_000_000_000)
            try? await Task.sleep(nanoseconds: nanoseconds)
            guard !Task.isCancelled else { return }
            work()
        }
    }

    public let flow: NewTaskFlowStore
    @ObservationIgnored private let explicitDraftId: String?
    @ObservationIgnored private let debounceInterval: TimeInterval
    @ObservationIgnored private let debounceScheduler: DebounceScheduler

    public private(set) var query: String = ""
    public private(set) var debouncedQuery: String = ""
    public private(set) var branches: [NewTaskBranchRef] = []
    public private(set) var nextCursor: Int?
    public private(set) var isLoadingInitial: Bool = false
    public private(set) var isLoadingMore: Bool = false
    public private(set) var errorMessage: String?
    public private(set) var checkingOutBranchName: String?

    private var hasLoadedOnce: Bool = false
    private var storeRevision: Int = 0
    @ObservationIgnored private var loadGeneration: UInt64 = 0
    @ObservationIgnored private var debounceGeneration: UInt64 = 0
    @ObservationIgnored private var activeLoadTask: Task<Void, Never>?
    @ObservationIgnored private nonisolated(unsafe) var storeObserver: (any NSObjectProtocol)?

    public init(
        flow: NewTaskFlowStore,
        draftId: String? = nil,
        debounceInterval: TimeInterval = NewTaskBranchListModel.searchDebounceSeconds,
        debounceScheduler: @escaping DebounceScheduler = NewTaskBranchListModel.defaultDebounceScheduler
    ) {
        self.flow = flow
        self.explicitDraftId = draftId
        self.debounceInterval = debounceInterval
        self.debounceScheduler = debounceScheduler
        self.storeObserver = NotificationCenter.default.addObserver(
            forName: NewTaskDraftStore.errorDidChangeNotification,
            object: flow.store,
            queue: nil
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.storeRevision &+= 1
            }
        }
    }

    deinit {
        if let observer = storeObserver {
            NotificationCenter.default.removeObserver(observer)
        }
    }

    // MARK: - Derived Draft & Mode State

    public var resolvedDraftId: String? {
        explicitDraftId ?? flow.activeDraftId
    }

    public var activeRecord: NewTaskDraftRecord? {
        _ = storeRevision
        return resolvedDraftId.flatMap { flow.store.record($0) }
    }

    public var project: NewTaskProjectOption? {
        activeRecord.flatMap { flow.project(for: $0) }
    }

    public var workspaceMode: NewTaskWorkspaceMode {
        activeRecord?.workspace.mode ?? .local
    }

    /// Local mode lists local refs; worktree mode lists both local and remote refs.
    public var refKind: NewTaskRefKind {
        workspaceMode == .worktree ? .all : .local
    }

    public var navigationTitle: String {
        workspaceMode == .worktree ? GoatL10n.sourceText("Base branch") : GoatL10n.sourceText("Branch")
    }

    public var showsStartFromRemote: Bool {
        workspaceMode == .worktree
    }

    public var startFromOrigin: Bool {
        activeRecord?.workspace.startFromOrigin ?? false
    }

    public var sanitizedQuery: String {
        Self.sanitizeQuery(query)
    }

    public var isDebouncingQuery: Bool {
        sanitizedQuery != debouncedQuery
    }

    public var isLoading: Bool {
        isDebouncingQuery || isLoadingInitial || (!hasLoadedOnce && hasValidProjectRoot)
    }

    public var hasMore: Bool {
        nextCursor != nil
    }

    public var visibleBranches: [NewTaskBranchRef] {
        Self.filterBranches(branches, rawQuery: query)
    }

    public var selectedBranchName: String? {
        activeRecord?.workspace.branch?.name
            ?? branches.first(where: { $0.current })?.name
            ?? branches.first(where: { $0.isDefault })?.name
    }

    public var isCheckingOut: Bool {
        flow.isCheckingOut(resolvedDraftId)
    }

    public var emptyState: NewTaskBranchEmptyState? {
        guard visibleBranches.isEmpty else { return nil }
        if isLoading {
            return .loading
        }
        if let errorMessage, !errorMessage.isEmpty {
            return .error(errorMessage)
        }
        if !query.isEmpty {
            return .noMatches
        }
        return .empty
    }

    /// Key for SwiftUI `.task(id:)` so changing the draft, project, or workspace mode reloads page 1.
    public var targetKey: String {
        let envId = project?.environmentId ?? ""
        let cwd = project?.workspaceRoot ?? ""
        return "\(resolvedDraftId ?? "")|\(envId)|\(cwd)|\(refKind.rawValue)"
    }

    private var hasValidProjectRoot: Bool {
        guard let root = project?.workspaceRoot else { return false }
        return !root.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    // MARK: - Pure Filtering Helpers

    /// Mirrors RN `sanitizeNewRefName` (`packages/shared/src/git.ts:329`):
    /// replaces only Git-rejected ASCII whitespace sequences with `-`.
    public static func sanitizeQuery(_ raw: String) -> String {
        let gitWhitespace = CharacterSet(charactersIn: " \t\n\r\u{000C}\u{000B}")
        let trimmed = raw.trimmingCharacters(in: gitWhitespace)
        guard !trimmed.isEmpty else { return "" }
        var result = ""
        result.reserveCapacity(trimmed.count)
        var previousWasWhitespace = false
        for scalar in trimmed.unicodeScalars {
            if gitWhitespace.contains(scalar) {
                if !previousWasWhitespace {
                    result.append("-")
                    previousWasWhitespace = true
                }
            } else {
                result.unicodeScalars.append(scalar)
                previousWasWhitespace = false
            }
        }
        return result
    }

    /// Mirrors RN `filterNewTaskBranches` (`new-task-context-presentation.ts:109-117`).
    public static func filterBranches(
        _ branches: [NewTaskBranchRef],
        rawQuery: String
    ) -> [NewTaskBranchRef] {
        let needle = sanitizeQuery(rawQuery).lowercased()
        guard !needle.isEmpty else { return branches }
        return branches.filter { $0.name.lowercased().contains(needle) }
    }

    // MARK: - Row Helpers

    public func badge(for branch: NewTaskBranchRef) -> String? {
        newTaskBranchBadge(branch, projectRoot: project?.workspaceRoot)?.uppercased(with: GoatL10n.activeLocale)
    }

    public func isSelected(_ branch: NewTaskBranchRef) -> Bool {
        selectedBranchName == branch.name
    }

    public func shouldLoadMore(for branch: NewTaskBranchRef) -> Bool {
        guard hasMore, !isLoadingInitial, !isLoadingMore else { return false }
        let visible = visibleBranches
        guard let index = visible.firstIndex(where: { $0.id == branch.id }) else { return false }
        let thresholdIndex = max(0, visible.count - 3)
        return index >= thresholdIndex
    }

    // MARK: - User Actions

    public func updateQuery(_ rawQuery: String) {
        query = rawQuery
        let target = sanitizedQuery
        debounceGeneration &+= 1
        let generation = debounceGeneration
        if target == debouncedQuery {
            return
        }
        debounceScheduler(debounceInterval) { [weak self] in
            guard let self, self.debounceGeneration == generation else { return }
            self.debouncedQuery = target
            self.activeLoadTask?.cancel()
            self.activeLoadTask = Task { @MainActor [weak self] in
                await self?.loadInitial(refresh: false)
            }
        }
    }

    public func setStartFromOrigin(_ value: Bool) {
        guard let draftId = resolvedDraftId else { return }
        flow.store.update(draftId) { record in
            record.workspace.startFromOrigin = value
        }
        storeRevision &+= 1
    }

    @discardableResult
    public func selectBranch(_ branch: NewTaskBranchRef) async -> Bool {
        guard let draftId = resolvedDraftId,
              activeRecord != nil,
              !flow.isCheckingOut(draftId) else {
            return false
        }
        // The flow checks a fleet machine first ("stays on its branch"), then write scope, as RN does
        // (NewTaskContextPickerScreens.tsx:402-419).
        checkingOutBranchName = branch.name
        defer { checkingOutBranchName = nil }
        let ok = await flow.selectBranch(branch, draftId: draftId)
        storeRevision &+= 1
        return ok
    }

    // MARK: - Loading & Paging

    public func loadInitial(refresh: Bool = false) async {
        loadGeneration &+= 1
        let generation = loadGeneration
        guard let project,
              !project.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            branches = []
            nextCursor = nil
            errorMessage = nil
            isLoadingInitial = false
            isLoadingMore = false
            hasLoadedOnce = true
            return
        }

        isLoadingInitial = true
        isLoadingMore = false
        errorMessage = nil
        nextCursor = nil

        do {
            let page = try await flow.client.loadNewTaskBranches(
                environmentId: project.environmentId,
                cwd: project.workspaceRoot,
                query: debouncedQuery,
                refKind: refKind,
                cursor: nil,
                refresh: refresh
            )
            guard generation == loadGeneration else { return }
            branches = Self.dedupeBranches(page.refs)
            nextCursor = page.nextCursor
            errorMessage = nil
            isLoadingInitial = false
            hasLoadedOnce = true
        } catch is CancellationError {
            guard generation == loadGeneration else { return }
            isLoadingInitial = false
        } catch {
            guard generation == loadGeneration else { return }
            branches = []
            nextCursor = nil
            let trimmed = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            errorMessage = trimmed.isEmpty ? GoatL10n.sourceText("Failed to load refs.") : trimmed
            isLoadingInitial = false
            hasLoadedOnce = true
        }
    }

    public func loadNextPage() async {
        guard let cursor = nextCursor, !isLoadingInitial, !isLoadingMore else { return }
        guard let project,
              !project.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return
        }
        let generation = loadGeneration
        isLoadingMore = true
        errorMessage = nil

        do {
            let page = try await flow.client.loadNewTaskBranches(
                environmentId: project.environmentId,
                cwd: project.workspaceRoot,
                query: debouncedQuery,
                refKind: refKind,
                cursor: cursor,
                refresh: false
            )
            guard generation == loadGeneration else { return }
            branches = Self.mergeBranches(existing: branches, incoming: page.refs)
            nextCursor = page.nextCursor
            isLoadingMore = false
        } catch is CancellationError {
            guard generation == loadGeneration else { return }
            isLoadingMore = false
        } catch {
            guard generation == loadGeneration else { return }
            let trimmed = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            errorMessage = trimmed.isEmpty ? GoatL10n.sourceText("Failed to load refs.") : trimmed
            isLoadingMore = false
        }
    }

    public func refresh() async {
        await loadInitial(refresh: true)
    }

    public func retry() async {
        await loadInitial(refresh: true)
    }

    /// Awaits any search-triggered load currently in flight (used by deterministic tests).
    public func waitForCurrentLoad() async {
        await activeLoadTask?.value
    }

    // MARK: - Deduplication

    private static func dedupeBranches(_ refs: [NewTaskBranchRef]) -> [NewTaskBranchRef] {
        mergeBranches(existing: [], incoming: refs)
    }

    private static func mergeBranches(
        existing: [NewTaskBranchRef],
        incoming: [NewTaskBranchRef]
    ) -> [NewTaskBranchRef] {
        var result = existing
        var indexById: [String: Int] = [:]
        indexById.reserveCapacity(existing.count + incoming.count)
        for (index, branch) in existing.enumerated() {
            indexById[branch.id] = index
        }
        for branch in incoming {
            if let existingIndex = indexById[branch.id] {
                result[existingIndex] = branch
            } else {
                indexById[branch.id] = result.count
                result.append(branch)
            }
        }
        return result
    }
}

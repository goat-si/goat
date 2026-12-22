import Foundation
import Observation

/// ViewModel driving the Worktree Inventory & Thread Workspace Status sheet (`U-P1-4`).
@Observable
@MainActor
public final class WorktreeInventoryViewModel {
    public enum LoadState: Sendable, Equatable {
        case idle
        case loading
        case loaded
        case failed(String)
    }

    public let environmentID: String?
    public let threadID: String?
    public let repoFilter: String?

    public private(set) var loadState: LoadState = .idle
    public private(set) var inventory: WorktreeInventorySnapshot?
    public private(set) var workspaceStatus: ThreadWorkspaceStatusSnapshot?
    public private(set) var isRestoring = false
    public private(set) var actionError: String?
    public var searchQuery: String = ""

    @ObservationIgnored private let client: any GoatWorktreeInventoryClientProtocol
    @ObservationIgnored private let restoreHandler: (@Sendable (String) async throws -> ThreadWorkspaceRestoreResult)?
    @ObservationIgnored private var loadGeneration: UInt64 = 0

    public init(
        client: any GoatWorktreeInventoryClientProtocol,
        environmentID: String? = nil,
        threadID: String? = nil,
        repoFilter: String? = nil,
        restoreHandler: (@Sendable (String) async throws -> ThreadWorkspaceRestoreResult)? = nil
    ) {
        self.client = client
        self.environmentID = environmentID
        self.threadID = threadID
        self.repoFilter = repoFilter
        self.restoreHandler = restoreHandler
    }

    public var filteredWorktrees: [WorktreeInventoryItem] {
        let rows = inventory?.worktrees ?? []
        let trimmed = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !trimmed.isEmpty else { return rows }
        return rows.filter { row in
            row.path.lowercased().contains(trimmed)
                || row.repository.lowercased().contains(trimmed)
                || (row.branch?.lowercased().contains(trimmed) ?? false)
        }
    }

    public var snapshots: [WorktreeSnapshotItem] {
        inventory?.snapshots ?? []
    }

    public var canRestoreThreadWorkspace: Bool {
        guard threadID != nil, restoreHandler != nil, let status = workspaceStatus else { return false }
        return status.state != .present && (status.recreatable || status.snapshot != nil)
    }

    public func load(showFullScreenLoading: Bool = true) async {
        loadGeneration &+= 1
        let generation = loadGeneration
        if showFullScreenLoading || inventory == nil {
            loadState = .loading
        }
        actionError = nil
        do {
            let loadedInventory = try await client.listWorktrees(environmentID: environmentID, repo: repoFilter)
            guard generation == loadGeneration else { return }
            let loadedStatus: ThreadWorkspaceStatusSnapshot?
            if let threadID, !threadID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                loadedStatus = try await client.getThreadWorkspaceStatus(threadID: threadID)
            } else {
                loadedStatus = nil
            }
            guard generation == loadGeneration else { return }
            inventory = loadedInventory
            if loadedStatus != nil { workspaceStatus = loadedStatus }
            loadState = .loaded
        } catch {
            guard generation == loadGeneration else { return }
            if showFullScreenLoading || inventory == nil {
                loadState = .failed(error.localizedDescription)
            } else {
                actionError = error.localizedDescription
            }
        }
    }

    public func restoreCurrentThreadWorkspace() async {
        guard let threadID, let restoreHandler, !isRestoring else { return }
        isRestoring = true
        actionError = nil
        defer { isRestoring = false }
        do {
            _ = try await restoreHandler(threadID)
            await load(showFullScreenLoading: false)
        } catch {
            actionError = error.localizedDescription
        }
    }
}

import Foundation
import Observation

/// ViewModel driving the Worktree Inventory & Thread Workspace Status sheet (`U-P1-4`).
@Observable
@MainActor
public final class WorktreeInventoryViewModel: Identifiable {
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
    @ObservationIgnored private let removalClient: (any GoatWorktreeRemovalClientProtocol)?
    @ObservationIgnored private let restoreHandler: (@Sendable (String) async throws -> ThreadWorkspaceRestoreResult)?
    @ObservationIgnored private var loadGeneration: UInt64 = 0

    /// The machine the listed rows belong to. A removal by path is always sent back to it.
    public private(set) var listedEnvironmentID: String?
    /// Set when another machine relays this thread: its worktrees cannot be listed or removed by path.
    public private(set) var relayedMachineName: String?
    public private(set) var pendingRemoval: WorktreePendingRemoval?
    public private(set) var removingPath: String?
    public private(set) var removalErrors: [String: String] = [:]
    public private(set) var isRemovalUnavailable = false

    public init(
        client: any GoatWorktreeInventoryClientProtocol,
        environmentID: String? = nil,
        threadID: String? = nil,
        repoFilter: String? = nil,
        removalClient: (any GoatWorktreeRemovalClientProtocol)? = nil,
        restoreHandler: (@Sendable (String) async throws -> ThreadWorkspaceRestoreResult)? = nil
    ) {
        self.client = client
        self.environmentID = environmentID
        self.threadID = threadID
        self.repoFilter = repoFilter
        self.removalClient = removalClient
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
            let host = try await removalClient?.worktreeHost(environmentID: environmentID, threadID: threadID)
            guard generation == loadGeneration else { return }
            let loadedInventory: WorktreeInventorySnapshot
            var listedFrom = environmentID
            var relayedThrough: String?
            switch host {
            case .relayed(let machineName):
                relayedThrough = machineName
                listedFrom = nil
                loadedInventory = WorktreeInventorySnapshot(worktrees: [], snapshots: [], truncated: false)
            case .direct(let resolved):
                listedFrom = resolved
                loadedInventory = try await client.listWorktrees(environmentID: resolved, repo: repoFilter)
            case nil:
                loadedInventory = try await client.listWorktrees(environmentID: environmentID, repo: repoFilter)
            }
            guard generation == loadGeneration else { return }
            let loadedStatus: ThreadWorkspaceStatusSnapshot?
            if let threadID, !threadID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                loadedStatus = try await client.getThreadWorkspaceStatus(threadID: threadID)
            } else {
                loadedStatus = nil
            }
            guard generation == loadGeneration else { return }
            inventory = loadedInventory
            listedEnvironmentID = listedFrom
            relayedMachineName = relayedThrough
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

    // MARK: - Removal

    /// The web's rule (WEB/WorktreeTableSection.tsx): never the main checkout, never while a thread works in it.
    public func canRemove(_ item: WorktreeInventoryItem) -> Bool {
        removalClient != nil && !isRemovalUnavailable && listedEnvironmentID != nil
            && !item.isMain && !item.threads.contains(where: \.busy)
    }

    /// A relayed thread has no list, so its own worktree is removed by thread.
    public var canRemoveThreadWorkspace: Bool {
        removalClient != nil && !isRemovalUnavailable && relayedMachineName != nil && threadID != nil
            && workspaceStatus?.state == .present && workspaceStatus?.worktreePath?.isEmpty == false
    }

    public func requestRemoval(_ item: WorktreeInventoryItem) {
        guard canRemove(item), removingPath == nil else { return }
        pendingRemoval = WorktreePendingRemoval(
            target: .path(item.path), environmentID: listedEnvironmentID, path: item.path, item: item
        )
    }

    public func requestThreadWorkspaceRemoval() {
        guard canRemoveThreadWorkspace, removingPath == nil,
              let threadID, let path = workspaceStatus?.worktreePath else { return }
        pendingRemoval = WorktreePendingRemoval(
            target: .thread(threadID), environmentID: environmentID, path: path, item: nil
        )
    }

    public func cancelRemoval() {
        pendingRemoval = nil
    }

    /// Runs a confirmed removal. Unsaved work asks a second time and is only then forced.
    public func confirmRemoval(_ removal: WorktreePendingRemoval) async {
        guard let removalClient, removingPath == nil else { return }
        pendingRemoval = nil
        removingPath = removal.path
        removalErrors[removal.path] = nil
        defer { removingPath = nil }
        do {
            _ = try await removalClient.removeWorktree(
                environmentID: removal.environmentID, target: removal.target, force: removal.force
            )
            await load(showFullScreenLoading: false)
        } catch let refusal as WorktreeRemovalRefusal where refusal.reason == .unsavedWork && !removal.force {
            pendingRemoval = removal.forced
        } catch let refusal as WorktreeRemovalRefusal where refusal.reason == .unavailable {
            isRemovalUnavailable = true
            removalErrors[removal.path] = refusal.message
        } catch {
            // The host may have finished after a timeout, so show its real state beside the error.
            await load(showFullScreenLoading: false)
            removalErrors[removal.path] = error.localizedDescription
        }
    }
}

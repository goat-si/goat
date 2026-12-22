import Foundation

/// Models for `list_worktrees` (`crates/goat2-contracts/src/worktree_inventory.rs`) and
/// `get_thread_workspace_status` (`crates/goat2-contracts/src/storage_cleanup.rs`) (`U-P1-4`).

public struct WorktreeInventoryThreadRef: Sendable, Equatable, Hashable, Identifiable {
    public var id: String { threadID }
    public let threadID: String
    public let title: String
    public let status: String
    public let archived: Bool
    public let busy: Bool

    public init(threadID: String, title: String, status: String, archived: Bool, busy: Bool) {
        self.threadID = threadID
        self.title = title
        self.status = status
        self.archived = archived
        self.busy = busy
    }
}

public struct WorktreeCleanupPlan: Sendable, Equatable, Hashable {
    public let planned: Bool
    public let reason: String

    public init(planned: Bool, reason: String) {
        self.planned = planned
        self.reason = reason
    }
}

public struct WorktreeBuildArtifactsSummary: Sendable, Equatable, Hashable {
    public let folders: [String]
    public let bytes: UInt64?
    public let dsymCount: UInt32

    public init(folders: [String], bytes: UInt64?, dsymCount: UInt32) {
        self.folders = folders
        self.bytes = bytes
        self.dsymCount = dsymCount
    }
}

public struct WorktreeInventoryItem: Sendable, Equatable, Hashable, Identifiable {
    public var id: String { path }
    public let path: String
    public let repository: String
    public let branch: String?
    public let isMain: Bool
    public let isMissing: Bool
    public let isManaged: Bool
    public let threads: [WorktreeInventoryThreadRef]
    public let dirtyCount: UInt64?
    public let aheadCount: UInt64?
    public let projectID: String?
    public let sizeBytes: UInt64?
    public let lastUsedAt: String?
    public let cleanup: WorktreeCleanupPlan?
    public let buildArtifacts: WorktreeBuildArtifactsSummary?

    public init(
        path: String,
        repository: String,
        branch: String?,
        isMain: Bool,
        isMissing: Bool,
        isManaged: Bool,
        threads: [WorktreeInventoryThreadRef],
        dirtyCount: UInt64?,
        aheadCount: UInt64?,
        projectID: String?,
        sizeBytes: UInt64?,
        lastUsedAt: String?,
        cleanup: WorktreeCleanupPlan?,
        buildArtifacts: WorktreeBuildArtifactsSummary?
    ) {
        self.path = path
        self.repository = repository
        self.branch = branch
        self.isMain = isMain
        self.isMissing = isMissing
        self.isManaged = isManaged
        self.threads = threads
        self.dirtyCount = dirtyCount
        self.aheadCount = aheadCount
        self.projectID = projectID
        self.sizeBytes = sizeBytes
        self.lastUsedAt = lastUsedAt
        self.cleanup = cleanup
        self.buildArtifacts = buildArtifacts
    }
}

public struct WorktreeSnapshotItem: Sendable, Equatable, Hashable, Identifiable {
    public var id: String { "\(threadID)::\(snapshotSHA)" }
    public let threadID: String
    public let worktreePath: String
    public let branch: String?
    public let baseRef: String?
    public let headSHA: String
    public let snapshotSHA: String
    public let snapshotRef: String
    public let createdAt: String
    public let reason: String
    public let restoredAt: String?

    public init(
        threadID: String,
        worktreePath: String,
        branch: String?,
        baseRef: String?,
        headSHA: String,
        snapshotSHA: String,
        snapshotRef: String,
        createdAt: String,
        reason: String,
        restoredAt: String?
    ) {
        self.threadID = threadID
        self.worktreePath = worktreePath
        self.branch = branch
        self.baseRef = baseRef
        self.headSHA = headSHA
        self.snapshotSHA = snapshotSHA
        self.snapshotRef = snapshotRef
        self.createdAt = createdAt
        self.reason = reason
        self.restoredAt = restoredAt
    }
}

public struct WorktreeInventorySnapshot: Sendable, Equatable, Hashable {
    public let worktrees: [WorktreeInventoryItem]
    public let snapshots: [WorktreeSnapshotItem]
    public let truncated: Bool

    public init(
        worktrees: [WorktreeInventoryItem],
        snapshots: [WorktreeSnapshotItem],
        truncated: Bool
    ) {
        self.worktrees = worktrees
        self.snapshots = snapshots
        self.truncated = truncated
    }
}

public enum ThreadWorkspaceStateKind: Sendable, Equatable, Hashable {
    case present
    case cleaned
    case missing
    case none
    case unknown(String)

    public init(wire: String) {
        switch wire.lowercased() {
        case "present": self = .present
        case "cleaned": self = .cleaned
        case "missing": self = .missing
        case "none": self = .none
        default: self = .unknown(wire)
        }
    }
}

public struct ThreadWorkspaceStatusSnapshot: Sendable, Equatable, Hashable {
    public let threadID: String
    public let state: ThreadWorkspaceStateKind
    public let worktreePath: String?
    public let branch: String?
    public let snapshot: WorktreeSnapshotItem?
    public let setupIncomplete: Bool
    public let recreatable: Bool

    public init(
        threadID: String,
        state: ThreadWorkspaceStateKind,
        worktreePath: String?,
        branch: String?,
        snapshot: WorktreeSnapshotItem?,
        setupIncomplete: Bool = false,
        recreatable: Bool = false
    ) {
        self.threadID = threadID
        self.state = state
        self.worktreePath = worktreePath
        self.branch = branch
        self.snapshot = snapshot
        self.setupIncomplete = setupIncomplete
        self.recreatable = recreatable
    }
}

/// Phone-allowed worktree inventory & workspace status RPC seam (`list_worktrees`, `get_thread_workspace_status`).
public protocol GoatWorktreeInventoryClientProtocol: Sendable {
    func listWorktrees(environmentID: String?, repo: String?) async throws -> WorktreeInventorySnapshot
    func getThreadWorkspaceStatus(threadID: String) async throws -> ThreadWorkspaceStatusSnapshot
}

public extension GoatWorktreeInventoryClientProtocol {
    func listWorktrees(environmentID: String? = nil, repo: String? = nil) async throws -> WorktreeInventorySnapshot {
        try await listWorktrees(environmentID: environmentID, repo: repo)
    }
}

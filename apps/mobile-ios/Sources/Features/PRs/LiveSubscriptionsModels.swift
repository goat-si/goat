import Foundation

// MARK: - PAR-11 Live Subscription Event Models & Protocol

/// Event emitted by `subscribe_pull_request` (`HostFrame::PullRequestChanged`).
public struct LivePullRequestSubscriptionEvent: Sendable, Equatable {
    public let environmentID: String
    public let subID: String
    public let number: Int?
    public let state: String?
    public let title: String?
    public let rawDetailJSON: String

    public init(
        environmentID: String,
        subID: String,
        number: Int? = nil,
        state: String? = nil,
        title: String? = nil,
        rawDetailJSON: String
    ) {
        self.environmentID = environmentID
        self.subID = subID
        self.number = number
        self.state = state
        self.title = title
        self.rawDetailJSON = rawDetailJSON
    }
}

/// Event emitted by `subscribe_pull_request_refreshes` (`HostFrame::PullRequestRefreshes`).
public struct LivePullRequestRefreshEvent: Sendable, Equatable {
    public let environmentID: String
    public let subID: String
    public let epoch: UInt64

    public init(environmentID: String, subID: String, epoch: UInt64) {
        self.environmentID = environmentID
        self.subID = subID
        self.epoch = epoch
    }
}

/// Event emitted by `subscribe_vcs_branch` (`HostFrame::VcsBranchChanged`).
public struct LiveVcsBranchSubscriptionEvent: Sendable, Equatable {
    public let environmentID: String
    public let subID: String
    public let cwd: String
    public let refName: String?
    public let isRepo: Bool

    public init(
        environmentID: String,
        subID: String,
        cwd: String,
        refName: String?,
        isRepo: Bool
    ) {
        self.environmentID = environmentID
        self.subID = subID
        self.cwd = cwd
        self.refName = refName
        self.isRepo = isRepo
    }
}

/// Event emitted by `subscribe_vcs_status` (`HostFrame::VcsStatusChanged`).
public struct LiveVcsStatusSubscriptionEvent: Sendable, Equatable {
    public let environmentID: String
    public let subID: String
    public let cwd: String
    public let revision: UInt64
    public let updateKind: String?
    public let rawStatusJSON: String

    public init(
        environmentID: String,
        subID: String,
        cwd: String,
        revision: UInt64,
        updateKind: String? = nil,
        rawStatusJSON: String
    ) {
        self.environmentID = environmentID
        self.subID = subID
        self.cwd = cwd
        self.revision = revision
        self.updateKind = updateKind
        self.rawStatusJSON = rawStatusJSON
    }
}

/// Event emitted by `subscribe_workspace` (`HostFrame::WorkspaceWatching` & `HostFrame::WorkspaceChanged`).
public enum LiveWorkspaceSubscriptionEvent: Sendable, Equatable {
    case watching(environmentID: String, subID: String, directories: [String], failed: [String])
    case changed(environmentID: String, subID: String, directories: [String], overflow: Bool)
}

/// Event emitted by `subscribe_usage` (`HostFrame::Usage`).
public struct LiveUsageSubscriptionEvent: Sendable, Equatable {
    public let environmentID: String
    public let subID: String
    public let rawSnapshotJSON: String

    public init(environmentID: String, subID: String, rawSnapshotJSON: String) {
        self.environmentID = environmentID
        self.subID = subID
        self.rawSnapshotJSON = rawSnapshotJSON
    }
}

/// Event emitted by `subscribe_fleet_usage` (`HostFrame::FleetUsage` & `HostFrame::FleetUsageDelta`).
public enum LiveFleetUsageSubscriptionEvent: Sendable, Equatable {
    case snapshot(environmentID: String, subID: String, seq: UInt64, rawMachinesJSON: String)
    case delta(environmentID: String, subID: String, seq: UInt64, rawUpdatedJSON: String, removed: [String])
}

/// Summary of one active/recent project clone reported by `HostFrame::ProjectClones`
/// (`crates/goat2-contracts/src/project_clone.rs` `ProjectCloneSnapshot`).
public struct LiveProjectCloneRecord: Identifiable, Sendable, Equatable {
    public let id: String
    public let phase: String
    public let stage: String?
    public let remoteURL: String?
    public let destinationPath: String?
    public let error: String?

    public var status: String { phase }
    public var repoURL: String? { remoteURL }
    public var targetPath: String? { destinationPath }

    public init(
        id: String,
        phase: String,
        stage: String? = nil,
        remoteURL: String? = nil,
        destinationPath: String? = nil,
        error: String? = nil
    ) {
        self.id = id
        self.phase = phase
        self.stage = stage
        self.remoteURL = remoteURL
        self.destinationPath = destinationPath
        self.error = error
    }
}

/// Event emitted by `subscribe_project_clones` (`HostFrame::ProjectClones`).
public struct LiveProjectClonesSubscriptionEvent: Sendable, Equatable {
    public let environmentID: String
    public let subID: String
    public let clones: [LiveProjectCloneRecord]

    public init(environmentID: String, subID: String, clones: [LiveProjectCloneRecord]) {
        self.environmentID = environmentID
        self.subID = subID
        self.clones = clones
    }
}

/// Closed-schema PAR-11 live subscriptions protocol with automatic `unsubscribe` on stream termination.
public protocol GoatLiveSubscriptionsClientProtocol: Sendable {
    func subscribePullRequest(target: GoatPullRequestTarget) -> AsyncStream<LivePullRequestSubscriptionEvent>
    func subscribePullRequestRefreshes(environmentID: String?) -> AsyncStream<LivePullRequestRefreshEvent>
    func subscribeVcsBranch(
        environmentID: String?,
        cwd: String,
        threadID: String?
    ) -> AsyncStream<LiveVcsBranchSubscriptionEvent>
    func subscribeVcsStatus(
        environmentID: String?,
        cwd: String,
        threadID: String?,
        includePR: Bool?,
        includeBranchChanges: Bool?
    ) -> AsyncStream<LiveVcsStatusSubscriptionEvent>
    func subscribeWorkspace(
        environmentID: String?,
        cwd: String,
        directories: [String],
        threadID: String?
    ) -> AsyncStream<LiveWorkspaceSubscriptionEvent>
    func subscribeUsage(environmentID: String?) -> AsyncStream<LiveUsageSubscriptionEvent>
    func subscribeFleetUsage(environmentID: String?) -> AsyncStream<LiveFleetUsageSubscriptionEvent>
    func subscribeProjectClones(environmentID: String?) -> AsyncStream<LiveProjectClonesSubscriptionEvent>
}

import Foundation

/// Full host project record cached from `HostFrame::Projects` (`subscribe_projects`) for
/// `LiveGoatCoreClient` new-task context and `ProjectsManagerClient`.
struct LiveProjectDetail: Sendable, Equatable {
    let id: String
    let environmentID: String
    let title: String
    let workspaceRoot: String
    let repositoryIdentity: String?
    let isPinned: Bool
    let isArchived: Bool
    let isScratch: Bool
    let isGitRepository: Bool
    let defaultModelID: String?
    let threadEnvMode: ProjectThreadEnvMode
    let submoduleMode: ProjectWorktreeSubmoduleMode
    let hasCustomTitle: Bool
    let repositoryActionsEnabled: Bool?
    /// The host's own words, for the list by project.
    var sectionCard: ProjectSectionCard?

    init(
        id: String,
        environmentID: String,
        title: String,
        workspaceRoot: String,
        repositoryIdentity: String?,
        isPinned: Bool,
        isArchived: Bool,
        isScratch: Bool,
        isGitRepository: Bool,
        defaultModelID: String?,
        threadEnvMode: ProjectThreadEnvMode,
        submoduleMode: ProjectWorktreeSubmoduleMode,
        hasCustomTitle: Bool = false,
        repositoryActionsEnabled: Bool? = nil
    ) {
        self.id = id
        self.environmentID = environmentID
        self.title = title
        self.workspaceRoot = workspaceRoot
        self.repositoryIdentity = repositoryIdentity
        self.isPinned = isPinned
        self.isArchived = isArchived
        self.isScratch = isScratch
        self.isGitRepository = isGitRepository
        self.defaultModelID = defaultModelID
        self.threadEnvMode = threadEnvMode
        self.submoduleMode = submoduleMode
        self.hasCustomTitle = hasCustomTitle
        self.repositoryActionsEnabled = repositoryActionsEnabled
    }
}

/// Remote fleet peer discovered via `HostFrame::Fleet` (`subscribe_fleet`), `HostFrame::FleetSummary`,
/// or `HostFrame::FleetDelta` (`subscribe_fleet_summary`) through a paired host.
struct LiveFleetPeerRecord: Sendable, Equatable {
    let nodeID: String
    let label: String
    let transportEnvironmentID: String
    let isOnline: Bool
    let state: String
    let isEnabled: Bool
    let isHidden: Bool
    let isHub: Bool
    let routeKind: ConnectionRouteKind
    let hostAddress: String
    let activeThreadCount: Int?
    let waitingCount: Int?
    let runningCount: Int?

    init(
        nodeID: String,
        label: String,
        transportEnvironmentID: String,
        isOnline: Bool,
        state: String? = nil,
        isEnabled: Bool = true,
        isHidden: Bool = false,
        isHub: Bool = false,
        routeKind: ConnectionRouteKind = .penRelay,
        hostAddress: String = "",
        activeThreadCount: Int? = nil,
        waitingCount: Int? = nil,
        runningCount: Int? = nil
    ) {
        self.nodeID = nodeID
        self.label = label
        self.transportEnvironmentID = transportEnvironmentID
        self.isOnline = isOnline
        self.state = state ?? (isOnline ? "online" : "offline")
        self.isEnabled = isEnabled
        self.isHidden = isHidden
        self.isHub = isHub
        self.routeKind = routeKind
        self.hostAddress = hostAddress
        self.activeThreadCount = activeThreadCount
        self.waitingCount = waitingCount
        self.runningCount = runningCount
    }

    func withIsHub(_ isHub: Bool) -> LiveFleetPeerRecord {
        LiveFleetPeerRecord(
            nodeID: nodeID,
            label: label,
            transportEnvironmentID: transportEnvironmentID,
            isOnline: isOnline,
            state: state,
            isEnabled: isEnabled,
            isHidden: isHidden,
            isHub: isHub,
            routeKind: routeKind,
            hostAddress: hostAddress,
            activeThreadCount: activeThreadCount,
            waitingCount: waitingCount,
            runningCount: runningCount
        )
    }
}

/// Remote Pool Hub ownership parsed from `HostFrame::HostStatus` (`poolOwner` + `poolMain` + `remoteBotRevision`,
/// `crates/goat2-host-ws/src/ws/phone_roster.rs:116-127`, `host_frame_status.rs:209,715`).
struct LivePoolOwnerRecord: Sendable, Equatable {
    let nodeID: String
    let mainBotID: String?
    let generation: UInt64
    let rosterRevision: UInt64
    let remoteBotRevision: UInt64

    var cacheRevisionKey: String {
        "\(generation):\(rosterRevision):\(remoteBotRevision)"
    }
}

/// Decodes parent-child / launch-group wire fields from a `ThreadCard` JSON payload
/// (`crates/goat2-contracts/src/card.rs`: `parent`, `launchedBy`, `organizedParentThreadId`, `children`).
struct LiveThreadCardFoldMetadata: Sendable, Equatable {
    let parentThreadID: String?
    let launchOrigin: ThreadLaunchOrigin?
    let organizedParent: ThreadOrganizedParentOverride
    let childCounts: ThreadChildCounts

    static func parse(
        from obj: [String: Any],
        catalog: LiveHostCatalogStore
    ) -> LiveThreadCardFoldMetadata {
        parse(from: obj) { catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0 }
    }

    /// `environmentID` gives the name the phone uses for a machine.
    static func parse(from obj: [String: Any], environmentID: (_ nodeID: String) -> String) -> LiveThreadCardFoldMetadata {
        let parentObj = obj["parent"] as? [String: Any]
        let parentThreadID = LiveHostCatalogStore.nonEmpty(parentObj?["threadId"])

        let launchOrigin: ThreadLaunchOrigin?
        if let launchedByObj = obj["launchedBy"] as? [String: Any],
           let threadID = LiveHostCatalogStore.nonEmpty(launchedByObj["threadId"]) {
            let kind = LiveHostCatalogStore.nonEmpty(launchedByObj["kind"]) ?? "launch"
            let rawEnvID = LiveHostCatalogStore.nonEmpty(launchedByObj["environmentId"])
            let resolvedEnvID = rawEnvID.map(environmentID)
            let via = LiveHostCatalogStore.nonEmpty(launchedByObj["via"])
            let workKind = LiveHostCatalogStore.nonEmpty(launchedByObj["workKind"])
            launchOrigin = ThreadLaunchOrigin(
                kind: kind,
                threadID: threadID,
                environmentID: resolvedEnvID,
                via: via,
                workKind: workKind
            )
        } else {
            launchOrigin = nil
        }

        let organizedParent: ThreadOrganizedParentOverride
        if obj.keys.contains("organizedParentThreadId") {
            if let raw = LiveHostCatalogStore.nonEmpty(obj["organizedParentThreadId"]) {
                organizedParent = .parent(raw)
            } else {
                organizedParent = .detached
            }
        } else {
            organizedParent = .unspecified
        }

        let childCounts: ThreadChildCounts
        if let childrenObj = obj["children"] as? [String: Any] {
            childCounts = ThreadChildCounts(
                running: LiveHostCatalogStore.intValue(childrenObj["running"]) ?? 0,
                total: LiveHostCatalogStore.intValue(childrenObj["total"]) ?? 0,
                needsYou: LiveHostCatalogStore.intValue(childrenObj["needsYou"]) ?? 0,
                failed: LiveHostCatalogStore.intValue(childrenObj["failed"]) ?? 0,
                done: LiveHostCatalogStore.intValue(childrenObj["done"]) ?? 0
            )
        } else {
            childCounts = .zero
        }

        return LiveThreadCardFoldMetadata(
            parentThreadID: parentThreadID,
            launchOrigin: launchOrigin,
            organizedParent: organizedParent,
            childCounts: childCounts
        )
    }
}

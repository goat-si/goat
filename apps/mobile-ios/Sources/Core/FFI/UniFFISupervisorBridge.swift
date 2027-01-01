import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// MARK: - R-18A Core Store, Cursor KV & Managed Socket Contracts

public struct NativeCardQueryCursor: Sendable, Equatable {
    public let updatedAtMs: Int64
    public let threadID: String
    public let machineID: String
    public let sortRank: UInt8?

    public init(updatedAtMs: Int64, threadID: String, machineID: String, sortRank: UInt8? = nil) {
        self.updatedAtMs = updatedAtMs
        self.threadID = threadID
        self.machineID = machineID
        self.sortRank = sortRank
    }
}

public struct NativeRootCardsPageQuery: Sendable, Equatable {
    public var environmentID: String?
    public var projectKey: String?
    public var parentThreadID: String?
    public var launcherKey: String?
    public var rootOnly: Bool?
    public var priorityOnly: Bool?
    public var needsYou: Bool?
    public var running: Bool?
    public var archived: Bool?
    public var search: String?
    public var cursor: NativeCardQueryCursor?
    public var limit: UInt32

    public init(
        environmentID: String? = nil,
        projectKey: String? = nil,
        parentThreadID: String? = nil,
        launcherKey: String? = nil,
        rootOnly: Bool? = true,
        priorityOnly: Bool? = nil,
        needsYou: Bool? = nil,
        running: Bool? = nil,
        archived: Bool? = false,
        search: String? = nil,
        cursor: NativeCardQueryCursor? = nil,
        limit: UInt32 = 60
    ) {
        self.environmentID = environmentID
        self.projectKey = projectKey
        self.parentThreadID = parentThreadID
        self.launcherKey = launcherKey
        self.rootOnly = rootOnly
        self.priorityOnly = priorityOnly
        self.needsYou = needsYou
        self.running = running
        self.archived = archived
        self.search = search
        self.cursor = cursor
        self.limit = limit
    }
}

public struct NativeShellCardsPageV3: Sendable, Equatable {
    public let cards: [NativeShellCardRecord]
    public let rawPayloadJSONs: [String]
    public let nextCursor: NativeCardQueryCursor?
    public let hasMore: Bool

    public init(
        cards: [NativeShellCardRecord],
        rawPayloadJSONs: [String] = [],
        nextCursor: NativeCardQueryCursor? = nil,
        hasMore: Bool = false
    ) {
        self.cards = cards
        self.rawPayloadJSONs = rawPayloadJSONs
        self.nextCursor = nextCursor
        self.hasMore = hasMore
    }
}

public struct NativeManagedSocketInfo: Sendable, Equatable {
    public let environmentID: String
    public let socketID: String
    public let generation: UInt64
    public let attachmentEpoch: UInt64
    public let connected: Bool
    public let isRelay: Bool
    public let isDirect: Bool
    public let closeCode: UInt16?
    public let closeReason: String?
    public let clean: Bool?
    public let refusalReason: String?
    public let error: String?
    public let includeSchemaBinary: Bool
}

public protocol NativeCardSyncCursorBridge: AnyObject, Sendable {
    func getCardSyncCursor(environmentID: String) throws -> String?
    func setCardSyncCursor(environmentID: String, cursor: String) throws
    func clearCardSyncCursor(environmentID: String) throws
}

public protocol NativeShellStoreR18ABridge: AnyObject, Sendable {
    func queryRootCardsPageV3(_ query: NativeRootCardsPageQuery) throws -> NativeShellCardsPageV3
    func shellSummaryV3() throws -> NativeShellSummaryRecord
    func hydrateCardIndexes() throws -> UInt64
    func managedSocketInfo(socketID: String) throws -> NativeManagedSocketInfo?
}

// MARK: - R-17D SupervisorHandle Hub Failover & Machine Interest Contracts

public struct NativeHubFailoverConfig: Sendable, Equatable {
    public let graceMs: UInt64
    public let failbackStableMs: UInt64
    public let retryBaseMs: UInt64
    public let retryMaxMs: UInt64
    public let probeBaseMs: UInt64
    public let probeMaxMs: UInt64

    public init(
        graceMs: UInt64 = 10_000,
        failbackStableMs: UInt64 = 15_000,
        retryBaseMs: UInt64 = 10_000,
        retryMaxMs: UInt64 = 300_000,
        probeBaseMs: UInt64 = 60_000,
        probeMaxMs: UInt64 = 600_000
    ) {
        self.graceMs = graceMs
        self.failbackStableMs = failbackStableMs
        self.retryBaseMs = retryBaseMs
        self.retryMaxMs = retryMaxMs
        self.probeBaseMs = probeBaseMs
        self.probeMaxMs = probeMaxMs
    }
}

public struct NativeHubCandidate: Sendable, Equatable {
    public let environmentID: String
    public let desktopClass: Bool
    public let standby: Bool

    public init(environmentID: String, desktopClass: Bool = true, standby: Bool = true) {
        self.environmentID = environmentID
        self.desktopClass = desktopClass
        self.standby = standby
    }
}

public enum NativeHubHealth: String, Sendable, Equatable {
    case healthy, down, paused, idle
}

public enum NativeHubFailoverReason: String, Sendable, Equatable {
    case preferredUnreachable, standbyUnreachable
}

public struct NativeHubFailoverState: Sendable, Equatable {
    public let preferredHubID: String?
    public let activeHubID: String?
    public let failedOver: Bool
    public let failoverReason: NativeHubFailoverReason?
    public let standbyCandidates: [String]
    public let failbackProbeID: String?

    public init(
        preferredHubID: String? = nil,
        activeHubID: String? = nil,
        failedOver: Bool = false,
        failoverReason: NativeHubFailoverReason? = nil,
        standbyCandidates: [String] = [],
        failbackProbeID: String? = nil
    ) {
        self.preferredHubID = preferredHubID
        self.activeHubID = activeHubID
        self.failedOver = failedOver
        self.failoverReason = failoverReason
        self.standbyCandidates = standbyCandidates
        self.failbackProbeID = failbackProbeID
    }
}

public enum NativeMachineInterestLevel: String, Sendable, Equatable, Comparable {
    case summary, visible, focus

    private var rank: Int {
        switch self {
        case .summary: return 0
        case .visible: return 1
        case .focus: return 2
        }
    }

    public static func < (lhs: Self, rhs: Self) -> Bool { lhs.rank < rhs.rank }
}

public enum NativeMobileInterestTab: String, Sendable, Equatable {
    case bots, threads, inbox, library
}

public enum NativeSocketTargetReason: String, Sendable, Equatable {
    case homeHub, failoverStandby, focusedPeer, lingeringPeer, failbackProbe
}

public enum NativeSupervisorLifecyclePhase: String, Sendable, Equatable {
    case active, resigning, background, foregrounding
}

public struct NativeMachineInterestInput: Sendable, Equatable {
    public var tab: NativeMobileInterestTab
    public var settingsOpen: Bool
    public var routeEnvironmentID: String?
    public var explicitPeerID: String?
    public var persistedFocusedEnvironmentID: String?
    public var visibleEnvironmentIDs: [String]
    public var hidden: Bool
    public var explicitPeersOnly: Bool
    public var clearDirectPeer: Bool

    public init(
        tab: NativeMobileInterestTab = .threads,
        settingsOpen: Bool = false,
        routeEnvironmentID: String? = nil,
        explicitPeerID: String? = nil,
        persistedFocusedEnvironmentID: String? = nil,
        visibleEnvironmentIDs: [String] = [],
        hidden: Bool = false,
        explicitPeersOnly: Bool = false,
        clearDirectPeer: Bool = false
    ) {
        self.tab = tab
        self.settingsOpen = settingsOpen
        self.routeEnvironmentID = routeEnvironmentID
        self.explicitPeerID = explicitPeerID
        self.persistedFocusedEnvironmentID = persistedFocusedEnvironmentID
        self.visibleEnvironmentIDs = visibleEnvironmentIDs
        self.hidden = hidden
        self.explicitPeersOnly = explicitPeersOnly
        self.clearDirectPeer = clearDirectPeer
    }
}

public struct NativeSocketTarget: Sendable, Equatable {
    public let environmentID: String
    public let isHome: Bool
    public let reason: NativeSocketTargetReason
    public let releaseDeadlineMs: UInt64?
    public let releaseReasonRaw: String?

    public init(
        environmentID: String,
        isHome: Bool,
        reason: NativeSocketTargetReason,
        releaseDeadlineMs: UInt64? = nil,
        releaseReasonRaw: String? = nil
    ) {
        self.environmentID = environmentID
        self.isHome = isHome
        self.reason = reason
        self.releaseDeadlineMs = releaseDeadlineMs
        self.releaseReasonRaw = releaseReasonRaw
    }
}

public struct NativeFoldedMachineInterest: Sendable, Equatable {
    public let environmentID: String
    public let level: NativeMachineInterestLevel
    public let openMachine: Bool

    public init(environmentID: String, level: NativeMachineInterestLevel, openMachine: Bool) {
        self.environmentID = environmentID
        self.level = level
        self.openMachine = openMachine
    }
}

public struct NativeFoldedMachineInterestPlan: Sendable, Equatable {
    public let maxActiveSockets: UInt32
    public let homeHubID: String?
    public let directPeerID: String?
    public let failbackProbeID: String?
    public let activeTargets: [NativeSocketTarget]
    public let evictEnvironmentIDs: [String]
    public let machineInterests: [NativeFoldedMachineInterest]
    public let directReleaseDeadlineMs: UInt64?
    public let directReleaseReasonRaw: String?
    public let nextDeadlineMs: UInt64?
    public let hubFailover: NativeHubFailoverState

    public init(
        maxActiveSockets: UInt32 = 2,
        homeHubID: String? = nil,
        directPeerID: String? = nil,
        failbackProbeID: String? = nil,
        activeTargets: [NativeSocketTarget] = [],
        evictEnvironmentIDs: [String] = [],
        machineInterests: [NativeFoldedMachineInterest] = [],
        directReleaseDeadlineMs: UInt64? = nil,
        directReleaseReasonRaw: String? = nil,
        nextDeadlineMs: UInt64? = nil,
        hubFailover: NativeHubFailoverState = NativeHubFailoverState()
    ) {
        self.maxActiveSockets = maxActiveSockets
        self.homeHubID = homeHubID
        self.directPeerID = directPeerID
        self.failbackProbeID = failbackProbeID
        self.activeTargets = activeTargets
        self.evictEnvironmentIDs = evictEnvironmentIDs
        self.machineInterests = machineInterests
        self.directReleaseDeadlineMs = directReleaseDeadlineMs
        self.directReleaseReasonRaw = directReleaseReasonRaw
        self.nextDeadlineMs = nextDeadlineMs
        self.hubFailover = hubFailover
    }
}

public struct NativeSupervisorHostSpec: Sendable, Equatable {
    public let environmentID: String
    public let displayName: String
    public let isHub: Bool
    public let enabled: Bool
    public let isDirectLAN: Bool

    public init(environmentID: String, displayName: String, isHub: Bool, enabled: Bool, isDirectLAN: Bool) {
        self.environmentID = environmentID
        self.displayName = displayName
        self.isHub = isHub
        self.enabled = enabled
        self.isDirectLAN = isDirectLAN
    }
}

public protocol NativeNetworkPathBridge: AnyObject, Sendable {
    func syncSupervisorNetworkPathChanged(nowMs: UInt64)
}

/// Complete R-17D `SupervisorHandle` seam implemented by `UniFFINativeClientBridge` when
/// `GoatClientCore` is linked and by test doubles in SwiftPM tests.
public protocol NativeSupervisorBridgeProtocol: NativeNetworkPathBridge {
    func syncSupervisorCatalog(_ hosts: [NativeSupervisorHostSpec]) throws
    func configureHubFailover(_ config: NativeHubFailoverConfig) throws
    func setPreferredHub(_ preferredHubID: String?, nowMs: UInt64) throws -> NativeHubFailoverState
    func setHubFailoverCandidates(preferredHubID: String?, candidates: [NativeHubCandidate], nowMs: UInt64) throws -> NativeHubFailoverState
    func promoteStandbyHub(environmentID: String, nowMs: UInt64) throws -> NativeHubFailoverState
    func reportHubHealth(environmentID: String, health: NativeHubHealth, nowMs: UInt64) throws -> NativeHubFailoverState
    func resetHubFailoverFailures(nowMs: UInt64) throws -> NativeHubFailoverState
    func setHubFailbackProbeAllowed(_ allowed: Bool, nowMs: UInt64) throws -> NativeHubFailoverState
    func hubFailoverState() throws -> NativeHubFailoverState
    func hubFailoverNextDeadlineMs(nowMs: UInt64) throws -> UInt64?
    func hubFailoverWatchedIDs() throws -> [String]
    func foldMachineInterest(_ input: NativeMachineInterestInput, nowMs: UInt64) throws -> NativeFoldedMachineInterestPlan
    func foldInterestLevels(_ levels: [NativeMachineInterestLevel], hidden: Bool) throws -> NativeMachineInterestLevel
    func syncSupervisorLifecyclePhase(_ phase: NativeSupervisorLifecyclePhase, nowMs: UInt64)
    func syncSupervisorBackgroundQuiesce(nowMs: UInt64)
    func syncSupervisorRevokeHost(_ environmentID: String)
    func setSupervisorParallelReplacementEnabled(_ enabled: Bool, nowMs: UInt64)
    func syncSupervisorForegroundWake(nowMs: UInt64)
    func syncSupervisorNetworkPathChange(nowMs: UInt64)
}

public extension NativeSupervisorBridgeProtocol {
    func setSupervisorParallelReplacementEnabled(_ enabled: Bool, nowMs: UInt64) {}
    func syncSupervisorForegroundWake(nowMs: UInt64) {}
    func syncSupervisorNetworkPathChange(nowMs: UInt64) {}
}

// MARK: - UniFFINativeClientBridge R-17D & R-18A Conformances

#if canImport(GoatClientCore)
extension UniFFINativeClientBridge: NativeCardSyncCursorBridge, NativeShellStoreR18ABridge, NativeSupervisorBridgeProtocol {
    public func getCardSyncCursor(environmentID: String) throws -> String? {
        try handle.getCardSyncCursor(environmentId: environmentID)
    }

    public func setCardSyncCursor(environmentID: String, cursor: String) throws {
        try handle.setCardSyncCursor(environmentId: environmentID, cursor: cursor)
    }

    public func clearCardSyncCursor(environmentID: String) throws {
        try handle.clearCardSyncCursor(environmentId: environmentID)
    }

    public func queryRootCardsPageV3(_ query: NativeRootCardsPageQuery) throws -> NativeShellCardsPageV3 {
        var ffi = defaultRootCardsPageQuery()
        ffi.environmentId = query.environmentID
        ffi.projectKey = query.projectKey
        ffi.parentThreadId = query.parentThreadID
        ffi.launcherKey = query.launcherKey
        ffi.rootOnly = query.rootOnly
        ffi.priorityOnly = query.priorityOnly
        ffi.needsYou = query.needsYou
        ffi.running = query.running
        ffi.archived = query.archived
        ffi.search = query.search
        ffi.cursor = query.cursor.map {
            FfiCardQueryCursor(updatedAtMs: $0.updatedAtMs, threadId: $0.threadID, machineId: $0.machineID, sortRank: $0.sortRank)
        }
        ffi.limit = query.limit
        let page = try handle.queryRootCardsPage(query: ffi)
        let rawPayloads = page.cards.compactMap { String(data: $0.payload, encoding: .utf8) }
        return NativeShellCardsPageV3(
            cards: page.cards.map(Self.mapShellCardRecordV3),
            rawPayloadJSONs: rawPayloads,
            nextCursor: page.nextCursor.map {
                NativeCardQueryCursor(updatedAtMs: $0.updatedAtMs, threadID: $0.threadId, machineID: $0.machineId, sortRank: $0.sortRank)
            },
            hasMore: page.hasMore
        )
    }

    public func shellSummaryV3() throws -> NativeShellSummaryRecord {
        Self.mapShellSummaryV3(try handle.shellSummaryCounts())
    }

    public func hydrateCardIndexes() throws -> UInt64 {
        try handle.hydrateCardIndexes()
    }

    public func managedSocketInfo(socketID: String) throws -> NativeManagedSocketInfo? {
        guard let info = try handle.managedSocketInfo(socketId: socketID) else { return nil }
        return NativeManagedSocketInfo(
            environmentID: info.environmentId,
            socketID: info.socketId,
            generation: info.generation,
            attachmentEpoch: info.attachmentEpoch,
            connected: info.connected,
            isRelay: info.path == .relay,
            isDirect: info.path == .direct,
            closeCode: info.closeCode,
            closeReason: info.closeReason,
            clean: info.clean,
            refusalReason: info.refusalReason,
            error: info.error,
            includeSchemaBinary: info.includeSchemaBinary
        )
    }

    public func syncSupervisorCatalog(_ hosts: [NativeSupervisorHostSpec]) throws {
        let ffiHosts = hosts.map { h in
            FfiSupervisorHostInput(
                environmentId: h.environmentID,
                displayName: h.displayName.isEmpty ? h.environmentID : h.displayName,
                role: h.isHub ? .primary : .linked,
                connectionKind: h.isDirectLAN ? .directLan : .pen,
                isHub: h.isHub,
                enabled: h.enabled,
                reachability: .unknown,
                serverVersion: nil,
                drainState: .active,
                routePreference: .auto,
                directAddresses: [],
                lastSeenMs: nil
            )
        }
        _ = try handle.supervisor().applyCatalogSnapshot(hosts: ffiHosts)
    }

    public func configureHubFailover(_ config: NativeHubFailoverConfig) throws {
        try handle.supervisor().configureHubFailover(config: FfiHubFailoverConfig(
            graceMs: config.graceMs,
            failbackStableMs: config.failbackStableMs,
            retryBaseMs: config.retryBaseMs,
            retryMaxMs: config.retryMaxMs,
            probeBaseMs: config.probeBaseMs,
            probeMaxMs: config.probeMaxMs
        ))
    }

    public func setPreferredHub(_ preferredHubID: String?, nowMs: UInt64) throws -> NativeHubFailoverState {
        Self.mapFailoverState(try handle.supervisor().setPreferredHub(preferredHubId: preferredHubID, nowMs: nowMs))
    }

    public func setHubFailoverCandidates(preferredHubID: String?, candidates: [NativeHubCandidate], nowMs: UInt64) throws -> NativeHubFailoverState {
        let ffi = candidates.map { FfiHubCandidate(environmentId: $0.environmentID, desktopClass: $0.desktopClass, standby: $0.standby) }
        return Self.mapFailoverState(try handle.supervisor().setHubFailoverCandidates(preferredHubId: preferredHubID, candidates: ffi, nowMs: nowMs))
    }

    public func promoteStandbyHub(environmentID: String, nowMs: UInt64) throws -> NativeHubFailoverState {
        Self.mapFailoverState(try handle.supervisor().promoteStandbyHub(environmentId: environmentID, nowMs: nowMs))
    }

    public func reportHubHealth(environmentID: String, health: NativeHubHealth, nowMs: UInt64) throws -> NativeHubFailoverState {
        Self.mapFailoverState(try handle.supervisor().reportHubHealth(environmentId: environmentID, health: Self.toFfiHealth(health), nowMs: nowMs))
    }

    public func resetHubFailoverFailures(nowMs: UInt64) throws -> NativeHubFailoverState {
        Self.mapFailoverState(try handle.supervisor().resetHubFailoverFailures(nowMs: nowMs))
    }

    public func setHubFailbackProbeAllowed(_ allowed: Bool, nowMs: UInt64) throws -> NativeHubFailoverState {
        Self.mapFailoverState(try handle.supervisor().setHubFailbackProbeAllowed(allowed: allowed, nowMs: nowMs))
    }

    public func hubFailoverState() throws -> NativeHubFailoverState {
        Self.mapFailoverState(try handle.supervisor().hubFailoverState())
    }

    public func hubFailoverNextDeadlineMs(nowMs: UInt64) throws -> UInt64? {
        try handle.supervisor().hubFailoverNextDeadlineMs(nowMs: nowMs)
    }

    public func hubFailoverWatchedIDs() throws -> [String] {
        try handle.supervisor().hubFailoverWatchedIds()
    }

    public func foldMachineInterest(_ input: NativeMachineInterestInput, nowMs: UInt64) throws -> NativeFoldedMachineInterestPlan {
        let ffiInput = FfiMachineInterestInput(
            tab: Self.toFfiTab(input.tab),
            settingsOpen: input.settingsOpen,
            routeEnvironmentId: input.routeEnvironmentID,
            explicitPeerId: input.explicitPeerID,
            persistedFocusedEnvironmentId: input.persistedFocusedEnvironmentID,
            visibleEnvironmentIds: input.visibleEnvironmentIDs,
            hidden: input.hidden,
            explicitPeersOnly: input.explicitPeersOnly,
            clearDirectPeer: input.clearDirectPeer
        )
        return Self.mapInterestPlan(try handle.supervisor().foldMachineInterest(input: ffiInput, nowMs: nowMs))
    }

    public func foldInterestLevels(_ levels: [NativeMachineInterestLevel], hidden: Bool) throws -> NativeMachineInterestLevel {
        Self.mapInterestLevel(try handle.supervisor().foldInterestLevels(levels: levels.map(Self.toFfiLevel), hidden: hidden))
    }

    public func syncSupervisorLifecyclePhase(_ phase: NativeSupervisorLifecyclePhase, nowMs: UInt64) {
        let ffiPhase: FfiSupervisorLifecyclePhase = switch phase {
        case .active: .active
        case .resigning: .resigning
        case .background: .background
        case .foregrounding: .foregrounding
        }
        do { try handle.supervisor().setLifecyclePhase(phase: ffiPhase, nowMs: nowMs) }
        catch { GoatCoreLog.warning("SupervisorHandle.setLifecyclePhase(\(phase.rawValue)) failed: \(error)") }
    }

    public func syncSupervisorNetworkPathChanged(nowMs: UInt64) {
        do { try handle.supervisor().onNetworkPathChanged(nowMs: nowMs) }
        catch { GoatCoreLog.warning("SupervisorHandle.onNetworkPathChanged failed: \(error)") }
    }

    public func syncSupervisorBackgroundQuiesce(nowMs: UInt64) {
        do { try handle.supervisor().onBackgroundQuiesce(nowMs: nowMs) }
        catch { GoatCoreLog.warning("SupervisorHandle.onBackgroundQuiesce failed: \(error)") }
    }

    public func syncSupervisorRevokeHost(_ environmentID: String) {
        do { try handle.supervisor().revokeHost(environmentId: environmentID) }
        catch { GoatCoreLog.warning("SupervisorHandle.revokeHost(\(environmentID)) failed: \(error)") }
    }

    public func setSupervisorParallelReplacementEnabled(_ enabled: Bool, nowMs: UInt64) {
        do { try handle.supervisor().setParallelReplacementEnabled(enabled: enabled, nowMs: nowMs) }
        catch { GoatCoreLog.warning("SupervisorHandle.setParallelReplacementEnabled(\(enabled)) failed: \(error)") }
    }

    public func syncSupervisorForegroundWake(nowMs: UInt64) {
        do { _ = try handle.supervisor().onForegroundWake(nowMs: nowMs) }
        catch { GoatCoreLog.warning("SupervisorHandle.onForegroundWake failed: \(error)") }
    }

    public func syncSupervisorNetworkPathChange(nowMs: UInt64) {
        do { _ = try handle.supervisor().onNetworkPathChange(nowMs: nowMs) }
        catch { GoatCoreLog.warning("SupervisorHandle.onNetworkPathChange failed: \(error)") }
    }

    private static func toFfiHealth(_ h: NativeHubHealth) -> FfiHubHealth {
        switch h { case .healthy: .healthy; case .down: .down; case .paused: .paused; case .idle: .idle }
    }

    private static func toFfiTab(_ t: NativeMobileInterestTab) -> FfiMobileInterestTab {
        switch t { case .bots: .bots; case .threads: .threads; case .inbox: .inbox; case .library: .library }
    }

    private static func toFfiLevel(_ l: NativeMachineInterestLevel) -> FfiMachineInterestLevel {
        switch l { case .summary: .summary; case .visible: .visible; case .focus: .focus }
    }

    private static func mapInterestLevel(_ l: FfiMachineInterestLevel) -> NativeMachineInterestLevel {
        switch l { case .summary: .summary; case .visible: .visible; case .focus: .focus }
    }

    private static func mapFailoverState(_ s: FfiHubFailoverState) -> NativeHubFailoverState {
        NativeHubFailoverState(
            preferredHubID: s.preferredHubId,
            activeHubID: s.activeHubId,
            failedOver: s.failedOver,
            failoverReason: s.failoverReason.map { $0 == .preferredUnreachable ? .preferredUnreachable : .standbyUnreachable },
            standbyCandidates: s.standbyCandidates,
            failbackProbeID: s.failbackProbeId
        )
    }

    private static func mapInterestPlan(_ p: FfiFoldedMachineInterestPlan) -> NativeFoldedMachineInterestPlan {
        NativeFoldedMachineInterestPlan(
            maxActiveSockets: p.maxActiveSockets,
            homeHubID: p.homeHubId,
            directPeerID: p.directPeerId,
            failbackProbeID: p.failbackProbeId,
            activeTargets: p.activeTargets.map { t in
                let reason: NativeSocketTargetReason = switch t.reason {
                case .homeHub: .homeHub
                case .failoverStandby: .failoverStandby
                case .focusedPeer: .focusedPeer
                case .lingeringPeer: .lingeringPeer
                case .failbackProbe: .failbackProbe
                }
                return NativeSocketTarget(
                    environmentID: t.environmentId,
                    isHome: t.role == .home,
                    reason: reason,
                    releaseDeadlineMs: t.releaseDeadlineMs,
                    releaseReasonRaw: t.releaseReason.map { String(describing: $0) }
                )
            },
            evictEnvironmentIDs: p.evictEnvironmentIds,
            machineInterests: p.machineInterests.map {
                NativeFoldedMachineInterest(environmentID: $0.environmentId, level: mapInterestLevel($0.level), openMachine: $0.openMachine)
            },
            directReleaseDeadlineMs: p.directReleaseDeadlineMs,
            directReleaseReasonRaw: p.directReleaseReason.map { String(describing: $0) },
            nextDeadlineMs: p.nextDeadlineMs,
            hubFailover: mapFailoverState(p.hubFailover)
        )
    }
}
#else
extension UniFFINativeClientBridge: NativeCardSyncCursorBridge, NativeShellStoreR18ABridge, NativeSupervisorBridgeProtocol {
    public func getCardSyncCursor(environmentID: String) throws -> String? { throw GoatCoreError.coreBindingNotAttached(operation: "getCardSyncCursor") }
    public func setCardSyncCursor(environmentID: String, cursor: String) throws { throw GoatCoreError.coreBindingNotAttached(operation: "setCardSyncCursor") }
    public func clearCardSyncCursor(environmentID: String) throws { throw GoatCoreError.coreBindingNotAttached(operation: "clearCardSyncCursor") }
    public func queryRootCardsPageV3(_ query: NativeRootCardsPageQuery) throws -> NativeShellCardsPageV3 { throw GoatCoreError.coreBindingNotAttached(operation: "queryRootCardsPage") }
    public func shellSummaryV3() throws -> NativeShellSummaryRecord { throw GoatCoreError.coreBindingNotAttached(operation: "shellSummaryCounts") }
    public func hydrateCardIndexes() throws -> UInt64 { throw GoatCoreError.coreBindingNotAttached(operation: "hydrateCardIndexes") }
    public func managedSocketInfo(socketID: String) throws -> NativeManagedSocketInfo? { throw GoatCoreError.coreBindingNotAttached(operation: "managedSocketInfo") }
    public func syncSupervisorCatalog(_ hosts: [NativeSupervisorHostSpec]) throws { throw GoatCoreError.coreBindingNotAttached(operation: "applyCatalogSnapshot") }
    public func configureHubFailover(_ config: NativeHubFailoverConfig) throws { throw GoatCoreError.coreBindingNotAttached(operation: "configureHubFailover") }
    public func setPreferredHub(_ preferredHubID: String?, nowMs: UInt64) throws -> NativeHubFailoverState { throw GoatCoreError.coreBindingNotAttached(operation: "setPreferredHub") }
    public func setHubFailoverCandidates(preferredHubID: String?, candidates: [NativeHubCandidate], nowMs: UInt64) throws -> NativeHubFailoverState { throw GoatCoreError.coreBindingNotAttached(operation: "setHubFailoverCandidates") }
    public func promoteStandbyHub(environmentID: String, nowMs: UInt64) throws -> NativeHubFailoverState { throw GoatCoreError.coreBindingNotAttached(operation: "promoteStandbyHub") }
    public func reportHubHealth(environmentID: String, health: NativeHubHealth, nowMs: UInt64) throws -> NativeHubFailoverState { throw GoatCoreError.coreBindingNotAttached(operation: "reportHubHealth") }
    public func resetHubFailoverFailures(nowMs: UInt64) throws -> NativeHubFailoverState { throw GoatCoreError.coreBindingNotAttached(operation: "resetHubFailoverFailures") }
    public func setHubFailbackProbeAllowed(_ allowed: Bool, nowMs: UInt64) throws -> NativeHubFailoverState { throw GoatCoreError.coreBindingNotAttached(operation: "setHubFailbackProbeAllowed") }
    public func hubFailoverState() throws -> NativeHubFailoverState { throw GoatCoreError.coreBindingNotAttached(operation: "hubFailoverState") }
    public func hubFailoverNextDeadlineMs(nowMs: UInt64) throws -> UInt64? { throw GoatCoreError.coreBindingNotAttached(operation: "hubFailoverNextDeadlineMs") }
    public func hubFailoverWatchedIDs() throws -> [String] { throw GoatCoreError.coreBindingNotAttached(operation: "hubFailoverWatchedIds") }
    public func foldMachineInterest(_ input: NativeMachineInterestInput, nowMs: UInt64) throws -> NativeFoldedMachineInterestPlan { throw GoatCoreError.coreBindingNotAttached(operation: "foldMachineInterest") }
    public func foldInterestLevels(_ levels: [NativeMachineInterestLevel], hidden: Bool) throws -> NativeMachineInterestLevel { throw GoatCoreError.coreBindingNotAttached(operation: "foldInterestLevels") }
    public func syncSupervisorLifecyclePhase(_ phase: NativeSupervisorLifecyclePhase, nowMs: UInt64) {}
    public func syncSupervisorNetworkPathChanged(nowMs: UInt64) {}
    public func syncSupervisorBackgroundQuiesce(nowMs: UInt64) {}
    public func syncSupervisorRevokeHost(_ environmentID: String) {}
    public func setSupervisorParallelReplacementEnabled(_ enabled: Bool, nowMs: UInt64) {}
    public func syncSupervisorForegroundWake(nowMs: UInt64) {}
    public func syncSupervisorNetworkPathChange(nowMs: UInt64) {}
}
#endif

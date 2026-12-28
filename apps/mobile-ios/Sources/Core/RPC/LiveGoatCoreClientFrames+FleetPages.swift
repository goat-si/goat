import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Wire capability identifiers and bounds for `#6417` paged project/launch/fleet thread streams.
public enum GoatFleetCardPagesCapability {
    public static let launchPages = "launch_pages/1"
    public static let crossMachineLaunchPages = "launch_pages/2"
    public static let fleetThreadPages = "fleet_thread_pages/1"
    public static let zeroIdleBootstrap = "zero_idle_bootstrap/1"
    public static let defaultListPageLimit = 50
    public static let maxListPageLimit = 100
}

public struct LiveFleetCardPagesCapabilities: Sendable, Equatable {
    public var launchPages: Bool
    public var crossMachineLaunchPages: Bool
    public var fleetThreadPages: Bool

    public init(launchPages: Bool = false, crossMachineLaunchPages: Bool = false, fleetThreadPages: Bool = false) {
        self.launchPages = launchPages
        self.crossMachineLaunchPages = crossMachineLaunchPages
        self.fleetThreadPages = fleetThreadPages
    }
}

public struct LiveProjectCardPage: Sendable, Equatable {
    public let projectID: String?
    public let nodeID: String?
    public let before: String?
    public let totalCount: Int
    public let remaining: Int
    public let parentThreadID: String?
    public let omittedCount: Int

    public init(projectID: String?, nodeID: String?, before: String?, totalCount: Int, remaining: Int, parentThreadID: String? = nil, omittedCount: Int = 0) {
        self.projectID = projectID
        self.nodeID = nodeID
        self.before = before
        self.totalCount = max(0, totalCount)
        self.remaining = max(0, remaining)
        self.parentThreadID = parentThreadID
        self.omittedCount = max(0, omittedCount)
    }

    public var isLaunchPage: Bool { parentThreadID != nil }
    public var isFleetListPage: Bool { projectID == nil && parentThreadID == nil }
    public var isProjectPage: Bool { projectID != nil && parentThreadID == nil }
    public var isPartial: Bool { remaining > 0 || omittedCount > 0 }
    func matchesScope(_ other: LiveProjectCardPage) -> Bool {
        projectID == other.projectID && nodeID == other.nodeID && parentThreadID == other.parentThreadID
    }
}

public struct LiveFleetThreadListQuery: Sendable, Equatable {
    public let nodeID: String?, localOnly: Bool, status: String?, query: String?, sort: String?, limit: Int?, before: String?

    public init(nodeID: String? = nil, localOnly: Bool = false, status: String? = nil, query: String? = nil, sort: String? = nil, limit: Int? = nil, before: String? = nil) {
        self.nodeID = nodeID?.trimmedFleetPageValue
        self.localOnly = localOnly
        self.status = status?.trimmedFleetPageValue
        self.query = query?.trimmedFleetPageValue
        self.sort = sort?.trimmedFleetPageValue
        self.limit = limit.map { min(max($0, 1), GoatFleetCardPagesCapability.maxListPageLimit) }
        self.before = before?.trimmedFleetPageValue
    }

    func encodedProjectPagePayload() -> [String: Any] {
        var payload: [String: Any] = ["kind": "list"]
        if let nodeID { payload["nodeId"] = nodeID }
        if localOnly && nodeID == nil { payload["localOnly"] = true }
        if let status { payload["status"] = status }
        if let query { payload["query"] = query }
        if let sort { payload["sort"] = sort }
        if let limit { payload["limit"] = limit }
        if let before { payload["before"] = before }
        return payload
    }
}

/// Thread-safe store tracking `#6417` `fleet_thread_pages/1` / `launch_pages/1..2` capabilities,
/// one-shot fleet list reads, and `card_page` window coverage per transport environment.
final class LiveFleetCardPagesStore: @unchecked Sendable {
    struct CardPageReceiveOutcome { let changed: Bool, becamePartial: Bool, completedOneShotSubID: String? }
    struct StaleSubIDCheck { let shouldIgnore: Bool, subIDToUnsubscribe: String? }

    private struct EnvironmentState {
        var capabilities = LiveFleetCardPagesCapabilities()
        /// What the host announced, for the core's first cards request. Empty until its hello.
        var announced: Set<String> = []
        var hasNegotiatedHello = false, isReady = false, helloSocketID = ""
        var pages: [LiveProjectCardPage] = []
        var lastSubID: String?
        var activeOneShotReads: [String: LiveFleetThreadListQuery] = [:]
        /// The first cards request of the open socket.
        var sentFirstPage: (socketID: String, pageJSON: String)?, activeLiveCardsSubID: String?
        /// Asks for more than the request that is open, and may still fail to be sent. Until then that one counts.
        var pendingUpgrade: (subID: String, isZeroIdle: Bool, replacedPage: (socketID: String, pageJSON: String)?)?
        var unsubscribedStaleSubIDs: Set<String> = []
    }

    private let lock = NSLock()
    private var statesByEnv: [String: EnvironmentState] = [:]

    func updateCapabilitiesFromPhoneHello(_ capabilities: [String], environmentID: String, socketID: String = "") {
        let caps = Set(capabilities.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) })
        let launch = caps.contains(GoatFleetCardPagesCapability.launchPages)
        lock.withLock {
            var s = statesByEnv[environmentID] ?? EnvironmentState()
            s.hasNegotiatedHello = true
            s.helloSocketID = socketID
            s.announced = caps
            s.capabilities = LiveFleetCardPagesCapabilities(
                launchPages: launch,
                crossMachineLaunchPages: launch && caps.contains(GoatFleetCardPagesCapability.crossMachineLaunchPages),
                fleetThreadPages: caps.contains(GoatFleetCardPagesCapability.fleetThreadPages)
            )
            statesByEnv[environmentID] = s
        }
    }

    @discardableResult
    func updateCapabilitiesFromHostStatus(_ root: [String: Any], environmentID: String) -> Bool {
        let launch = root["launchPages"] as? Bool, cross = root["crossMachineLaunchPages"] as? Bool, fleet = root["fleetThreadPages"] as? Bool
        guard launch != nil || cross != nil || fleet != nil else { return false }
        return lock.withLock {
            var s = statesByEnv[environmentID] ?? EnvironmentState()
            let prev = s.capabilities
            if let launch { s.capabilities.launchPages = launch; if !launch { s.capabilities.crossMachineLaunchPages = false } }
            if let cross { s.capabilities.crossMachineLaunchPages = cross && (launch ?? s.capabilities.launchPages) }
            func announce(_ name: String, _ isOn: Bool) { if isOn { s.announced.insert(name) } else { s.announced.remove(name) } }
            announce(GoatFleetCardPagesCapability.launchPages, s.capabilities.launchPages)
            announce(GoatFleetCardPagesCapability.crossMachineLaunchPages, s.capabilities.crossMachineLaunchPages)
            if let fleet {
                s.capabilities.fleetThreadPages = fleet
                if !fleet { s.pages.removeAll(where: \.isFleetListPage); s.activeOneShotReads.removeAll() }
            }
            statesByEnv[environmentID] = s
            return s.capabilities != prev
        }
    }

    func capabilities(for environmentID: String) -> LiveFleetCardPagesCapabilities { lock.withLock { statesByEnv[environmentID]?.capabilities ?? LiveFleetCardPagesCapabilities() } }
    func hasNegotiatedHello(for environmentID: String) -> Bool { lock.withLock { statesByEnv[environmentID]?.hasNegotiatedHello ?? false } }
    func supportsFleetThreadPages(for environmentID: String) -> Bool { lock.withLock { statesByEnv[environmentID]?.capabilities.fleetThreadPages ?? false } }
    func supportsLaunchPages(for environmentID: String) -> Bool { lock.withLock { statesByEnv[environmentID]?.capabilities.launchPages ?? false } }
    /// The host sends only active cards first, and counts and pages for the rest.
    func supportsZeroIdle(for environmentID: String) -> Bool {
        lock.withLock { statesByEnv[environmentID]?.announced.contains(GoatFleetCardPagesCapability.zeroIdleBootstrap) ?? false }
    }
    /// Whether the host named the capability in its last hello.
    func announces(_ capability: String, environmentID: String) -> Bool {
        lock.withLock { statesByEnv[environmentID]?.announced.contains(capability) ?? false }
    }
    /// False only when the host said on this connection that it does not count groups. Without a hello its last counts stand.
    func mayCountGroups(for environmentID: String) -> Bool { !hasNegotiatedHello(for: environmentID) || supportsZeroIdle(for: environmentID) }

    /// Whether the host said on this socket what it can do.
    func hasHello(from socketID: String, environmentID: String) -> Bool {
        lock.withLock {
            guard let s = statesByEnv[environmentID], s.hasNegotiatedHello else { return false }
            return s.helloSocketID.isEmpty || s.helloSocketID == socketID
        }
    }

    /// For a socket that took the place of another one. True when the last hello came through the old one, and is forgotten.
    func forgetHello(notFrom socketID: String, environmentID: String) -> Bool {
        lock.withLock {
            guard let s = statesByEnv[environmentID], s.hasNegotiatedHello, !s.helloSocketID.isEmpty, s.helloSocketID != socketID else { return false }
            statesByEnv[environmentID] = EnvironmentState()
            return true
        }
    }

    /// `projectPage` of the first cards request, with only the fields the host announced.
    func firstPageJSON(for environmentID: String) -> String {
        initialCardsPageJson(capabilities: lock.withLock { statesByEnv[environmentID]?.announced.sorted() ?? [] })
    }
    func supportsCrossMachineLaunchPages(for environmentID: String) -> Bool {
        lock.withLock { guard let c = statesByEnv[environmentID]?.capabilities else { return false }; return c.launchPages && c.crossMachineLaunchPages }
    }

    /// The page to ask for on this socket, and whether its host then sends only active cards, both from the same hello. The answers to
    /// a first request count from now on, those to an upgrade once it is sent. An upgrade gets nil when the socket asked for the same
    /// page before.
    func claimFirstPage(environmentID: String, socketID: String, upgradeSubID: String?) -> (pageJSON: String, isZeroIdle: Bool)? {
        guard !socketID.isEmpty else { return nil }
        while true {
            let announced = lock.withLock { statesByEnv[environmentID]?.announced ?? [] }
            let page = initialCardsPageJson(capabilities: announced.sorted())
            let isZeroIdle = announced.contains(GoatFleetCardPagesCapability.zeroIdleBootstrap)
            let isClaimed: Bool? = lock.withLock {
                var s = statesByEnv[environmentID] ?? EnvironmentState()
                // A hello came meanwhile and allows another page.
                guard s.announced == announced else { return nil }
                if upgradeSubID != nil, let sent = s.sentFirstPage, sent == (socketID, page) { return false }
                if let upgradeSubID {
                    s.pendingUpgrade = (upgradeSubID, isZeroIdle, s.sentFirstPage)
                } else {
                    // The core names the first request. An ID of an earlier connection would make its answer look replaced.
                    s.activeLiveCardsSubID = nil
                    s.pendingUpgrade = nil
                }
                s.sentFirstPage = (socketID, page)
                statesByEnv[environmentID] = s
                return true
            }
            if let isClaimed { return isClaimed ? (page, isZeroIdle) : nil }
        }
    }

    /// Whether the host sends only active cards for this upgrade. Nil when it is not on its way.
    func pendingUpgradeIsZeroIdle(subID: String, environmentID: String) -> Bool? {
        lock.withLock { statesByEnv[environmentID]?.pendingUpgrade.flatMap { $0.subID == subID ? $0.isZeroIdle : nil } }
    }

    /// From now on only the answers to the upgrade count.
    func noteUpgradeSent(subID: String, environmentID: String) {
        lock.withLock {
            guard statesByEnv[environmentID]?.pendingUpgrade?.subID == subID else { return }
            statesByEnv[environmentID]?.pendingUpgrade = nil
            statesByEnv[environmentID]?.activeLiveCardsSubID = subID
        }
    }

    /// The upgrade was not sent. The request before it was never replaced.
    func dropUpgrade(subID: String, environmentID: String) {
        lock.withLock {
            guard let pending = statesByEnv[environmentID]?.pendingUpgrade, pending.subID == subID else { return }
            statesByEnv[environmentID]?.pendingUpgrade = nil
            statesByEnv[environmentID]?.sentFirstPage = pending.replacedPage
        }
    }

    func checkStaleCardsSubID(frameType: String, root: [String: Any], environmentID: String) -> StaleSubIDCheck? {
        switch frameType {
        case "cards_reset", "card_changed", "cards_changed", "card_removed", "card_page", "cards_caught_up": break
        default: return nil
        }
        guard let subID = (root["subId"] as? String)?.trimmedFleetPageValue else { return nil }
        return lock.withLock {
            guard var s = statesByEnv[environmentID], let active = s.activeLiveCardsSubID,
                  subID != active, s.activeOneShotReads[subID] == nil, !subID.hasPrefix("fleet-list-"),
                  !subID.hasPrefix(LiveMainListReads.subIDPrefix) else { return nil }
            let unsub = s.unsubscribedStaleSubIDs.insert(subID).inserted
            statesByEnv[environmentID] = s
            return StaleSubIDCheck(shouldIgnore: true, subIDToUnsubscribe: unsub ? subID : nil)
        }
    }

    func isPagingReady(for environmentID: String) -> Bool { lock.withLock { statesByEnv[environmentID]?.isReady ?? false } }
    func hasPartialCoverage(for environmentID: String) -> Bool { lock.withLock { statesByEnv[environmentID]?.pages.contains { !$0.isFleetListPage && $0.isPartial } ?? false } }
    func projectPages(for environmentID: String) -> [LiveProjectCardPage] { lock.withLock { (statesByEnv[environmentID]?.pages ?? []).filter(\.isProjectPage) } }
    func launchPages(for environmentID: String) -> [LiveProjectCardPage] { lock.withLock { (statesByEnv[environmentID]?.pages ?? []).filter(\.isLaunchPage) } }
    func allPages(for environmentID: String) -> [LiveProjectCardPage] { lock.withLock { statesByEnv[environmentID]?.pages ?? [] } }
    func activeOneShotReadCount(for environmentID: String) -> Int { lock.withLock { statesByEnv[environmentID]?.activeOneShotReads.count ?? 0 } }

    func fleetListPage(for environmentID: String, nodeID: String? = nil) -> LiveProjectCardPage? {
        let norm = nodeID?.trimmedFleetPageValue
        return lock.withLock { (statesByEnv[environmentID]?.pages ?? []).first { $0.isFleetListPage && $0.nodeID == norm } }
    }

    func registerOneShotRead(environmentID: String, subID: String, query: LiveFleetThreadListQuery) {
        lock.withLock {
            var s = statesByEnv[environmentID] ?? EnvironmentState()
            s.activeOneShotReads[subID] = query; statesByEnv[environmentID] = s
        }
    }

    @discardableResult
    func removeOneShotRead(environmentID: String, subID: String) -> Bool {
        lock.withLock {
            guard var s = statesByEnv[environmentID] else { return false }
            let removed = s.activeOneShotReads.removeValue(forKey: subID) != nil
            statesByEnv[environmentID] = s; return removed
        }
    }

    func receiveCardPageFrame(root: [String: Any], environmentID: String) -> CardPageReceiveOutcome {
        let subID = (root["subId"] as? String)?.trimmedFleetPageValue
        let scopedNodeID = (root["nodeId"] as? String)?.trimmedFleetPageValue
        let rawPages = (root["pages"] as? [[String: Any]]) ?? []
        let decoded = rawPages.compactMap(Self.parseCardPage)
        return lock.withLock {
            var s = statesByEnv[environmentID] ?? EnvironmentState()
            let wasPartial = s.pages.contains { !$0.isFleetListPage && $0.isPartial }
            let prevPages = s.pages, wasReady = s.isReady
            if let subID, let req = s.activeOneShotReads.removeValue(forKey: subID) {
                var merged = s.pages
                for p in decoded where p.isFleetListPage && p.nodeID == req.nodeID {
                    if let i = merged.firstIndex(where: { $0.matchesScope(p) }) { merged[i] = p } else { merged.append(p) }
                }
                s.isReady = true; s.pages = merged; s.lastSubID = subID; statesByEnv[environmentID] = s
                return CardPageReceiveOutcome(changed: !wasReady || prevPages != merged, becamePartial: false, completedOneShotSubID: subID)
            }
            if subID?.hasPrefix("fleet-list-") == true || (!rawPages.isEmpty && decoded.isEmpty) {
                return CardPageReceiveOutcome(changed: false, becamePartial: false, completedOneShotSubID: nil)
            }
            let nextPages: [LiveProjectCardPage] = if let scopedNodeID {
                s.pages.filter { $0.nodeID != scopedNodeID } + decoded
            } else {
                decoded.contains(where: \.isFleetListPage) ? decoded : (decoded + s.pages.filter(\.isFleetListPage))
            }
            s.isReady = true; s.pages = nextPages; s.lastSubID = subID; statesByEnv[environmentID] = s
            let isPartialNow = nextPages.contains { !$0.isFleetListPage && $0.isPartial }
            return CardPageReceiveOutcome(changed: !wasReady || prevPages != nextPages, becamePartial: !wasPartial && isPartialNow, completedOneShotSubID: nil)
        }
    }

    func reset(environmentID: String, nodeID: String?) {
        let norm = nodeID?.trimmedFleetPageValue
        lock.withLock {
            guard var s = statesByEnv[environmentID] else { return }
            if let norm {
                s.pages.removeAll { $0.nodeID == norm }
                s.activeOneShotReads = s.activeOneShotReads.filter { $0.value.nodeID != norm }
            } else {
                s.isReady = false; s.pages.removeAll(); s.lastSubID = nil; s.activeOneShotReads.removeAll()
            }
            statesByEnv[environmentID] = s
        }
    }

    func disconnect(environmentID: String) {
        lock.withLock {
            guard statesByEnv[environmentID] != nil else { return }
            statesByEnv[environmentID] = EnvironmentState()
        }
    }

    func clearEnvironment(_ environmentID: String) { lock.withLock { _ = statesByEnv.removeValue(forKey: environmentID) } }

    private static func parseCardPage(_ obj: [String: Any]) -> LiveProjectCardPage? {
        guard let total = intCount(obj["totalCount"]), let rem = intCount(obj["remaining"]), rem <= total else { return nil }
        let before = (obj["before"] as? String)?.trimmedFleetPageValue
        guard (rem > 0) == (before != nil) else { return nil }
        return LiveProjectCardPage(
            projectID: (obj["projectId"] as? String)?.trimmedFleetPageValue,
            nodeID: (obj["nodeId"] as? String)?.trimmedFleetPageValue,
            before: before, totalCount: total, remaining: rem,
            parentThreadID: (obj["parentThreadId"] as? String)?.trimmedFleetPageValue,
            omittedCount: intCount(obj["omittedCount"]) ?? 0
        )
    }

    private static func intCount(_ raw: Any?) -> Int? {
        guard let raw, type(of: raw) != Bool.self else { return nil }
        if let n = raw as? NSNumber {
            guard CFGetTypeID(n) != CFBooleanGetTypeID() else { return nil }
            let d = n.doubleValue
            return (d.isFinite && d >= 0 && d == floor(d) && d <= Double(Int.max)) ? Int(n.int64Value) : nil
        }
        if let v = raw as? Int, v >= 0 { return v }
        if let v = raw as? UInt64 { return Int(clamping: v) }
        if let v = raw as? Int64, v >= 0 { return Int(clamping: v) }
        return nil
    }
}

public struct LiveWorkspaceRevisionToken: Equatable, Sendable {
    let clientStateGeneration: UInt64, framesDataRevision: UInt64, cardsRevision: UInt64
    let activeMachineID: String?, connectedEnvs: Set<String>, remotePoolBotsRefreshInFlight: Bool
}

extension LiveGoatCoreClientFrames {
    static let upgradeSubIDPrefix = "cards-upgrade-"

    /// The upgrade was sent: the call returned, or its answer is here already. The new answer begins before the ID counts, so no card
    /// of it is missed.
    func beginUpgradeAnswer(subID: String, environmentID: String) {
        guard let isZeroIdle = fleetPages.pendingUpgradeIsZeroIdle(subID: subID, environmentID: environmentID) else { return }
        if isZeroIdle { groupsAndJobs.beginAnswer(environmentID: environmentID, subID: subID) }
        fleetPages.noteUpgradeSent(subID: subID, environmentID: environmentID)
    }
}

extension LiveGoatCoreClient {
    func supportsFleetThreadPages(for environmentID: String) -> Bool { frames.fleetPages.supportsFleetThreadPages(for: environmentID) }

    @discardableResult
    func requestFleetThreadListPage(environmentID: String, query: LiveFleetThreadListQuery) -> String? {
        guard supportsFleetThreadPages(for: environmentID),
              let socketID = lock.withLock({ socketIDByEnv[environmentID] }), !socketID.isEmpty else { return nil }
        if frames.onFleetPageOneShotCompleted == nil {
            frames.onFleetPageOneShotCompleted = { [weak self] e, s, sub in self?.sendFleetPageOneShotUnsubscribe(environmentID: e, socketID: s, subID: sub) }
        }
        let subID = "fleet-list-\(UUID().uuidString.lowercased())"
        let frameJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "subscribe_cards", "subId": subID, "after": NSNull(),
            "includeRemote": (query.nodeID != nil) || !query.localOnly,
            "projectPage": query.encodedProjectPagePayload(),
        ])
        frames.fleetPages.registerOneShotRead(environmentID: environmentID, subID: subID, query: query)
        do { try bridge.sendRawText(socketID: socketID, text: frameJSON); return subID }
        catch {
            frames.fleetPages.removeOneShotRead(environmentID: environmentID, subID: subID)
            GoatCoreLog.warning("requestFleetThreadListPage failed env=\(environmentID): \(error)")
            return nil
        }
    }

    func sendFleetPageOneShotUnsubscribe(environmentID: String, socketID: String, subID: String) {
        let sock = socketID.isEmpty ? (lock.withLock { socketIDByEnv[environmentID] } ?? "") : socketID
        guard !sock.isEmpty, !subID.isEmpty else { return }
        try? bridge.sendRawText(socketID: sock, text: LiveGoatCoreClientProjections.encodeJSON(["type": "unsubscribe", "subId": subID]))
    }

    /// Subscribes to the cards again when the hello of the host allows more than the open subscription asked for. A held cursor
    /// means that nothing is missing, except on a host that sends only active cards: it is always asked without one.
    func upgradeFirstCardsRequestIfNeeded(environmentID: String, socketID: String) {
        let sock = socketID.isEmpty ? (lock.withLock { socketIDByEnv[environmentID] } ?? "") : socketID
        let isZeroIdle = frames.fleetPages.supportsZeroIdle(for: environmentID)
        let subID = LiveGoatCoreClientFrames.upgradeSubIDPrefix + UUID().uuidString.lowercased()
        guard !sock.isEmpty, isZeroIdle || frames.cardCursorStore.cursor(for: environmentID) == nil,
              let claim = frames.fleetPages.claimFirstPage(environmentID: environmentID, socketID: sock, upgradeSubID: subID) else { return }
        if frames.onFleetPageOneShotCompleted == nil {
            frames.onFleetPageOneShotCompleted = { [weak self] e, s, sub in self?.sendFleetPageOneShotUnsubscribe(environmentID: e, socketID: s, subID: sub) }
        }
        let homeID = socketGovernor.currentHomeEnvironmentID ?? lock.withLock { activeMachineID ?? machineOrder.first }
        let frameJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "subscribe_cards", "subId": subID, "after": NSNull(),
            "includeRemote": homeID == nil || homeID == environmentID,
            "projectPage": LiveGoatCoreClientProjections.parseJSONObject(claim.pageJSON) ?? [:],
        ])
        do {
            try bridge.sendRawText(socketID: sock, text: frameJSON)
            frames.beginUpgradeAnswer(subID: subID, environmentID: environmentID)
        } catch {
            frames.fleetPages.dropUpgrade(subID: subID, environmentID: environmentID)
            GoatCoreLog.warning("upgradeFirstCardsRequestIfNeeded failed env=\(environmentID): \(error)")
        }
    }

    func currentWorkspaceRevisionToken() -> LiveWorkspaceRevisionToken {
        let dataRev = frames.workspaceDataRevision, cardsRev = frames.cardsRevisionSnapshot
        return lock.withLock {
            let connected = Set(machineOrder.filter { pairedMachines[$0] != nil && (connectionStatusByEnv[$0] ?? .offline) == .online && socketIDByEnv[$0] != nil })
            return LiveWorkspaceRevisionToken(
                clientStateGeneration: workspaceStateGeneration, framesDataRevision: dataRev, cardsRevision: cardsRev,
                activeMachineID: activeMachineID, connectedEnvs: connected, remotePoolBotsRefreshInFlight: remotePoolBotsRefreshInFlight
            )
        }
    }

    func applyColdStartBotHydrationTuning(hasCachedState: Bool, firstFrameReady: Bool) {
        if hasCachedState || firstFrameReady { lock.withLock { botHydrationGraceNanoseconds = 0 } }
    }
}

private extension String {
    var trimmedFleetPageValue: String? {
        let t = trimmingCharacters(in: .whitespacesAndNewlines)
        return t.isEmpty ? nil : t
    }
}

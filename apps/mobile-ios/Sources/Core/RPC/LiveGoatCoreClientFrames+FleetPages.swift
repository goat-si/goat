import Foundation

/// Wire capability identifiers and bounds for `#6417` paged project/launch/fleet thread streams
/// (`crates/goat2-contracts/src/subscribe/project_cards.rs`, `packages/goat2-client/src/projectPages.ts`).
public enum GoatFleetCardPagesCapability {
    public static let launchPages = "launch_pages/1"
    public static let crossMachineLaunchPages = "launch_pages/2"
    public static let fleetThreadPages = "fleet_thread_pages/1"
    public static let defaultListPageLimit = 50
    public static let maxListPageLimit = 100
}

/// Negotiated per-host paging capability flags from `phone_hello.hello.capabilities` and `host_status`.
public struct LiveFleetCardPagesCapabilities: Sendable, Equatable {
    public var launchPages: Bool = false
    public var crossMachineLaunchPages: Bool = false
    public var fleetThreadPages: Bool = false

    public init(
        launchPages: Bool = false,
        crossMachineLaunchPages: Bool = false,
        fleetThreadPages: Bool = false
    ) {
        self.launchPages = launchPages
        self.crossMachineLaunchPages = crossMachineLaunchPages
        self.fleetThreadPages = fleetThreadPages
    }
}

/// Decoded `ProjectCardPage` entry from an inbound `HostFrame::CardPage` (`type == "card_page"`).
public struct LiveProjectCardPage: Sendable, Equatable {
    public let projectID: String?
    public let nodeID: String?
    public let before: String?
    public let totalCount: Int
    public let remaining: Int
    public let parentThreadID: String?
    public let omittedCount: Int

    public init(
        projectID: String?,
        nodeID: String?,
        before: String?,
        totalCount: Int,
        remaining: Int,
        parentThreadID: String? = nil,
        omittedCount: Int = 0
    ) {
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

/// Cursor-paged `ProjectCardRequest::List` query matching RN `FleetThreadListQuery` (`#6417`).
public struct LiveFleetThreadListQuery: Sendable, Equatable {
    public let nodeID: String?
    public let localOnly: Bool
    public let status: String?
    public let query: String?
    public let sort: String?
    public let limit: Int?
    public let before: String?

    public init(
        nodeID: String? = nil,
        localOnly: Bool = false,
        status: String? = nil,
        query: String? = nil,
        sort: String? = nil,
        limit: Int? = nil,
        before: String? = nil
    ) {
        self.nodeID = nodeID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue
        self.localOnly = localOnly
        self.status = status?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue
        self.query = query?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue
        self.sort = sort?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue
        if let limit {
            self.limit = min(max(limit, 1), GoatFleetCardPagesCapability.maxListPageLimit)
        } else {
            self.limit = nil
        }
        self.before = before?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue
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
/// one-shot fleet list reads, and `card_page` window coverage per transport environment (RN `ProjectCardPager` parity).
final class LiveFleetCardPagesStore: @unchecked Sendable {
    struct CardPageReceiveOutcome {
        let changed: Bool
        let becamePartial: Bool
        let completedOneShotSubID: String?
    }

    struct StaleSubIDCheck {
        let shouldIgnore: Bool
        let subIDToUnsubscribe: String?
    }

    private struct EnvironmentState {
        var capabilities = LiveFleetCardPagesCapabilities()
        var hasNegotiatedHello = false
        var isReady = false
        var pages: [LiveProjectCardPage] = []
        var lastSubID: String?
        var activeOneShotReads: [String: LiveFleetThreadListQuery] = [:]
        var crossMachineUpgradeSocketID: String?
        var activeLiveCardsSubID: String?
        var unsubscribedStaleSubIDs: Set<String> = []
    }

    private let lock = NSLock()
    private var statesByEnv: [String: EnvironmentState] = [:]

    func updateCapabilitiesFromPhoneHello(_ capabilities: [String], environmentID: String) {
        let capSet = Set(capabilities.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) })
        let launch = capSet.contains(GoatFleetCardPagesCapability.launchPages)
        let crossMachineLaunch = launch && capSet.contains(GoatFleetCardPagesCapability.crossMachineLaunchPages)
        let fleetPages = capSet.contains(GoatFleetCardPagesCapability.fleetThreadPages)
        lock.withLock {
            var state = statesByEnv[environmentID] ?? EnvironmentState()
            state.hasNegotiatedHello = true
            state.capabilities = LiveFleetCardPagesCapabilities(
                launchPages: launch,
                crossMachineLaunchPages: crossMachineLaunch,
                fleetThreadPages: fleetPages
            )
            statesByEnv[environmentID] = state
        }
    }

    @discardableResult
    func updateCapabilitiesFromHostStatus(_ root: [String: Any], environmentID: String) -> Bool {
        let launch = root["launchPages"] as? Bool
        let crossMachine = root["crossMachineLaunchPages"] as? Bool
        let fleet = root["fleetThreadPages"] as? Bool
        guard launch != nil || crossMachine != nil || fleet != nil else { return false }
        return lock.withLock {
            var state = statesByEnv[environmentID] ?? EnvironmentState()
            let previous = state.capabilities
            if let launch {
                state.capabilities.launchPages = launch
                if !launch { state.capabilities.crossMachineLaunchPages = false }
            }
            if let crossMachine {
                state.capabilities.crossMachineLaunchPages = crossMachine && (launch ?? state.capabilities.launchPages)
            }
            if let fleet {
                state.capabilities.fleetThreadPages = fleet
                if !fleet {
                    state.pages.removeAll(where: \.isFleetListPage)
                    state.activeOneShotReads.removeAll()
                }
            }
            statesByEnv[environmentID] = state
            return state.capabilities != previous
        }
    }

    func capabilities(for environmentID: String) -> LiveFleetCardPagesCapabilities {
        lock.withLock { statesByEnv[environmentID]?.capabilities ?? LiveFleetCardPagesCapabilities() }
    }

    func hasNegotiatedHello(for environmentID: String) -> Bool {
        lock.withLock { statesByEnv[environmentID]?.hasNegotiatedHello ?? false }
    }

    func supportsFleetThreadPages(for environmentID: String) -> Bool {
        lock.withLock { statesByEnv[environmentID]?.capabilities.fleetThreadPages ?? false }
    }

    func supportsLaunchPages(for environmentID: String) -> Bool {
        lock.withLock { statesByEnv[environmentID]?.capabilities.launchPages ?? false }
    }

    func supportsCrossMachineLaunchPages(for environmentID: String) -> Bool {
        lock.withLock {
            guard let caps = statesByEnv[environmentID]?.capabilities else { return false }
            return caps.launchPages && caps.crossMachineLaunchPages
        }
    }

    /// Marks that `crossMachineLaunchChildren: true` was already dispatched for `(environmentID, socketID)`
    /// so `phone_hello` after `socketStateChanged("connected")` upgrades once per socket without looping.
    func markCrossMachineLaunchSubscribed(environmentID: String, socketID: String) -> Bool {
        guard !socketID.isEmpty else { return false }
        return lock.withLock {
            var state = statesByEnv[environmentID] ?? EnvironmentState()
            guard state.crossMachineUpgradeSocketID != socketID else { return false }
            state.crossMachineUpgradeSocketID = socketID
            statesByEnv[environmentID] = state
            return true
        }
    }

    func setActiveLiveCardsSubID(_ subID: String?, for environmentID: String) {
        lock.withLock {
            var state = statesByEnv[environmentID] ?? EnvironmentState()
            state.activeLiveCardsSubID = subID
            if subID == nil { state.crossMachineUpgradeSocketID = nil }
            statesByEnv[environmentID] = state
        }
    }

    /// When a live `subscribe_cards` stream was upgraded via raw `sendRawText` to `activeLiveCardsSubID`,
    /// ignores any stale `card_*` frames from the superseded earlier `subId` and returns that `subId` once
    /// so the client lazily unsubscribes it on the host (zero 2x card stream, zero duplicate reconnect replay).
    func checkStaleCardsSubID(frameType: String, root: [String: Any], environmentID: String) -> StaleSubIDCheck? {
        switch frameType {
        case "cards_reset", "card_changed", "cards_changed", "card_removed", "card_page", "cards_caught_up":
            break
        default:
            return nil
        }
        guard let subID = (root["subId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue else {
            return nil
        }
        return lock.withLock {
            guard var state = statesByEnv[environmentID],
                  let activeSubID = state.activeLiveCardsSubID else {
                return nil
            }
            if subID == activeSubID || state.activeOneShotReads[subID] != nil || subID.hasPrefix("fleet-list-") {
                return nil
            }
            let shouldUnsubscribe = state.unsubscribedStaleSubIDs.insert(subID).inserted
            statesByEnv[environmentID] = state
            return StaleSubIDCheck(
                shouldIgnore: true,
                subIDToUnsubscribe: shouldUnsubscribe ? subID : nil
            )
        }
    }

    func isPagingReady(for environmentID: String) -> Bool {
        lock.withLock { statesByEnv[environmentID]?.isReady ?? false }
    }

    /// True only when live subscription pages (`project` / `launch`, excluding one-shot `fleetListPage`)
    /// have partial coverage (`remaining > 0 || omittedCount > 0`).
    func hasPartialCoverage(for environmentID: String) -> Bool {
        lock.withLock {
            statesByEnv[environmentID]?.pages.contains(where: { !$0.isFleetListPage && $0.isPartial }) ?? false
        }
    }

    func projectPages(for environmentID: String) -> [LiveProjectCardPage] {
        lock.withLock { (statesByEnv[environmentID]?.pages ?? []).filter(\.isProjectPage) }
    }

    func launchPages(for environmentID: String) -> [LiveProjectCardPage] {
        lock.withLock { (statesByEnv[environmentID]?.pages ?? []).filter(\.isLaunchPage) }
    }

    func fleetListPage(for environmentID: String, nodeID: String? = nil) -> LiveProjectCardPage? {
        let normalizedNode = nodeID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue
        return lock.withLock {
            (statesByEnv[environmentID]?.pages ?? []).first {
                $0.isFleetListPage && $0.nodeID == normalizedNode
            }
        }
    }

    func allPages(for environmentID: String) -> [LiveProjectCardPage] {
        lock.withLock { statesByEnv[environmentID]?.pages ?? [] }
    }

    func activeOneShotReadCount(for environmentID: String) -> Int {
        lock.withLock { statesByEnv[environmentID]?.activeOneShotReads.count ?? 0 }
    }

    func registerOneShotRead(environmentID: String, subID: String, query: LiveFleetThreadListQuery) {
        lock.withLock {
            var state = statesByEnv[environmentID] ?? EnvironmentState()
            state.activeOneShotReads[subID] = query
            statesByEnv[environmentID] = state
        }
    }

    @discardableResult
    func removeOneShotRead(environmentID: String, subID: String) -> Bool {
        lock.withLock {
            guard var state = statesByEnv[environmentID] else { return false }
            let removed = state.activeOneShotReads.removeValue(forKey: subID) != nil
            statesByEnv[environmentID] = state
            return removed
        }
    }

    /// Parses and projects an inbound `HostFrame::CardPage` (`type == "card_page"`).
    /// - One-shot `ProjectCardRequest::List` answers (registered `subId` or `"fleet-list-"` prefix):
    ///   NEVER wipe existing live project/launch pages (even when `pages` is empty `[]`). Registered
    ///   one-shot reads merge their validated fleet list page and return `completedOneShotSubID` so
    ///   the caller unsubscribes the one-shot `subId` cleanly; unknown/stale `"fleet-list-"` replies
    ///   are ignored cleanly.
    /// - Scoped remote replies (`frame.nodeId != nil`): replace only pages matching `frame.nodeId`.
    /// - Full live subscription replies (`frame.nodeId == nil`): replace live pages for the environment.
    func receiveCardPageFrame(
        root: [String: Any],
        environmentID: String
    ) -> CardPageReceiveOutcome {
        let subID = (root["subId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue
        let scopedNodeID = (root["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue
        let rawPages = (root["pages"] as? [[String: Any]]) ?? []
        let decoded = rawPages.compactMap(Self.parseCardPage)

        return lock.withLock {
            var state = statesByEnv[environmentID] ?? EnvironmentState()
            let wasPartial = state.pages.contains(where: { !$0.isFleetListPage && $0.isPartial })
            let previousPages = state.pages
            let wasReady = state.isReady

            if let subID, let registeredQuery = state.activeOneShotReads.removeValue(forKey: subID) {
                var merged = state.pages
                let validListPages = decoded.filter { page in
                    page.isFleetListPage && page.nodeID == registeredQuery.nodeID
                }
                for incoming in validListPages {
                    if let idx = merged.firstIndex(where: { $0.matchesScope(incoming) }) {
                        merged[idx] = incoming
                    } else {
                        merged.append(incoming)
                    }
                }
                state.isReady = true
                state.pages = merged
                state.lastSubID = subID
                statesByEnv[environmentID] = state
                // One-shot fleet list reads are independent of the live CardCursor (`project_cards.rs:1`).
                return CardPageReceiveOutcome(
                    changed: (!wasReady || previousPages != merged),
                    becamePartial: false,
                    completedOneShotSubID: subID
                )
            }

            if let subID, subID.hasPrefix("fleet-list-") {
                // Stale or already-cancelled one-shot fleet-list answer: never wipe live project/launch pages.
                return CardPageReceiveOutcome(changed: false, becamePartial: false, completedOneShotSubID: nil)
            }

            // Never let a malformed frame whose entries all failed validation wipe existing live pages.
            if !rawPages.isEmpty && decoded.isEmpty {
                return CardPageReceiveOutcome(changed: false, becamePartial: false, completedOneShotSubID: nil)
            }

            let nextPages: [LiveProjectCardPage]
            if let scopedNodeID {
                let kept = state.pages.filter { $0.nodeID != scopedNodeID }
                nextPages = kept + decoded
            } else {
                let preservedFleetLists = state.pages.filter(\.isFleetListPage)
                let incomingHasFleetLists = decoded.contains(where: \.isFleetListPage)
                nextPages = incomingHasFleetLists ? decoded : (decoded + preservedFleetLists)
            }

            state.isReady = true
            state.pages = nextPages
            state.lastSubID = subID
            statesByEnv[environmentID] = state

            let isPartialNow = nextPages.contains(where: { !$0.isFleetListPage && $0.isPartial })
            let changed = (!wasReady || previousPages != nextPages)
            return CardPageReceiveOutcome(
                changed: changed,
                becamePartial: !wasPartial && isPartialNow,
                completedOneShotSubID: nil
            )
        }
    }

    func reset(environmentID: String, nodeID: String?) {
        let normalizedNode = nodeID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue
        lock.withLock {
            guard var state = statesByEnv[environmentID] else { return }
            if let normalizedNode {
                state.pages.removeAll { $0.nodeID == normalizedNode }
                state.activeOneShotReads = state.activeOneShotReads.filter { $0.value.nodeID != normalizedNode }
            } else {
                state.isReady = false
                state.pages.removeAll()
                state.lastSubID = nil
                state.activeOneShotReads.removeAll()
            }
            statesByEnv[environmentID] = state
        }
    }

    func disconnect(environmentID: String) {
        lock.withLock {
            guard var state = statesByEnv[environmentID] else { return }
            state.isReady = false
            state.hasNegotiatedHello = false
            state.capabilities = LiveFleetCardPagesCapabilities()
            state.pages.removeAll()
            state.lastSubID = nil
            state.activeOneShotReads.removeAll()
            state.crossMachineUpgradeSocketID = nil
            state.activeLiveCardsSubID = nil
            state.unsubscribedStaleSubIDs.removeAll()
            statesByEnv[environmentID] = state
        }
    }

    func clearEnvironment(_ environmentID: String) {
        lock.withLock {
            _ = statesByEnv.removeValue(forKey: environmentID)
        }
    }

    private static func parseCardPage(_ obj: [String: Any]) -> LiveProjectCardPage? {
        guard let totalCount = intCount(obj["totalCount"]),
              let remaining = intCount(obj["remaining"]),
              remaining <= totalCount else {
            return nil
        }
        let projectID = (obj["projectId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue
        let nodeID = (obj["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue
        let before = (obj["before"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue
        let parentThreadID = (obj["parentThreadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFleetPageValue
        let omittedCount = intCount(obj["omittedCount"]) ?? 0
        // Contract invariant (`project_cards.rs`, `projectPages.ts:346-348`): a non-terminal page
        // (`remaining > 0`) MUST carry a cursor, and a terminal page (`remaining == 0`) MUST NOT carry one.
        if remaining > 0 && before == nil { return nil }
        if remaining == 0 && before != nil { return nil }
        return LiveProjectCardPage(
            projectID: projectID,
            nodeID: nodeID,
            before: before,
            totalCount: totalCount,
            remaining: remaining,
            parentThreadID: parentThreadID,
            omittedCount: omittedCount
        )
    }

    private static func intCount(_ raw: Any?) -> Int? {
        guard let raw else { return nil }
        // Note: on Darwin, `(NSNumber(0) as Any) is Bool` evaluates to `true`, so check exact
        // `type(of: raw) == Bool.self` and `CFBooleanGetTypeID()` instead of `raw is Bool`.
        if type(of: raw) == Bool.self { return nil }
        if let number = raw as? NSNumber {
            if CFGetTypeID(number) == CFBooleanGetTypeID() { return nil }
            let doubleVal = number.doubleValue
            guard doubleVal.isFinite, doubleVal >= 0, doubleVal == floor(doubleVal), doubleVal <= Double(Int.max) else {
                return nil
            }
            return Int(number.int64Value)
        }
        if let value = raw as? Int, value >= 0 { return value }
        if let value = raw as? UInt64 { return Int(clamping: value) }
        if let value = raw as? Int64, value >= 0 { return Int(clamping: value) }
        return nil
    }
}

/// Lightweight O(1) revision token for `LiveGoatCoreClient` workspace snapshots (`B18-PERF-05`).
public struct LiveWorkspaceRevisionToken: Equatable, Sendable {
    let clientStateGeneration: UInt64
    let framesDataRevision: UInt64
    let cardsRevision: UInt64
    let activeMachineID: String?
    let connectedEnvs: Set<String>
    let remotePoolBotsRefreshInFlight: Bool
}

extension LiveGoatCoreClient {
    /// Returns true when the target host advertised `fleet_thread_pages/1` in `phone_hello` or `host_status`.
    func supportsFleetThreadPages(for environmentID: String) -> Bool {
        frames.fleetPages.supportsFleetThreadPages(for: environmentID)
    }

    /// Dispatches a one-shot cursor-paged `ProjectCardRequest::List` (`#6417`) directly as a raw
    /// `ClientFrame::SubscribeCards` frame via `bridge.sendRawText` (matching RN `projectReads.ts:24-40`),
    /// avoiding `bridge.subscribeTopic`'s reserved-`subId` rejection and permanent replay table bloat.
    /// Declines cleanly (returns `nil`, sends zero wire frames) when the host did not advertise
    /// `fleet_thread_pages/1` or has no active socket.
    @discardableResult
    func requestFleetThreadListPage(
        environmentID: String,
        query: LiveFleetThreadListQuery
    ) -> String? {
        guard supportsFleetThreadPages(for: environmentID),
              let socketID = lock.withLock({ socketIDByEnv[environmentID] }),
              !socketID.isEmpty else {
            return nil
        }
        if frames.onFleetPageOneShotCompleted == nil {
            frames.onFleetPageOneShotCompleted = { [weak self] envID, sockID, subID in
                self?.sendFleetPageOneShotUnsubscribe(environmentID: envID, socketID: sockID, subID: subID)
            }
        }
        let subID = "fleet-list-\(UUID().uuidString.lowercased())"
        let includeRemote = (query.nodeID != nil) || !query.localOnly
        let frame: [String: Any] = [
            "type": "subscribe_cards",
            "subId": subID,
            "after": NSNull(),
            "includeRemote": includeRemote,
            "projectPage": query.encodedProjectPagePayload(),
        ]
        let frameJSON = LiveGoatCoreClientProjections.encodeJSON(frame)
        frames.fleetPages.registerOneShotRead(environmentID: environmentID, subID: subID, query: query)
        do {
            try bridge.sendRawText(socketID: socketID, text: frameJSON)
            return subID
        } catch {
            frames.fleetPages.removeOneShotRead(environmentID: environmentID, subID: subID)
            GoatCoreLog.warning("requestFleetThreadListPage failed env=\(environmentID): \(error)")
            return nil
        }
    }

    /// Sends `{"type":"unsubscribe","subId":subID}` after a one-shot fleet page read finishes or errors.
    func sendFleetPageOneShotUnsubscribe(environmentID: String, socketID: String, subID: String) {
        let resolvedSocket = socketID.isEmpty ? (lock.withLock { socketIDByEnv[environmentID] } ?? "") : socketID
        guard !resolvedSocket.isEmpty, !subID.isEmpty else { return }
        let frameJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "unsubscribe",
            "subId": subID,
        ])
        try? bridge.sendRawText(socketID: resolvedSocket, text: frameJSON)
    }

    /// When `socketStateChanged("connected")` promoted a socket before `phone_hello` arrived and
    /// `phone_hello` subsequently advertises `launch_pages/2` (`crossMachineLaunchPages`), upgrades
    /// the initial uncursored `subscribe_cards` stream once per socket via raw `sendRawText` (avoiding
    /// a duplicate Rust `desired_subscriptions` entry) and tracks `activeLiveCardsSubID` so stale frames
    /// from the superseded earlier `subId` are ignored and lazily unsubscribed.
    func upgradeCrossMachineLaunchCardsIfNeeded(environmentID: String, socketID: String) {
        let resolvedSocket = socketID.isEmpty ? (lock.withLock { socketIDByEnv[environmentID] } ?? "") : socketID
        guard !resolvedSocket.isEmpty,
              frames.fleetPages.supportsCrossMachineLaunchPages(for: environmentID),
              frames.cardCursorStore.cursor(for: environmentID) == nil,
              frames.fleetPages.markCrossMachineLaunchSubscribed(environmentID: environmentID, socketID: resolvedSocket) else {
            return
        }
        if frames.onFleetPageOneShotCompleted == nil {
            frames.onFleetPageOneShotCompleted = { [weak self] envID, sockID, subID in
                self?.sendFleetPageOneShotUnsubscribe(environmentID: envID, socketID: sockID, subID: subID)
            }
        }
        let homeEnvID = socketGovernor.currentHomeEnvironmentID
            ?? lock.withLock { activeMachineID ?? machineOrder.first }
        let includeRemote = (homeEnvID == nil || homeEnvID == environmentID)
        let subID = "cards-xlaunch-\(UUID().uuidString.lowercased())"
        let frameJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "subscribe_cards",
            "subId": subID,
            "after": NSNull(),
            "includeRemote": includeRemote,
            "projectPage": [
                "kind": "initial",
                "sort": "settled",
                "launchChildren": true,
                "crossMachineLaunchChildren": true,
            ],
        ])
        frames.fleetPages.setActiveLiveCardsSubID(subID, for: environmentID)
        do {
            try bridge.sendRawText(socketID: resolvedSocket, text: frameJSON)
        } catch {
            frames.fleetPages.setActiveLiveCardsSubID(nil, for: environmentID)
            GoatCoreLog.warning("upgradeCrossMachineLaunchCardsIfNeeded failed env=\(environmentID): \(error)")
        }
    }

    /// O(1) lock-guarded revision token mirroring `WorkspaceSnapshotCacheKey` so `WorkspaceViewModel`
    /// can skip redundant 10,000-thread diffs on steady-state 250ms ticks (`B18-PERF-05`).
    func currentWorkspaceRevisionToken() -> LiveWorkspaceRevisionToken {
        let framesDataRev = frames.workspaceDataRevision
        let cardsRev = frames.cardsRevisionSnapshot
        return lock.withLock {
            var connected = Set<String>()
            for envID in machineOrder {
                guard pairedMachines[envID] != nil else { continue }
                if (connectionStatusByEnv[envID] ?? .offline) == .online && socketIDByEnv[envID] != nil {
                    connected.insert(envID)
                }
            }
            return LiveWorkspaceRevisionToken(
                clientStateGeneration: workspaceStateGeneration,
                framesDataRevision: framesDataRev,
                cardsRevision: cardsRev,
                activeMachineID: activeMachineID,
                connectedEnvs: connected,
                remotePoolBotsRefreshInFlight: remotePoolBotsRefreshInFlight
            )
        }
    }

    /// Eliminates the 250ms `botHydrationGraceNanoseconds` cold-start stall as soon as cached
    /// hot-shell state or the fast first frame is ready (`B18-PERF-08`). Remote Pool Hub bots still
    /// hydrate asynchronously in the background and push `.goatLiveWorkspaceDidChange` on completion.
    func applyColdStartBotHydrationTuning(hasCachedState: Bool, firstFrameReady: Bool) {
        guard hasCachedState || firstFrameReady else { return }
        lock.withLock {
            botHydrationGraceNanoseconds = 0
        }
    }
}

private extension String {
    var nonEmptyFleetPageValue: String? {
        isEmpty ? nil : self
    }
}

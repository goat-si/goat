import Foundation

/// 1-hop mobile socket slot governor enforcing RN's `MAX_ACTIVE_MOBILE_SOCKETS = 2` topology
/// (`apps/mobile/src/connection/mobile-socket-governor.ts` & `crates/goat2-client-core/src/supervisor/governor_slots.rs`):
/// - Socket #1: Persistent **Home Hub** carrying `includeRemote: true` for all 20–100 fleet machines.
/// - Socket #2: At most 1 ephemeral **Direct** peer opened on explicit user/focus demand; switching
///   to another direct peer evicts the prior direct peer BEFORE dialing so active sockets NEVER exceed 2.
/// - Direct idle release: 60s relay / 300s LAN, 15s switch grace when focus leaves, 30s in background.
final class LiveMobileSocketGovernor: @unchecked Sendable {
    static let maxActiveMobileSockets = 2
    static let directRelayIdleCloseMs: UInt64 = 60_000
    static let directLanIdleCloseMs: UInt64 = 300_000
    static let directSwitchGraceMs: UInt64 = 15_000
    static let directBackgroundCloseMs: UInt64 = 30_000

    enum Role: String, Sendable, Equatable {
        case home
        case direct
    }

    enum RouteKind: String, Sendable, Equatable {
        case lan
        case relay

        static func from(_ route: ConnectionRouteKind) -> RouteKind {
            switch route {
            case .directLAN, .tailscaleDirect: return .lan
            default: return .relay
            }
        }
    }

    enum Demand: Sendable, Equatable {
        /// Auto-connect or reconnect: allowed for Home Hub (or an already-held Direct slot), denied for idle peers #3..#100.
        case homeOrExisting
        /// Explicit user selection / direct focus / manual reconnect: claims Home if home, else claims Direct (evicting prior Direct).
        case explicitDirect
    }

    enum EvictionReason: String, Sendable, Equatable {
        case replaced = "governor-replaced"
        case idle = "governor-idle"
        case switchGrace = "governor-switch-grace"
        case background = "governor-background"
        case hostRemoved = "governor-host-removed"
        case hostDisabled = "governor-host-disabled"
    }

    struct Slot: Sendable, Equatable {
        let role: Role
        let environmentID: String
        let socketID: String
        var routeKind: RouteKind
        var connected: Bool
    }

    struct EvictedSocket: Sendable, Equatable {
        let role: Role
        let environmentID: String
        let socketID: String
        let reason: EvictionReason
    }

    enum DialDecision: Sendable, Equatable {
        case allow(role: Role, evicted: [EvictedSocket])
        case denyOverCap
        case denyDisabled
    }

    private struct DirectTimerState {
        let socketID: String
        let reason: EvictionReason
        var deadlineMs: UInt64
        let windowMs: UInt64
    }

    private let lock = NSLock()
    private let timerQueue: DispatchQueue
    private let nowMsProvider: @Sendable () -> UInt64
    let relayIdleCloseMs: UInt64
    let lanIdleCloseMs: UInt64
    let switchGraceMs: UInt64
    let backgroundCloseMs: UInt64

    private var homeEnvironmentID: String?
    private var focusedEnvironmentID: String?
    private var disabledEnvironmentIDs: Set<String> = []
    private var isBackgrounded = false
    private var homeSlot: Slot?
    private var directSlot: Slot?
    private var directTimerState: DirectTimerState?
    private var directTimerWorkItem: DispatchWorkItem?
    private var directTimerGeneration: UInt64 = 0
    private var directLastActivityAtMs: UInt64 = 0
    private var onTimerEviction: (@Sendable (EvictedSocket) -> Void)?

    init(
        timerQueue: DispatchQueue = DispatchQueue(label: "si.goat.native.live-client.socket-governor", qos: .utility),
        nowMs: @escaping @Sendable () -> UInt64 = { UInt64(max(0, Date().timeIntervalSince1970 * 1000.0)) },
        relayIdleCloseMs: UInt64 = LiveMobileSocketGovernor.directRelayIdleCloseMs,
        lanIdleCloseMs: UInt64 = LiveMobileSocketGovernor.directLanIdleCloseMs,
        switchGraceMs: UInt64 = LiveMobileSocketGovernor.directSwitchGraceMs,
        backgroundCloseMs: UInt64 = LiveMobileSocketGovernor.directBackgroundCloseMs
    ) {
        self.timerQueue = timerQueue
        self.nowMsProvider = nowMs
        self.relayIdleCloseMs = relayIdleCloseMs
        self.lanIdleCloseMs = lanIdleCloseMs
        self.switchGraceMs = switchGraceMs
        self.backgroundCloseMs = backgroundCloseMs
    }

    deinit {
        let item = lock.withLock { () -> DispatchWorkItem? in
            let work = directTimerWorkItem
            directTimerWorkItem = nil
            directTimerGeneration &+= 1
            return work
        }
        item?.cancel()
    }

    func setTimerEvictionHandler(_ handler: (@Sendable (EvictedSocket) -> Void)?) {
        lock.withLock { onTimerEviction = handler }
    }

    var currentHomeEnvironmentID: String? { lock.withLock { homeEnvironmentID } }
    var currentDirectEnvironmentID: String? { lock.withLock { directSlot?.environmentID } }
    var activeSocketCount: Int {
        lock.withLock { (homeSlot != nil ? 1 : 0) + (directSlot != nil ? 1 : 0) }
    }
    var activeEnvironmentIDs: [String] {
        lock.withLock {
            var ids: [String] = []
            if let home = homeSlot { ids.append(home.environmentID) }
            if let direct = directSlot, direct.environmentID != homeSlot?.environmentID {
                ids.append(direct.environmentID)
            }
            return ids
        }
    }

    func isSlotHeld(for environmentID: String) -> Bool {
        lock.withLock {
            homeSlot?.environmentID == environmentID || directSlot?.environmentID == environmentID
        }
    }

    func isFocusedEnvironment(_ environmentID: String) -> Bool {
        lock.withLock { focusedEnvironmentID == environmentID }
    }

    func isDisabled(_ environmentID: String) -> Bool {
        lock.withLock { disabledEnvironmentIDs.contains(environmentID) }
    }

    @discardableResult
    func syncDisabledEnvironments(_ disabledIDs: Set<String>) -> [EvictedSocket] {
        let (evicted, cancelledWork) = lock.withLock { () -> ([EvictedSocket], DispatchWorkItem?) in
            disabledEnvironmentIDs = disabledIDs
            var out: [EvictedSocket] = []
            var cancelled: DispatchWorkItem?
            if let home = homeSlot, disabledIDs.contains(home.environmentID) {
                homeSlot = nil
                out.append(EvictedSocket(role: .home, environmentID: home.environmentID, socketID: home.socketID, reason: .hostDisabled))
            }
            if let direct = directSlot, disabledIDs.contains(direct.environmentID) {
                directSlot = nil
                cancelled = clearDirectTimerLocked()
                out.append(EvictedSocket(role: .direct, environmentID: direct.environmentID, socketID: direct.socketID, reason: .hostDisabled))
            }
            if let homeID = homeEnvironmentID, disabledIDs.contains(homeID) {
                homeEnvironmentID = nil
            }
            if let focusedID = focusedEnvironmentID, disabledIDs.contains(focusedID) {
                focusedEnvironmentID = nil
            }
            return (out, cancelled)
        }
        cancelledWork?.cancel()
        return evicted
    }

    /// True when `environmentID` should auto-reconnect after a transient drop (Home Hub,
    /// currently held slot, or the actively focused Direct peer). Call BEFORE `releaseSocket`.
    func shouldAutoReconnect(environmentID: String) -> Bool {
        lock.withLock {
            guard !disabledEnvironmentIDs.contains(environmentID) else { return false }
            return homeEnvironmentID == environmentID
                || homeSlot?.environmentID == environmentID
                || directSlot?.environmentID == environmentID
                || focusedEnvironmentID == environmentID
        }
    }

    @discardableResult
    func setHomeEnvironmentID(_ environmentID: String?) -> [EvictedSocket] {
        let (evicted, cancelledWork) = lock.withLock { () -> ([EvictedSocket], DispatchWorkItem?) in
            let nextHomeID: String?
            if let environmentID, !disabledEnvironmentIDs.contains(environmentID) {
                nextHomeID = environmentID
            } else {
                nextHomeID = nil
            }
            homeEnvironmentID = nextHomeID
            var out: [EvictedSocket] = []
            var cancelled: DispatchWorkItem?
            if let oldHome = homeSlot, oldHome.environmentID != nextHomeID {
                homeSlot = nil
                out.append(EvictedSocket(role: .home, environmentID: oldHome.environmentID, socketID: oldHome.socketID, reason: .replaced))
            }
            if let homeID = nextHomeID, let direct = directSlot, direct.environmentID == homeID {
                cancelled = clearDirectTimerLocked()
                directSlot = nil
                out.append(EvictedSocket(role: .direct, environmentID: direct.environmentID, socketID: direct.socketID, reason: .replaced))
            }
            return (out, cancelled)
        }
        cancelledWork?.cancel()
        return evicted
    }

    /// Reserves a slot BEFORE `openManagedSocket` is called, enforcing `active <= 2` from dial time.
    func requestDial(
        environmentID: String,
        socketID: String,
        routeKind: RouteKind,
        demand: Demand
    ) -> DialDecision {
        let (decision, cancelledWork) = lock.withLock { () -> (DialDecision, DispatchWorkItem?) in
            if disabledEnvironmentIDs.contains(environmentID) {
                return (.denyDisabled, nil)
            }
            let targetRole: Role
            if let homeID = homeEnvironmentID {
                targetRole = (environmentID == homeID) ? .home : .direct
            } else if homeSlot == nil || homeSlot?.environmentID == environmentID {
                targetRole = .home
            } else {
                targetRole = .direct
            }

            if targetRole == .direct && demand == .homeOrExisting {
                // Only allow background auto-reconnect of Direct if this exact environment already holds the Direct slot
                // (or is currently explicitly focused). Never dial idle peers #3..#100 automatically.
                let alreadyDirect = directSlot?.environmentID == environmentID
                let isFocused = focusedEnvironmentID == environmentID
                guard alreadyDirect || isFocused else {
                    return (.denyOverCap, nil)
                }
            }

            var evicted: [EvictedSocket] = []
            var cancelled: DispatchWorkItem?
            let slot = Slot(
                role: targetRole,
                environmentID: environmentID,
                socketID: socketID,
                routeKind: routeKind,
                connected: false
            )
            switch targetRole {
            case .home:
                if let direct = directSlot, direct.environmentID == environmentID {
                    cancelled = clearDirectTimerLocked()
                    directSlot = nil
                    if direct.socketID != socketID {
                        evicted.append(EvictedSocket(role: .direct, environmentID: direct.environmentID, socketID: direct.socketID, reason: .replaced))
                    }
                }
                if let oldHome = homeSlot, oldHome.socketID != socketID {
                    evicted.append(EvictedSocket(role: .home, environmentID: oldHome.environmentID, socketID: oldHome.socketID, reason: .replaced))
                }
                if homeEnvironmentID == nil {
                    homeEnvironmentID = environmentID
                }
                homeSlot = slot
            case .direct:
                if let oldDirect = directSlot, oldDirect.socketID != socketID {
                    cancelled = clearDirectTimerLocked()
                    evicted.append(EvictedSocket(role: .direct, environmentID: oldDirect.environmentID, socketID: oldDirect.socketID, reason: .replaced))
                }
                directSlot = slot
            }
            return (.allow(role: targetRole, evicted: evicted), cancelled)
        }
        cancelledWork?.cancel()
        return decision
    }

    func confirmConnected(environmentID: String, socketID: String, routeKind: RouteKind? = nil) {
        let now = nowMsProvider()
        let schedule = lock.withLock { () -> (cancelled: DispatchWorkItem?, next: (DispatchWorkItem, UInt64)?) in
            if var home = homeSlot, home.environmentID == environmentID, home.socketID == socketID {
                if let routeKind { home.routeKind = routeKind }
                home.connected = true
                homeSlot = home
                return (nil, nil)
            }
            if var direct = directSlot, direct.environmentID == environmentID, direct.socketID == socketID {
                if let routeKind { direct.routeKind = routeKind }
                direct.connected = true
                directSlot = direct
                return armDirectTimerLocked(nowMs: now)
            }
            return (nil, nil)
        }
        schedule.cancelled?.cancel()
        if let next = schedule.next {
            dispatchTimer(next.0, delayMs: next.1)
        }
    }

    /// O(1) activity timestamp bump for the Direct slot (no timer churn on every frame).
    func touchDirectActivity(environmentID: String) {
        let now = nowMsProvider()
        lock.withLock {
            guard directSlot?.environmentID == environmentID else { return }
            directLastActivityAtMs = now
        }
    }

    func focusMachine(_ environmentID: String?) {
        let now = nowMsProvider()
        let schedule = lock.withLock { () -> (cancelled: DispatchWorkItem?, next: (DispatchWorkItem, UInt64)?) in
            focusedEnvironmentID = environmentID
            guard directSlot != nil else { return (nil, nil) }
            return armDirectTimerLocked(nowMs: now)
        }
        schedule.cancelled?.cancel()
        if let next = schedule.next {
            dispatchTimer(next.0, delayMs: next.1)
        }
    }

    func setBackgrounded(_ backgrounded: Bool) {
        let now = nowMsProvider()
        let schedule = lock.withLock { () -> (cancelled: DispatchWorkItem?, next: (DispatchWorkItem, UInt64)?) in
            guard isBackgrounded != backgrounded else { return (nil, nil) }
            isBackgrounded = backgrounded
            guard directSlot != nil else { return (nil, nil) }
            return armDirectTimerLocked(nowMs: now)
        }
        schedule.cancelled?.cancel()
        if let next = schedule.next {
            dispatchTimer(next.0, delayMs: next.1)
        }
    }

    func releaseSocket(environmentID: String, socketID: String) {
        let cancelled = lock.withLock { () -> DispatchWorkItem? in
            if let home = homeSlot, home.environmentID == environmentID, (socketID.isEmpty || home.socketID == socketID) {
                homeSlot = nil
                return nil
            }
            if let direct = directSlot, direct.environmentID == environmentID, (socketID.isEmpty || direct.socketID == socketID) {
                directSlot = nil
                return clearDirectTimerLocked()
            }
            return nil
        }
        cancelled?.cancel()
    }

    @discardableResult
    func removeMachine(_ environmentID: String) -> [EvictedSocket] {
        let (evicted, cancelled) = lock.withLock { () -> ([EvictedSocket], DispatchWorkItem?) in
            var out: [EvictedSocket] = []
            var work: DispatchWorkItem?
            if let home = homeSlot, home.environmentID == environmentID {
                homeSlot = nil
                out.append(EvictedSocket(role: .home, environmentID: home.environmentID, socketID: home.socketID, reason: .hostRemoved))
            }
            if let direct = directSlot, direct.environmentID == environmentID {
                directSlot = nil
                work = clearDirectTimerLocked()
                out.append(EvictedSocket(role: .direct, environmentID: direct.environmentID, socketID: direct.socketID, reason: .hostRemoved))
            }
            if homeEnvironmentID == environmentID { homeEnvironmentID = nil }
            if focusedEnvironmentID == environmentID { focusedEnvironmentID = nil }
            return (out, work)
        }
        cancelled?.cancel()
        return evicted
    }

    /// Evaluates whether the Direct slot's idle/switch-grace/background deadline has elapsed at `nowMs`.
    @discardableResult
    func evaluateDueEvictions(nowMs: UInt64? = nil) -> EvictedSocket? {
        let now = nowMs ?? nowMsProvider()
        let result = lock.withLock { () -> (evicted: EvictedSocket?, cancelled: DispatchWorkItem?, rearm: (DispatchWorkItem, UInt64)?) in
            guard let direct = directSlot, let timer = directTimerState, timer.socketID == direct.socketID else {
                return (nil, nil, nil)
            }
            if timer.reason == .idle {
                let effectiveDeadline = directLastActivityAtMs &+ timer.windowMs
                if now < effectiveDeadline {
                    let remaining = effectiveDeadline - now
                    let (cancelled, next) = scheduleDirectCloseLocked(
                        socketID: direct.socketID,
                        reason: .idle,
                        delayMs: remaining,
                        windowMs: timer.windowMs,
                        nowMs: now,
                        preserveLastActivity: true
                    )
                    return (nil, cancelled, next)
                }
            } else if now < timer.deadlineMs {
                return (nil, nil, nil)
            }
            let cancelled = clearDirectTimerLocked()
            directSlot = nil
            if focusedEnvironmentID == direct.environmentID {
                focusedEnvironmentID = nil
            }
            return (
                EvictedSocket(role: .direct, environmentID: direct.environmentID, socketID: direct.socketID, reason: timer.reason),
                cancelled,
                nil
            )
        }
        result.cancelled?.cancel()
        if let rearm = result.rearm {
            dispatchTimer(rearm.0, delayMs: rearm.1)
        }
        return result.evicted
    }

    // MARK: - Private Timer Helpers

    private func clearDirectTimerLocked() -> DispatchWorkItem? {
        let prev = directTimerWorkItem
        directTimerWorkItem = nil
        directTimerState = nil
        directTimerGeneration &+= 1
        return prev
    }

    private func armDirectTimerLocked(nowMs: UInt64) -> (cancelled: DispatchWorkItem?, next: (DispatchWorkItem, UInt64)?) {
        guard let direct = directSlot else {
            return (clearDirectTimerLocked(), nil)
        }
        if isBackgrounded {
            return scheduleDirectCloseLocked(
                socketID: direct.socketID,
                reason: .background,
                delayMs: backgroundCloseMs,
                windowMs: backgroundCloseMs,
                nowMs: nowMs,
                preserveLastActivity: false
            )
        }
        if let focused = focusedEnvironmentID, focused != direct.environmentID {
            return scheduleDirectCloseLocked(
                socketID: direct.socketID,
                reason: .switchGrace,
                delayMs: switchGraceMs,
                windowMs: switchGraceMs,
                nowMs: nowMs,
                preserveLastActivity: false
            )
        }
        let idleWindow = (direct.routeKind == .lan) ? lanIdleCloseMs : relayIdleCloseMs
        return scheduleDirectCloseLocked(
            socketID: direct.socketID,
            reason: .idle,
            delayMs: idleWindow,
            windowMs: idleWindow,
            nowMs: nowMs,
            preserveLastActivity: false
        )
    }

    private func scheduleDirectCloseLocked(
        socketID: String,
        reason: EvictionReason,
        delayMs: UInt64,
        windowMs: UInt64,
        nowMs: UInt64,
        preserveLastActivity: Bool
    ) -> (cancelled: DispatchWorkItem?, next: (DispatchWorkItem, UInt64)?) {
        let prev = directTimerWorkItem
        directTimerGeneration &+= 1
        let gen = directTimerGeneration
        if !preserveLastActivity {
            directLastActivityAtMs = nowMs
        }
        directTimerState = DirectTimerState(
            socketID: socketID,
            reason: reason,
            deadlineMs: nowMs &+ delayMs,
            windowMs: windowMs
        )
        let work = DispatchWorkItem { [weak self] in
            self?.handleTimerFired(generation: gen)
        }
        directTimerWorkItem = work
        return (prev, (work, delayMs))
    }

    private func dispatchTimer(_ item: DispatchWorkItem, delayMs: UInt64) {
        let clampedMs = min(delayMs, UInt64(Int.max / 1_000_000))
        timerQueue.asyncAfter(deadline: .now() + .milliseconds(Int(clampedMs)), execute: item)
    }

    private func handleTimerFired(generation: UInt64) {
        let isCurrent = lock.withLock { directTimerGeneration == generation }
        guard isCurrent else { return }
        guard let evicted = evaluateDueEvictions() else { return }
        let handler = lock.withLock { onTimerEviction }
        handler?(evicted)
    }
}

extension LiveGoatCoreClient {
    /// Returns at most the single Home Hub machine (Socket #1) for automatic workspace startup
    /// dialing so 21–100 saved machines never stampede sockets (`MAX_ACTIVE_MOBILE_SOCKETS = 2`),
    /// while honoring `SettingsMachineDeviceOverridesStore` (disabled hosts, `storedHubId`, and
    /// user-added custom direct addresses; `seq 755 P0-2`).
    func governedHomeMachineForAutoConnect() -> [PersistedPairedMachineRecord] {
        let overrides = machineStore.currentOverrides()
        enforceDisabledOverrides(overrides.disabledEnvironmentIDs)
        let resolvedHomeID: String? = lock.withLock {
            if let selectedHub = overrides.selectedHubID,
               pairedMachines[selectedHub] != nil,
               !overrides.isDisabled(selectedHub) {
                return selectedHub
            }
            if let currentHome = socketGovernor.currentHomeEnvironmentID,
               pairedMachines[currentHome] != nil,
               !overrides.isDisabled(currentHome) {
                return currentHome
            }
            return machineStore.resolvePreferredHubID(
                among: machineOrder,
                activeMachineID: activeMachineID,
                overrides: overrides
            )
        }
        if socketGovernor.currentHomeEnvironmentID != resolvedHomeID {
            let evicted = socketGovernor.setHomeEnvironmentID(resolvedHomeID)
            applyGovernorEvictions(evicted)
            lock.withLock { activeMachineID = resolvedHomeID; workspaceStateGeneration &+= 1 }
            if let resolvedHomeID { bridge.syncSupervisorHomeHost(resolvedHomeID) }
        } else if resolvedHomeID == nil {
            lock.withLock {
                if let active = activeMachineID, overrides.isDisabled(active) {
                    activeMachineID = nil
                    workspaceStateGeneration &+= 1
                }
            }
        }
        guard let homeID = resolvedHomeID else { return [] }
        let candidate: PersistedPairedMachineRecord? = lock.withLock {
            guard let rec = pairedMachines[homeID], socketIDByEnv[homeID] == nil,
                  pendingSocketIDByEnv[homeID] == nil, reconnectWorkItemByEnv[homeID] == nil,
                  !revokedEnvIDs.contains(homeID) else { return nil }
            return rec
        }
        guard let candidate else { return [] }
        return [machineStore.effectiveRecord(for: candidate, overrides: overrides)]
    }

    /// Applies live `SettingsMachineDeviceOverridesStore` mutations immediately on transport:
    /// evicts disabled hosts, switches Home Hub on `storedHubId` updates, and re-dials active
    /// sockets when custom direct addresses change (`seq 755 P0-2`).
    func applyMachineDeviceOverrides(
        _ explicitOverrides: MachineDeviceOverridesSnapshot? = nil,
        changeKind: MachineDeviceOverridesChangeKind? = nil,
        affectedEnvironmentID: String? = nil
    ) {
        let overrides = explicitOverrides ?? machineStore.currentOverrides()
        enforceDisabledOverrides(overrides.disabledEnvironmentIDs)
        let nextHomeID: String? = lock.withLock {
            machineStore.resolvePreferredHubID(among: machineOrder, activeMachineID: activeMachineID, overrides: overrides)
        }
        if socketGovernor.currentHomeEnvironmentID != nextHomeID {
            let evicted = socketGovernor.setHomeEnvironmentID(nextHomeID)
            applyGovernorEvictions(evicted)
            lock.withLock { activeMachineID = nextHomeID; workspaceStateGeneration &+= 1 }
            if let nextHomeID { bridge.syncSupervisorHomeHost(nextHomeID) }
        } else if nextHomeID == nil {
            lock.withLock {
                if let active = activeMachineID, overrides.isDisabled(active) {
                    activeMachineID = nil
                    workspaceStateGeneration &+= 1
                }
            }
        }
        if changeKind == .directAddresses, let targetEnv = affectedEnvironmentID, !overrides.isDisabled(targetEnv) {
            let redial: (PersistedPairedMachineRecord, [(socketID: String, wasActive: Bool)], LiveMobileSocketGovernor.Demand)? = lock.withLock {
                guard let rec = pairedMachines[targetEnv], !revokedEnvIDs.contains(targetEnv) else { return nil }
                var sockets: [(String, Bool)] = []
                if let activeSock = socketIDByEnv.removeValue(forKey: targetEnv) { sockets.append((activeSock, true)) }
                if let pendingSock = pendingSocketIDByEnv.removeValue(forKey: targetEnv) { sockets.append((pendingSock, false)) }
                guard !sockets.isEmpty else { return nil }
                subscribedThreadsByEnv.removeValue(forKey: targetEnv)
                lastDrainedSocketIDByEnv.removeValue(forKey: targetEnv)
                reconnectWorkItemByEnv.removeValue(forKey: targetEnv)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: targetEnv)
                connectionStatusByEnv[targetEnv] = .offline
                invalidateOfflineShellSummaryLocked()
                workspaceStateGeneration &+= 1
                return (rec, sockets, (targetEnv == nextHomeID) ? .homeOrExisting : .explicitDirect)
            }
            if let (rec, oldSockets, demand) = redial {
                for entry in oldSockets {
                    socketGovernor.releaseSocket(environmentID: targetEnv, socketID: entry.socketID)
                    bridge.closeManagedSocket(socketID: entry.socketID, reason: "direct-addresses-changed")
                    performSocketClosedTeardown(
                        environmentID: targetEnv, socketID: entry.socketID,
                        wasActive: entry.wasActive, closeCode: nil, isRevoked: false
                    )
                }
                _ = try? connectMachineSocket(rec, demand: demand)
            }
        }
        if let nextHomeID, let homeRecord: PersistedPairedMachineRecord = lock.withLock({
            guard let rec = pairedMachines[nextHomeID], socketIDByEnv[nextHomeID] == nil,
                  pendingSocketIDByEnv[nextHomeID] == nil, !revokedEnvIDs.contains(nextHomeID) else { return nil }
            reconnectWorkItemByEnv.removeValue(forKey: nextHomeID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: nextHomeID)
            return rec
        }) {
            _ = try? connectMachineSocket(homeRecord, demand: .homeOrExisting)
        }
        notifyWorkspaceChangedCoalesced(urgent: true)
    }

    private func enforceDisabledOverrides(_ disabledIDs: Set<String>) {
        applyGovernorEvictions(socketGovernor.syncDisabledEnvironments(disabledIDs))
        guard !disabledIDs.isEmpty else { return }
        var extra: [(socketID: String, envID: String, wasActive: Bool)] = []
        lock.withLock {
            for envID in disabledIDs {
                if let activeSock = socketIDByEnv.removeValue(forKey: envID) {
                    subscribedThreadsByEnv.removeValue(forKey: envID)
                    lastDrainedSocketIDByEnv.removeValue(forKey: envID)
                    extra.append((activeSock, envID, true))
                }
                if let pendingSock = pendingSocketIDByEnv.removeValue(forKey: envID) {
                    extra.append((pendingSock, envID, false))
                }
                reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: envID)
                reconnectAttemptByEnv.removeValue(forKey: envID)
                if pairedMachines[envID] != nil { connectionStatusByEnv[envID] = .offline }
            }
            if !extra.isEmpty { invalidateOfflineShellSummaryLocked(); workspaceStateGeneration &+= 1 }
        }
        for entry in extra {
            bridge.closeManagedSocket(socketID: entry.socketID, reason: LiveMobileSocketGovernor.EvictionReason.hostDisabled.rawValue)
            bridge.syncSupervisorDisconnectHost(entry.envID)
            performSocketClosedTeardown(environmentID: entry.envID, socketID: entry.socketID, wasActive: entry.wasActive, closeCode: nil, isRevoked: false)
        }
    }

    func applyGovernorEvictions(_ evicted: [LiveMobileSocketGovernor.EvictedSocket]) {
        guard !evicted.isEmpty else { return }
        var socketsToClose: [(socketID: String, envID: String, reason: String, wasActive: Bool)] = []
        lock.withLock {
            for item in evicted {
                let wasActive = (socketIDByEnv[item.environmentID] == item.socketID)
                if wasActive {
                    socketIDByEnv.removeValue(forKey: item.environmentID)
                    subscribedThreadsByEnv.removeValue(forKey: item.environmentID)
                    lastDrainedSocketIDByEnv.removeValue(forKey: item.environmentID)
                }
                if pendingSocketIDByEnv[item.environmentID] == item.socketID {
                    pendingSocketIDByEnv.removeValue(forKey: item.environmentID)
                }
                reconnectWorkItemByEnv.removeValue(forKey: item.environmentID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: item.environmentID)
                reconnectAttemptByEnv.removeValue(forKey: item.environmentID)
                if socketIDByEnv[item.environmentID] == nil && pendingSocketIDByEnv[item.environmentID] == nil {
                    connectionStatusByEnv[item.environmentID] = .offline
                }
                socketsToClose.append((item.socketID, item.environmentID, item.reason.rawValue, wasActive))
            }
            invalidateOfflineShellSummaryLocked()
            workspaceStateGeneration &+= 1
        }
        for entry in socketsToClose {
            bridge.closeManagedSocket(socketID: entry.socketID, reason: entry.reason)
            bridge.syncSupervisorDisconnectHost(entry.envID)
            performSocketClosedTeardown(
                environmentID: entry.envID,
                socketID: entry.socketID,
                wasActive: entry.wasActive,
                closeCode: nil,
                isRevoked: false
            )
        }
        notifyWorkspaceChangedCoalesced(urgent: false)
    }

    func connectMachineSocket(
        _ machine: PersistedPairedMachineRecord,
        demand: LiveMobileSocketGovernor.Demand
    ) throws {
        let overrides = machineStore.currentOverrides()
        enforceDisabledOverrides(overrides.disabledEnvironmentIDs)
        if overrides.isDisabled(machine.environmentID) {
            return
        }
        let effectiveMachine = machineStore.effectiveRecord(for: machine, overrides: overrides)
        if MobileWireRoutingBridge.isValidHostEnvironmentID(effectiveMachine.environmentID) {
            frames.catalog.recordLocalNodeID(effectiveMachine.environmentID, forTransport: effectiveMachine.environmentID)
        }
        frames.memory.clear(effectiveMachine.environmentID)
        let phoneIdentity = try LiveGoatCoreClientPairing.loadPhoneIdentity(
            for: effectiveMachine,
            bridge: bridge,
            store: machineStore
        )
        let (previousGen, gen) = lock.withLock { () -> (UInt64, UInt64) in
            let prev = socketGenerationByEnv[effectiveMachine.environmentID] ?? 0
            let next = prev + 1
            socketGenerationByEnv[effectiveMachine.environmentID] = next
            return (prev, next)
        }
        let resolvedRelays = MobileWireRoutingBridge.resolvePenRelays(
            relays: effectiveMachine.relays,
            directEndpoints: effectiveMachine.direct,
            defaultRelays: bridge.compiledRelays()
        )
        let req = LiveGoatCoreClientPairing.openSocketRequest(
            for: effectiveMachine,
            generation: gen,
            localNoiseKeyB64: phoneIdentity.noiseKeyB64,
            compiledRelays: resolvedRelays
        )
        let routeKind = LiveMobileSocketGovernor.RouteKind.from(
            ConnectionRouteKind(rawValue: effectiveMachine.routeKindRaw) ?? .penRelay
        )
        let decision = socketGovernor.requestDial(
            environmentID: effectiveMachine.environmentID,
            socketID: req.socketID,
            routeKind: routeKind,
            demand: demand
        )
        let evictedSockets: [LiveMobileSocketGovernor.EvictedSocket]
        switch decision {
        case .denyOverCap, .denyDisabled:
            lock.withLock {
                reconnectWorkItemByEnv.removeValue(forKey: effectiveMachine.environmentID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: effectiveMachine.environmentID)
            }
            return
        case .allow(_, let evicted):
            evictedSockets = evicted
        }
        applyGovernorEvictions(evictedSockets)

        let replacedPendingSocket = lock.withLock { () -> String? in
            reconnectWorkItemByEnv.removeValue(forKey: machine.environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: machine.environmentID)
            let previousPending = pendingSocketIDByEnv[machine.environmentID]
            pendingSocketIDByEnv[machine.environmentID] = req.socketID
            connectionStatusByEnv[machine.environmentID] = .connecting
            subscribedThreadsByEnv.removeValue(forKey: machine.environmentID)
            workspaceStateGeneration &+= 1
            return previousPending == req.socketID ? nil : previousPending
        }
        if let replacedPendingSocket {
            _ = cancelSupersededPendingDial(
                socketID: replacedPendingSocket,
                generation: previousGen,
                reason: "superseded-pending"
            )
        }
        do {
            try bridge.openManagedSocket(environmentID: machine.environmentID, request: req)
        } catch {
            let wasGovernedBeforeRelease = socketGovernor.shouldAutoReconnect(environmentID: machine.environmentID)
            socketGovernor.releaseSocket(environmentID: machine.environmentID, socketID: req.socketID)
            let shouldRetry = lock.withLock { () -> Bool in
                if pendingSocketIDByEnv[machine.environmentID] == req.socketID {
                    pendingSocketIDByEnv.removeValue(forKey: machine.environmentID)
                }
                connectionStatusByEnv[machine.environmentID] = .offline
                workspaceStateGeneration &+= 1
                return wasGovernedBeforeRelease
                    && pairedMachines[machine.environmentID] != nil
                    && !revokedEnvIDs.contains(machine.environmentID)
            }
            notifyWorkspaceChanged()
            if shouldRetry {
                scheduleReconnectBackoff(for: machine.environmentID)
            }
            throw error
        }
    }
}

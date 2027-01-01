import Foundation

/// 1-hop mobile socket slot governor enforcing `MAX_ACTIVE_MOBILE_SOCKETS = 2` and delegating
/// cross-host Hub failover & `fold_machine_interest` to Rust R-17D `SupervisorHandle`
/// (`NativeSupervisorBridgeProtocol`) whenever attached.
final class LiveMobileSocketGovernor: @unchecked Sendable {
    static let maxActiveMobileSockets = 2
    static let directRelayIdleCloseMs: UInt64 = 60_000
    static let directLanIdleCloseMs: UInt64 = 300_000
    static let directSwitchGraceMs: UInt64 = 15_000
    static let directBackgroundCloseMs: UInt64 = 30_000

    enum Role: String, Sendable, Equatable { case home, direct }

    enum RouteKind: String, Sendable, Equatable {
        case lan, relay
        static func from(_ route: ConnectionRouteKind) -> RouteKind {
            switch route { case .directLAN, .tailscaleDirect: .lan; default: .relay }
        }
    }

    enum Demand: Sendable, Equatable { case homeOrExisting, explicitDirect, directIfFree }

    enum EvictionReason: String, Sendable, Equatable {
        case replaced = "governor-replaced"
        case idle = "governor-idle"
        case switchGrace = "governor-switch-grace"
        case background = "governor-background"
        case hostRemoved = "governor-host-removed"
        case hostDisabled = "governor-host-disabled"
    }

    struct Slot: Sendable, Equatable {
        let role: Role, environmentID: String, socketID: String
        var routeKind: RouteKind, connected: Bool
    }

    struct EvictedSocket: Sendable, Equatable {
        let role: Role, environmentID: String, socketID: String, reason: EvictionReason
    }

    enum DialDecision: Sendable, Equatable {
        case allow(role: Role, evicted: [EvictedSocket]), denyOverCap, denyDisabled
    }

    private struct DirectTimerState {
        let socketID: String, reason: EvictionReason
        var deadlineMs: UInt64
        let windowMs: UInt64
    }

    private let lock = NSLock()
    private let timerQueue: DispatchQueue
    /// The machines open thread screens keep linked through a relaying host (`ThreadMachineInterest.swift`).
    let threadInterest = ThreadMachineInterestHolds()
    private let nowMsProvider: @Sendable () -> UInt64
    let relayIdleCloseMs: UInt64, lanIdleCloseMs: UInt64, switchGraceMs: UInt64, backgroundCloseMs: UInt64

    private var supervisorBridge: (any NativeSupervisorBridgeProtocol)?
    private var lastSyncedCatalogKey: String = ""
    private var lastSyncedFailoverKey: String = ""
    private var lastFailoverState = NativeHubFailoverState()
    private var homeEnvironmentID: String?, focusedEnvironmentID: String?
    private var disabledEnvironmentIDs: Set<String> = []
    private var isBackgrounded = false
    private var homeSlot: Slot?, directSlot: Slot?, parallelPendingByEnv: [String: Slot] = [:]
    private var directTimerState: DirectTimerState?, directTimerWorkItem: DispatchWorkItem?
    private var directTimerGeneration: UInt64 = 0, directLastActivityAtMs: UInt64 = 0
    private var onTimerEviction: (@Sendable (EvictedSocket) -> Void)?

    init(
        timerQueue: DispatchQueue = DispatchQueue(label: "si.goat.native.live-client.socket-governor", qos: .utility),
        nowMs: @escaping @Sendable () -> UInt64 = { UInt64(max(0, Date().timeIntervalSince1970 * 1000.0)) },
        relayIdleCloseMs: UInt64 = LiveMobileSocketGovernor.directRelayIdleCloseMs,
        lanIdleCloseMs: UInt64 = LiveMobileSocketGovernor.directLanIdleCloseMs,
        switchGraceMs: UInt64 = LiveMobileSocketGovernor.directSwitchGraceMs,
        backgroundCloseMs: UInt64 = LiveMobileSocketGovernor.directBackgroundCloseMs,
        supervisorBridge: (any NativeSupervisorBridgeProtocol)? = nil
    ) {
        self.timerQueue = timerQueue
        self.nowMsProvider = nowMs
        self.relayIdleCloseMs = relayIdleCloseMs
        self.lanIdleCloseMs = lanIdleCloseMs
        self.switchGraceMs = switchGraceMs
        self.backgroundCloseMs = backgroundCloseMs
        self.supervisorBridge = supervisorBridge
    }

    deinit {
        lock.withLock {
            let work = directTimerWorkItem; directTimerWorkItem = nil; directTimerGeneration &+= 1; return work
        }?.cancel()
    }

    func attachSupervisorBridge(_ bridge: (any NativeSupervisorBridgeProtocol)?) {
        lock.withLock { supervisorBridge = bridge; lastSyncedCatalogKey = ""; lastSyncedFailoverKey = "" }
        bridge?.setSupervisorParallelReplacementEnabled(true, nowMs: nowMsProvider())
    }

    var hasSupervisorBridge: Bool { lock.withLock { supervisorBridge != nil } }

    func setTimerEvictionHandler(_ handler: (@Sendable (EvictedSocket) -> Void)?) { lock.withLock { onTimerEviction = handler } }
    var currentHomeEnvironmentID: String? { lock.withLock { homeEnvironmentID } }
    var currentDirectEnvironmentID: String? { lock.withLock { directSlot?.environmentID } }
    var activeSocketCount: Int { lock.withLock { (homeSlot != nil ? 1 : 0) + (directSlot != nil ? 1 : 0) } }
    var activeEnvironmentIDs: [String] {
        lock.withLock {
            [homeSlot?.environmentID, directSlot?.environmentID].compactMap { $0 }
                .reduce(into: [String]()) { if !$0.contains($1) { $0.append($1) } }
        }
    }
    func isSlotHeld(for environmentID: String) -> Bool { lock.withLock { homeSlot?.environmentID == environmentID || directSlot?.environmentID == environmentID } }
    func isFocusedEnvironment(_ environmentID: String) -> Bool { lock.withLock { focusedEnvironmentID == environmentID } }
    func isDisabled(_ environmentID: String) -> Bool { lock.withLock { disabledEnvironmentIDs.contains(environmentID) } }
    func shouldAutoReconnect(environmentID: String) -> Bool {
        lock.withLock {
            !disabledEnvironmentIDs.contains(environmentID)
                && (homeEnvironmentID == environmentID || homeSlot?.environmentID == environmentID
                    || directSlot?.environmentID == environmentID || focusedEnvironmentID == environmentID)
        }
    }

    // MARK: - R-17D SupervisorHandle Hub Failover & Interest Folding

    func configureHubFailover(_ config: NativeHubFailoverConfig) throws {
        guard let sup = lock.withLock({ supervisorBridge }) else { return }
        try sup.configureHubFailover(config)
    }

    @discardableResult
    func syncCatalogAndFailoverCandidates(
        hosts: [NativeSupervisorHostSpec],
        preferredHubID: String?,
        candidates: [NativeHubCandidate],
        nowMs: UInt64? = nil
    ) -> NativeHubFailoverState? {
        guard let sup = lock.withLock({ supervisorBridge }) else { return nil }
        let catKey = hosts.map { "\($0.environmentID):\($0.displayName):\($0.isHub ? 1 : 0):\($0.enabled ? 1 : 0):\($0.isDirectLAN ? 1 : 0)" }.joined(separator: "|")
        if lock.withLock({ lastSyncedCatalogKey != catKey }) {
            do {
                try sup.syncSupervisorCatalog(hosts)
                lock.withLock { lastSyncedCatalogKey = catKey }
            } catch {
                GoatCoreLog.warning("SupervisorHandle.applyCatalogSnapshot failed: \(error)")
            }
        }
        return syncHubFailoverCandidates(preferredHubID: preferredHubID, candidates: candidates, nowMs: nowMs)
    }

    @discardableResult
    func syncHubFailoverCandidates(preferredHubID: String?, candidates: [NativeHubCandidate], nowMs: UInt64? = nil) -> NativeHubFailoverState? {
        guard let sup = lock.withLock({ supervisorBridge }) else { return nil }
        let key = "\(preferredHubID ?? "")|\(candidates.map { "\($0.environmentID):\($0.desktopClass ? 1 : 0):\($0.standby ? 1 : 0)" }.joined(separator: ","))"
        if lock.withLock({ lastSyncedFailoverKey == key }) { return lock.withLock { lastFailoverState } }
        do {
            let state = try sup.setHubFailoverCandidates(preferredHubID: preferredHubID, candidates: candidates, nowMs: nowMs ?? nowMsProvider())
            lock.withLock { lastSyncedFailoverKey = key; lastFailoverState = state }
            return state
        } catch {
            GoatCoreLog.warning("SupervisorHandle.setHubFailoverCandidates failed: \(error)")
            return nil
        }
    }

    @discardableResult
    func promoteStandbyHub(environmentID: String, nowMs: UInt64? = nil) -> (state: NativeHubFailoverState?, evicted: [EvictedSocket]) {
        let evicted = setHomeEnvironmentID(environmentID)
        guard let sup = lock.withLock({ supervisorBridge }) else { return (nil, evicted) }
        do {
            let state = try sup.promoteStandbyHub(environmentID: environmentID, nowMs: nowMs ?? nowMsProvider())
            lock.withLock { lastFailoverState = state }
            return (state, evicted)
        } catch {
            GoatCoreLog.warning("SupervisorHandle.promoteStandbyHub(\(environmentID)) failed: \(error)")
            return (nil, evicted)
        }
    }

    @discardableResult
    func reportHubHealth(environmentID: String, health: NativeHubHealth, nowMs: UInt64? = nil) -> (state: NativeHubFailoverState?, evicted: [EvictedSocket]) {
        guard let sup = lock.withLock({ supervisorBridge }) else { return (nil, []) }
        do {
            let state = try sup.reportHubHealth(environmentID: environmentID, health: health, nowMs: nowMs ?? nowMsProvider())
            lock.withLock { lastFailoverState = state }
            if let activeHub = state.activeHubID, activeHub != currentHomeEnvironmentID, !isDisabled(activeHub) {
                return (state, setHomeEnvironmentID(activeHub))
            }
            return (state, [])
        } catch {
            GoatCoreLog.warning("SupervisorHandle.reportHubHealth(\(environmentID), \(health.rawValue)) failed: \(error)")
            return (nil, [])
        }
    }

    @discardableResult
    func resetHubFailoverFailures(nowMs: UInt64? = nil) -> NativeHubFailoverState? {
        guard let sup = lock.withLock({ supervisorBridge }) else { return nil }
        do {
            let state = try sup.resetHubFailoverFailures(nowMs: nowMs ?? nowMsProvider())
            lock.withLock { lastFailoverState = state }
            return state
        } catch {
            GoatCoreLog.warning("SupervisorHandle.resetHubFailoverFailures failed: \(error)")
            return nil
        }
    }

    @discardableResult
    func setHubFailbackProbeAllowed(_ allowed: Bool, nowMs: UInt64? = nil) -> NativeHubFailoverState? {
        guard let sup = lock.withLock({ supervisorBridge }) else { return nil }
        do {
            let state = try sup.setHubFailbackProbeAllowed(allowed, nowMs: nowMs ?? nowMsProvider())
            lock.withLock { lastFailoverState = state }
            return state
        } catch {
            GoatCoreLog.warning("SupervisorHandle.setHubFailbackProbeAllowed(\(allowed)) failed: \(error)")
            return nil
        }
    }

    func hubFailoverState() -> NativeHubFailoverState {
        if let sup = lock.withLock({ supervisorBridge }) {
            do {
                let s = try sup.hubFailoverState()
                lock.withLock { lastFailoverState = s }
                return s
            } catch {
                GoatCoreLog.warning("SupervisorHandle.hubFailoverState failed: \(error)")
            }
        }
        return lock.withLock { NativeHubFailoverState(preferredHubID: homeEnvironmentID, activeHubID: homeEnvironmentID) }
    }

    func hubFailoverNextDeadlineMs(nowMs: UInt64? = nil) -> UInt64? {
        guard let sup = lock.withLock({ supervisorBridge }) else { return nil }
        do { return try sup.hubFailoverNextDeadlineMs(nowMs: nowMs ?? nowMsProvider()) }
        catch {
            GoatCoreLog.warning("SupervisorHandle.hubFailoverNextDeadlineMs failed: \(error)")
            return nil
        }
    }

    func hubFailoverWatchedIDs() -> [String] {
        if let sup = lock.withLock({ supervisorBridge }) {
            do { return try sup.hubFailoverWatchedIDs() }
            catch { GoatCoreLog.warning("SupervisorHandle.hubFailoverWatchedIds failed: \(error)") }
        }
        return lock.withLock { homeEnvironmentID.map { [$0] } ?? [] }
    }

    func foldMachineInterest(_ input: NativeMachineInterestInput, nowMs: UInt64? = nil) -> NativeFoldedMachineInterestPlan {
        let now = nowMs ?? nowMsProvider()
        if let sup = lock.withLock({ supervisorBridge }) {
            do {
                let plan = try sup.foldMachineInterest(input, nowMs: now)
                lock.withLock { lastFailoverState = plan.hubFailover }
                return plan
            } catch {
                GoatCoreLog.warning("SupervisorHandle.foldMachineInterest failed: \(error)")
            }
        }
        let homeID = currentHomeEnvironmentID
        let candidatePeer = input.clearDirectPeer ? nil : (input.explicitPeerID ?? (input.explicitPeersOnly ? nil : input.routeEnvironmentID))
        let directID = (candidatePeer != nil && candidatePeer != homeID) ? candidatePeer : nil
        var targets: [NativeSocketTarget] = []
        if let homeID { targets.append(NativeSocketTarget(environmentID: homeID, isHome: true, reason: .homeHub)) }
        if let directID { targets.append(NativeSocketTarget(environmentID: directID, isHome: false, reason: .focusedPeer)) }
        var levels: [String: NativeMachineInterestLevel] = [:]
        for envID in input.visibleEnvironmentIDs { levels[envID] = max(levels[envID] ?? .summary, input.hidden ? .summary : .visible) }
        if let focus = directID ?? input.routeEnvironmentID ?? input.explicitPeerID {
            levels[focus] = input.hidden ? .summary : .focus
        }
        return NativeFoldedMachineInterestPlan(
            maxActiveSockets: UInt32(Self.maxActiveMobileSockets),
            homeHubID: homeID,
            directPeerID: directID,
            activeTargets: targets,
            machineInterests: levels.keys.sorted().map { NativeFoldedMachineInterest(environmentID: $0, level: levels[$0] ?? .summary, openMachine: $0 == directID) },
            hubFailover: hubFailoverState()
        )
    }

    func foldInterestLevels(_ levels: [NativeMachineInterestLevel], hidden: Bool) -> NativeMachineInterestLevel {
        if let sup = lock.withLock({ supervisorBridge }) {
            do { return try sup.foldInterestLevels(levels, hidden: hidden) }
            catch { GoatCoreLog.warning("SupervisorHandle.foldInterestLevels failed: \(error)") }
        }
        return hidden ? .summary : (levels.max() ?? .summary)
    }

    // MARK: - Slot Reservation & Lifecycle

    @discardableResult
    func syncDisabledEnvironments(_ disabledIDs: Set<String>) -> [EvictedSocket] {
        let (evicted, cancelledWork) = lock.withLock { () -> ([EvictedSocket], DispatchWorkItem?) in
            disabledEnvironmentIDs = disabledIDs
            var out: [EvictedSocket] = [], cancelled: DispatchWorkItem?
            if let h = homeSlot, disabledIDs.contains(h.environmentID) {
                homeSlot = nil
                out.append(EvictedSocket(role: .home, environmentID: h.environmentID, socketID: h.socketID, reason: .hostDisabled))
            }
            if let d = directSlot, disabledIDs.contains(d.environmentID) {
                directSlot = nil; cancelled = clearDirectTimerLocked()
                out.append(EvictedSocket(role: .direct, environmentID: d.environmentID, socketID: d.socketID, reason: .hostDisabled))
            }
            for envID in disabledIDs { parallelPendingByEnv.removeValue(forKey: envID) }
            if let h = homeEnvironmentID, disabledIDs.contains(h) { homeEnvironmentID = nil }
            if let f = focusedEnvironmentID, disabledIDs.contains(f) { focusedEnvironmentID = nil }
            return (out, cancelled)
        }
        cancelledWork?.cancel()
        if evicted.contains(where: { $0.role == .direct }) { _ = setHubFailbackProbeAllowed(true) }
        return evicted
    }

    @discardableResult
    func setHomeEnvironmentID(_ environmentID: String?) -> [EvictedSocket] {
        let (evicted, cancelledWork, freedDirect) = lock.withLock { () -> ([EvictedSocket], DispatchWorkItem?, Bool) in
            let nextHome = environmentID.flatMap { disabledEnvironmentIDs.contains($0) ? nil : $0 }
            homeEnvironmentID = nextHome
            var out: [EvictedSocket] = [], cancelled: DispatchWorkItem?, freed = false
            if let old = homeSlot, old.environmentID != nextHome {
                homeSlot = nil
                out.append(EvictedSocket(role: .home, environmentID: old.environmentID, socketID: old.socketID, reason: .replaced))
            }
            if let homeID = nextHome, let d = directSlot, d.environmentID == homeID {
                cancelled = clearDirectTimerLocked(); directSlot = nil; freed = true
                out.append(EvictedSocket(role: .direct, environmentID: d.environmentID, socketID: d.socketID, reason: .replaced))
            }
            if let oldHomeID = out.first(where: { $0.role == .home })?.environmentID { parallelPendingByEnv.removeValue(forKey: oldHomeID) }
            return (out, cancelled, freed)
        }
        cancelledWork?.cancel()
        if freedDirect { _ = setHubFailbackProbeAllowed(true) }
        return evicted
    }

    func requestDial(
        environmentID: String, socketID: String, routeKind: RouteKind, demand: Demand, allowParallelForSameEnv: Bool = false
    ) -> DialDecision {
        let (decision, cancelledWork, probeAllowed) = lock.withLock { () -> (DialDecision, DispatchWorkItem?, Bool?) in
            if disabledEnvironmentIDs.contains(environmentID) { return (.denyDisabled, nil, nil) }
            let role: Role = if let h = homeEnvironmentID { environmentID == h ? .home : .direct }
                else if homeSlot == nil || homeSlot?.environmentID == environmentID { .home }
                else { .direct }
            if role == .direct, demand == .homeOrExisting,
               directSlot?.environmentID != environmentID, focusedEnvironmentID != environmentID {
                return (.denyOverCap, nil, nil)
            }
            if role == .direct, demand == .directIfFree, let other = directSlot, other.environmentID != environmentID { return (.denyOverCap, nil, nil) }
            var evicted: [EvictedSocket] = [], cancelled: DispatchWorkItem?, probe: Bool?
            let slot = Slot(role: role, environmentID: environmentID, socketID: socketID, routeKind: routeKind, connected: false)
            if role == .home {
                if allowParallelForSameEnv, let existing = homeSlot, existing.environmentID == environmentID, existing.connected {
                    parallelPendingByEnv[environmentID] = slot
                    return (.allow(role: .home, evicted: []), nil, nil)
                }
                parallelPendingByEnv.removeValue(forKey: environmentID)
                if let d = directSlot, d.environmentID == environmentID {
                    cancelled = clearDirectTimerLocked(); directSlot = nil; probe = true
                    if d.socketID != socketID { evicted.append(EvictedSocket(role: .direct, environmentID: d.environmentID, socketID: d.socketID, reason: .replaced)) }
                }
                if let old = homeSlot, old.socketID != socketID { evicted.append(EvictedSocket(role: .home, environmentID: old.environmentID, socketID: old.socketID, reason: .replaced)) }
                if homeEnvironmentID == nil { homeEnvironmentID = environmentID }
                homeSlot = slot
            } else {
                if allowParallelForSameEnv, let existing = directSlot, existing.environmentID == environmentID, existing.connected {
                    parallelPendingByEnv[environmentID] = slot
                    return (.allow(role: .direct, evicted: []), nil, nil)
                }
                parallelPendingByEnv.removeValue(forKey: environmentID)
                if let old = directSlot, old.socketID != socketID {
                    cancelled = clearDirectTimerLocked()
                    evicted.append(EvictedSocket(role: .direct, environmentID: old.environmentID, socketID: old.socketID, reason: .replaced))
                }
                directSlot = slot; probe = false
            }
            return (.allow(role: role, evicted: evicted), cancelled, probe)
        }
        cancelledWork?.cancel()
        if let probeAllowed { _ = setHubFailbackProbeAllowed(probeAllowed) }
        return decision
    }

    func confirmConnected(environmentID: String, socketID: String, routeKind: RouteKind? = nil) {
        let now = nowMsProvider()
        let schedule = lock.withLock { () -> (DispatchWorkItem?, (DispatchWorkItem, UInt64)?) in
            let pending = parallelPendingByEnv[environmentID]?.socketID == socketID ? parallelPendingByEnv.removeValue(forKey: environmentID) : nil
            if let h = homeSlot, h.environmentID == environmentID {
                homeSlot = Slot(role: .home, environmentID: environmentID, socketID: socketID, routeKind: routeKind ?? pending?.routeKind ?? h.routeKind, connected: true)
                return (nil, nil)
            }
            if let d = directSlot, d.environmentID == environmentID {
                directSlot = Slot(role: .direct, environmentID: environmentID, socketID: socketID, routeKind: routeKind ?? pending?.routeKind ?? d.routeKind, connected: true)
                return armDirectTimerLocked(nowMs: now)
            }
            if let pending {
                let promoted = Slot(role: pending.role, environmentID: environmentID, socketID: socketID, routeKind: routeKind ?? pending.routeKind, connected: true)
                if pending.role == .home { homeSlot = promoted; return (nil, nil) }
                directSlot = promoted; return armDirectTimerLocked(nowMs: now)
            }
            return (nil, nil)
        }
        schedule.0?.cancel()
        if let next = schedule.1 { dispatchTimer(next.0, delayMs: next.1) }
    }

    func touchDirectActivity(environmentID: String) {
        let now = nowMsProvider()
        lock.withLock { if directSlot?.environmentID == environmentID { directLastActivityAtMs = now } }
    }

    func focusMachine(_ environmentID: String?) {
        let now = nowMsProvider()
        let s = lock.withLock { () -> (DispatchWorkItem?, (DispatchWorkItem, UInt64)?) in
            focusedEnvironmentID = environmentID
            return directSlot != nil ? armDirectTimerLocked(nowMs: now) : (nil, nil)
        }
        s.0?.cancel()
        if let next = s.1 { dispatchTimer(next.0, delayMs: next.1) }
    }

    func setBackgrounded(_ backgrounded: Bool) {
        let now = nowMsProvider()
        let s = lock.withLock { () -> (DispatchWorkItem?, (DispatchWorkItem, UInt64)?) in
            guard isBackgrounded != backgrounded else { return (nil, nil) }
            isBackgrounded = backgrounded
            return directSlot != nil ? armDirectTimerLocked(nowMs: now) : (nil, nil)
        }
        s.0?.cancel()
        if let next = s.1 { dispatchTimer(next.0, delayMs: next.1) }
    }

    func releaseSocket(environmentID: String, socketID: String) {
        let (cancelled, freedDirect) = lock.withLock { () -> (DispatchWorkItem?, Bool) in
            if !socketID.isEmpty, parallelPendingByEnv[environmentID]?.socketID == socketID {
                parallelPendingByEnv.removeValue(forKey: environmentID)
                return (nil, false)
            }
            if let h = homeSlot, h.environmentID == environmentID, (socketID.isEmpty || h.socketID == socketID) {
                homeSlot = parallelPendingByEnv.removeValue(forKey: environmentID)
                return (nil, false)
            }
            if let d = directSlot, d.environmentID == environmentID, (socketID.isEmpty || d.socketID == socketID) {
                if let promoted = parallelPendingByEnv.removeValue(forKey: environmentID) {
                    directSlot = promoted
                    return (clearDirectTimerLocked(), false)
                }
                directSlot = nil; return (clearDirectTimerLocked(), true)
            }
            return (nil, false)
        }
        cancelled?.cancel()
        if freedDirect { _ = setHubFailbackProbeAllowed(true) }
    }

    @discardableResult
    func removeMachine(_ environmentID: String) -> [EvictedSocket] {
        let (evicted, cancelled, freedDirect) = lock.withLock { () -> ([EvictedSocket], DispatchWorkItem?, Bool) in
            parallelPendingByEnv.removeValue(forKey: environmentID)
            var out: [EvictedSocket] = [], work: DispatchWorkItem?, freed = false
            if let h = homeSlot, h.environmentID == environmentID {
                homeSlot = nil
                out.append(EvictedSocket(role: .home, environmentID: h.environmentID, socketID: h.socketID, reason: .hostRemoved))
            }
            if let d = directSlot, d.environmentID == environmentID {
                directSlot = nil; work = clearDirectTimerLocked(); freed = true
                out.append(EvictedSocket(role: .direct, environmentID: d.environmentID, socketID: d.socketID, reason: .hostRemoved))
            }
            if homeEnvironmentID == environmentID { homeEnvironmentID = nil }
            if focusedEnvironmentID == environmentID { focusedEnvironmentID = nil }
            return (out, work, freed)
        }
        cancelled?.cancel()
        if freedDirect { _ = setHubFailbackProbeAllowed(true) }
        return evicted
    }

    @discardableResult
    func evaluateDueEvictions(nowMs: UInt64? = nil) -> EvictedSocket? {
        let now = nowMs ?? nowMsProvider()
        let r = lock.withLock { () -> (EvictedSocket?, DispatchWorkItem?, (DispatchWorkItem, UInt64)?) in
            guard let direct = directSlot, let timer = directTimerState, timer.socketID == direct.socketID else { return (nil, nil, nil) }
            if timer.reason == .idle {
                let effective = directLastActivityAtMs &+ timer.windowMs
                if now < effective {
                    let s = scheduleDirectCloseLocked(socketID: direct.socketID, reason: .idle, delayMs: effective - now, windowMs: timer.windowMs, nowMs: now, preserveLastActivity: true)
                    return (nil, s.0, s.1)
                }
            } else if now < timer.deadlineMs { return (nil, nil, nil) }
            let cancelled = clearDirectTimerLocked()
            directSlot = nil
            if focusedEnvironmentID == direct.environmentID { focusedEnvironmentID = nil }
            return (EvictedSocket(role: .direct, environmentID: direct.environmentID, socketID: direct.socketID, reason: timer.reason), cancelled, nil)
        }
        r.1?.cancel()
        if let rearm = r.2 { dispatchTimer(rearm.0, delayMs: rearm.1) }
        if r.0 != nil { _ = setHubFailbackProbeAllowed(true) }
        return r.0
    }

    private func clearDirectTimerLocked() -> DispatchWorkItem? {
        let prev = directTimerWorkItem; directTimerWorkItem = nil; directTimerState = nil; directTimerGeneration &+= 1; return prev
    }

    private func armDirectTimerLocked(nowMs: UInt64) -> (DispatchWorkItem?, (DispatchWorkItem, UInt64)?) {
        guard let direct = directSlot else { return (clearDirectTimerLocked(), nil) }
        if isBackgrounded { return scheduleDirectCloseLocked(socketID: direct.socketID, reason: .background, delayMs: backgroundCloseMs, windowMs: backgroundCloseMs, nowMs: nowMs, preserveLastActivity: false) }
        if let f = focusedEnvironmentID, f != direct.environmentID { return scheduleDirectCloseLocked(socketID: direct.socketID, reason: .switchGrace, delayMs: switchGraceMs, windowMs: switchGraceMs, nowMs: nowMs, preserveLastActivity: false) }
        let window = direct.routeKind == .lan ? lanIdleCloseMs : relayIdleCloseMs
        return scheduleDirectCloseLocked(socketID: direct.socketID, reason: .idle, delayMs: window, windowMs: window, nowMs: nowMs, preserveLastActivity: false)
    }

    private func scheduleDirectCloseLocked(socketID: String, reason: EvictionReason, delayMs: UInt64, windowMs: UInt64, nowMs: UInt64, preserveLastActivity: Bool) -> (DispatchWorkItem?, (DispatchWorkItem, UInt64)?) {
        let prev = directTimerWorkItem; directTimerGeneration &+= 1; let gen = directTimerGeneration
        if !preserveLastActivity { directLastActivityAtMs = nowMs }
        directTimerState = DirectTimerState(socketID: socketID, reason: reason, deadlineMs: nowMs &+ delayMs, windowMs: windowMs)
        let work = DispatchWorkItem { [weak self] in self?.handleTimerFired(generation: gen) }
        directTimerWorkItem = work
        return (prev, (work, delayMs))
    }

    private func dispatchTimer(_ item: DispatchWorkItem, delayMs: UInt64) {
        timerQueue.asyncAfter(deadline: .now() + .milliseconds(Int(min(delayMs, UInt64(Int.max / 1_000_000)))), execute: item)
    }

    private func handleTimerFired(generation: UInt64) {
        guard lock.withLock({ directTimerGeneration == generation }), let evicted = evaluateDueEvictions() else { return }
        lock.withLock { onTimerEviction }?(evicted)
    }
}

extension LiveGoatCoreClient {
    func ensureRustFFIBridgesAttached() {
        if let cursorBridge = bridge as? any NativeCardSyncCursorBridge, !frames.cardCursorStore.hasRustCursorBridge {
            frames.cardCursorStore.attachRustCursorBridge(cursorBridge)
        }
        if let supBridge = bridge as? any NativeSupervisorBridgeProtocol, !socketGovernor.hasSupervisorBridge {
            socketGovernor.attachSupervisorBridge(supBridge)
        }
    }

    /// Synchronizes paired machines into Rust `SupervisorHandle.applyCatalogSnapshot` and updates
    /// R-17D Hub failover candidates, anchoring `preferredHubID` to user preference (never clobbered
    /// by a temporary standby `activeMachineID` during failover).
    func syncHubFailoverCatalog(overrides: MachineDeviceOverridesSnapshot? = nil) {
        ensureRustFFIBridgesAttached()
        guard socketGovernor.hasSupervisorBridge else { return }
        let ov = overrides ?? machineStore.currentOverrides()
        let currentFailover = socketGovernor.hubFailoverState()
        let (hosts, preferred, candidates): ([NativeSupervisorHostSpec], String?, [NativeHubCandidate]) = lock.withLock {
            let eligibleOrder = machineOrder.filter { pairedMachines[$0] != nil && !ov.isDisabled($0) && !revokedEnvIDs.contains($0) }
            let pref: String? = {
                if let sel = ov.selectedHubID, eligibleOrder.contains(sel) { return sel }
                if currentFailover.failedOver, let priorPref = currentFailover.preferredHubID, eligibleOrder.contains(priorPref) { return priorPref }
                return machineStore.resolvePreferredHubID(among: eligibleOrder, activeMachineID: activeMachineID, overrides: ov)
            }()
            let specs = machineOrder.compactMap { envID -> NativeSupervisorHostSpec? in
                guard let rec = pairedMachines[envID] else { return nil }
                let enabled = !ov.isDisabled(envID) && !revokedEnvIDs.contains(envID)
                let route = ConnectionRouteKind(rawValue: rec.routeKindRaw) ?? .penRelay
                return NativeSupervisorHostSpec(
                    environmentID: envID, displayName: rec.displayName, isHub: envID == pref,
                    enabled: enabled, isDirectLAN: route == .directLAN || route == .tailscaleDirect
                )
            }
            let cands = eligibleOrder.map { NativeHubCandidate(environmentID: $0, desktopClass: true, standby: true) }
            return (specs, pref, cands)
        }
        _ = socketGovernor.syncCatalogAndFailoverCandidates(hosts: hosts, preferredHubID: preferred, candidates: candidates)
    }

    /// Applies an R-17D Hub failover or failback active-hub transition consistently across
    /// `socketGovernor`, `activeMachineID`, `bridge.syncSupervisorHomeHost`, and dialing.
    @discardableResult
    func promoteFailoverActiveHubIfNeeded(
        _ state: NativeHubFailoverState?,
        dialIfDisconnected: Bool = true,
        excludingDisconnectedEnvID: String? = nil
    ) -> Bool {
        guard let nextHub = state?.activeHubID else { return false }
        let overrides = machineStore.currentOverrides()
        let recordToDial: PersistedPairedMachineRecord? = lock.withLock {
            guard let rec = pairedMachines[nextHub], !overrides.isDisabled(nextHub), !revokedEnvIDs.contains(nextHub) else { return nil }
            return rec
        }
        guard let recordToDial else { return false }
        var changed = false
        if socketGovernor.currentHomeEnvironmentID != nextHub {
            applyGovernorEvictions(socketGovernor.setHomeEnvironmentID(nextHub))
            changed = true
        }
        let activeChanged = lock.withLock { () -> Bool in
            guard activeMachineID != nextHub else { return false }
            activeMachineID = nextHub
            workspaceStateGeneration &+= 1
            return true
        }
        let switchedHub = changed || activeChanged
        if switchedHub { bridge.syncSupervisorHomeHost(nextHub) }
        if dialIfDisconnected && switchedHub && nextHub != excludingDisconnectedEnvID && !isEffectivelyBackgrounded() {
            let needsDial = lock.withLock { socketIDByEnv[nextHub] == nil && pendingSocketIDByEnv[nextHub] == nil }
            if needsDial { _ = try? connectMachineSocket(recordToDial, demand: .homeOrExisting) }
        }
        return switchedHub
    }

    func governedHomeMachineForAutoConnect() -> [PersistedPairedMachineRecord] {
        ensureRustFFIBridgesAttached()
        let overrides = machineStore.currentOverrides()
        enforceDisabledOverrides(overrides.disabledEnvironmentIDs)
        syncHubFailoverCatalog(overrides: overrides)
        let resolvedHomeID: String? = lock.withLock {
            let eligible = machineOrder.filter { pairedMachines[$0] != nil && !overrides.isDisabled($0) && !revokedEnvIDs.contains($0) }
            if let selected = overrides.selectedHubID, eligible.contains(selected) { return selected }
            if let current = socketGovernor.currentHomeEnvironmentID, eligible.contains(current) { return current }
            return machineStore.resolvePreferredHubID(among: eligible, activeMachineID: activeMachineID, overrides: overrides)
        }
        updateHomeSelection(resolvedHomeID, overrides: overrides)
        guard let homeID = resolvedHomeID, let candidate: PersistedPairedMachineRecord = lock.withLock({
            guard let rec = pairedMachines[homeID], socketIDByEnv[homeID] == nil,
                  pendingSocketIDByEnv[homeID] == nil, reconnectWorkItemByEnv[homeID] == nil,
                  !revokedEnvIDs.contains(homeID) else { return nil }
            return rec
        }) else { return [] }
        return [machineStore.effectiveRecord(for: candidate, overrides: overrides)]
    }

    private func updateHomeSelection(_ nextHomeID: String?, overrides: MachineDeviceOverridesSnapshot) {
        if socketGovernor.currentHomeEnvironmentID != nextHomeID {
            applyGovernorEvictions(socketGovernor.setHomeEnvironmentID(nextHomeID))
            lock.withLock { activeMachineID = nextHomeID; workspaceStateGeneration &+= 1 }
            if let nextHomeID { bridge.syncSupervisorHomeHost(nextHomeID) }
        } else if nextHomeID == nil {
            lock.withLock {
                if let active = activeMachineID, overrides.isDisabled(active) || revokedEnvIDs.contains(active) {
                    activeMachineID = nil; workspaceStateGeneration &+= 1
                }
            }
        }
    }

    func applyMachineDeviceOverrides(
        _ explicitOverrides: MachineDeviceOverridesSnapshot? = nil,
        changeKind: MachineDeviceOverridesChangeKind? = nil,
        affectedEnvironmentID: String? = nil
    ) {
        ensureRustFFIBridgesAttached()
        let overrides = explicitOverrides ?? machineStore.currentOverrides()
        enforceDisabledOverrides(overrides.disabledEnvironmentIDs)
        // A hub that was turned off is not waited for any more, also when no connection to it was open.
        if frames.catalog.isAwaitingSavedMachines { lock.withLock { workspaceStateGeneration &+= 1 } }
        syncHubFailoverCatalog(overrides: overrides)
        let nextHomeID: String? = lock.withLock {
            let eligible = machineOrder.filter { pairedMachines[$0] != nil && !overrides.isDisabled($0) && !revokedEnvIDs.contains($0) }
            return machineStore.resolvePreferredHubID(among: eligible, activeMachineID: activeMachineID, overrides: overrides)
        }
        updateHomeSelection(nextHomeID, overrides: overrides)
        if changeKind == .selectedHub {
            machineStore.saveActiveMachineID(nextHomeID)
        }
        if changeKind == .directAddresses, let targetEnv = affectedEnvironmentID, !overrides.isDisabled(targetEnv) {
            let redial: (PersistedPairedMachineRecord, [(String, Bool)], LiveMobileSocketGovernor.Demand)? = lock.withLock {
                guard let rec = pairedMachines[targetEnv], !revokedEnvIDs.contains(targetEnv) else { return nil }
                var socks: [(String, Bool)] = []
                if let a = socketIDByEnv.removeValue(forKey: targetEnv) { recordSupersededSocketLocked(environmentID: targetEnv, socketID: a); socks.append((a, true)) }
                if let p = pendingSocketIDByEnv.removeValue(forKey: targetEnv) { recordSupersededSocketLocked(environmentID: targetEnv, socketID: p); socks.append((p, false)) }
                if let i = interruptedSocketIDByEnv.removeValue(forKey: targetEnv) { recordSupersededSocketLocked(environmentID: targetEnv, socketID: i) }
                guard !socks.isEmpty else { return nil }
                subscribedThreadsByEnv.removeValue(forKey: targetEnv); lastDrainedSocketIDByEnv.removeValue(forKey: targetEnv)
                reconnectWorkItemByEnv.removeValue(forKey: targetEnv)?.cancel(); reconnectTokenByEnv.removeValue(forKey: targetEnv)
                connectionStatusByEnv[targetEnv] = .offline; invalidateOfflineShellSummaryLocked(); workspaceStateGeneration &+= 1
                return (rec, socks, targetEnv == nextHomeID ? .homeOrExisting : .explicitDirect)
            }
            if let (rec, socks, demand) = redial {
                for (sockID, wasActive) in socks {
                    socketGovernor.releaseSocket(environmentID: targetEnv, socketID: sockID)
                    bridge.closeManagedSocket(socketID: sockID, reason: "direct-addresses-changed")
                    performSocketClosedTeardown(environmentID: targetEnv, socketID: sockID, wasActive: wasActive, closeCode: nil, isRevoked: false)
                }
                _ = try? connectMachineSocket(rec, demand: demand)
            }
        }
        if let nextHomeID, let homeRecord: PersistedPairedMachineRecord = lock.withLock({
            guard let rec = pairedMachines[nextHomeID], socketIDByEnv[nextHomeID] == nil,
                  pendingSocketIDByEnv[nextHomeID] == nil, !revokedEnvIDs.contains(nextHomeID) else { return nil }
            reconnectWorkItemByEnv.removeValue(forKey: nextHomeID)?.cancel(); reconnectTokenByEnv.removeValue(forKey: nextHomeID)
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
                if let s = socketIDByEnv.removeValue(forKey: envID) {
                    recordSupersededSocketLocked(environmentID: envID, socketID: s)
                    subscribedThreadsByEnv.removeValue(forKey: envID); lastDrainedSocketIDByEnv.removeValue(forKey: envID)
                    extra.append((s, envID, true))
                }
                if let p = pendingSocketIDByEnv.removeValue(forKey: envID) { recordSupersededSocketLocked(environmentID: envID, socketID: p); extra.append((p, envID, false)) }
                if let i = interruptedSocketIDByEnv.removeValue(forKey: envID) { recordSupersededSocketLocked(environmentID: envID, socketID: i) }
                reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: envID); reconnectAttemptByEnv.removeValue(forKey: envID)
                if pairedMachines[envID] != nil { connectionStatusByEnv[envID] = .offline }
            }
            if !extra.isEmpty { invalidateOfflineShellSummaryLocked(); workspaceStateGeneration &+= 1 }
        }
        for e in extra {
            bridge.closeManagedSocket(socketID: e.socketID, reason: LiveMobileSocketGovernor.EvictionReason.hostDisabled.rawValue)
            bridge.syncSupervisorDisconnectHost(e.envID)
            performSocketClosedTeardown(environmentID: e.envID, socketID: e.socketID, wasActive: e.wasActive, closeCode: nil, isRevoked: false)
        }
    }

    func connectMachineSocket(_ machine: PersistedPairedMachineRecord, demand: LiveMobileSocketGovernor.Demand) throws {
        ensureRustFFIBridgesAttached()
        let overrides = machineStore.currentOverrides()
        enforceDisabledOverrides(overrides.disabledEnvironmentIDs)
        guard !overrides.isDisabled(machine.environmentID),
              let demand = demandAfterDataCap(environmentID: machine.environmentID, demand: demand) else { return }
        let effective = machineStore.effectiveRecord(for: machine, overrides: overrides)
        if MobileWireRoutingBridge.isValidHostEnvironmentID(effective.environmentID) {
            frames.catalog.recordLocalNodeID(effective.environmentID, forTransport: effective.environmentID)
        }
        frames.memory.clear(effective.environmentID)
        let phoneIdentity = try LiveGoatCoreClientPairing.loadPhoneIdentity(for: effective, bridge: bridge, store: machineStore)
        let (previousGen, gen) = lock.withLock { () -> (UInt64, UInt64) in
            let prev = socketGenerationByEnv[effective.environmentID] ?? 0
            socketGenerationByEnv[effective.environmentID] = prev + 1
            return (prev, prev + 1)
        }
        let req = LiveGoatCoreClientPairing.openSocketRequest(
            for: effective, generation: gen, localNoiseKeyB64: phoneIdentity.noiseKeyB64,
            compiledRelays: MobileWireRoutingBridge.resolvePenRelays(relays: effective.relays, directEndpoints: effective.direct, defaultRelays: bridge.compiledRelays())
        )
        let routeKind = LiveMobileSocketGovernor.RouteKind.from(ConnectionRouteKind(rawValue: effective.routeKindRaw) ?? .penRelay)
        switch socketGovernor.requestDial(environmentID: effective.environmentID, socketID: req.socketID, routeKind: routeKind, demand: demand) {
        case .denyOverCap, .denyDisabled:
            lock.withLock { reconnectWorkItemByEnv.removeValue(forKey: effective.environmentID)?.cancel(); reconnectTokenByEnv.removeValue(forKey: effective.environmentID) }
            return
        case .allow(_, let evicted):
            applyGovernorEvictions(evicted)
        }
        let replacedPending = lock.withLock { () -> String? in
            reconnectWorkItemByEnv.removeValue(forKey: machine.environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: machine.environmentID)
            let prev = pendingSocketIDByEnv[machine.environmentID]
            if let prev, prev != req.socketID { recordSupersededSocketLocked(environmentID: machine.environmentID, socketID: prev) }
            if let interrupted = interruptedSocketIDByEnv.removeValue(forKey: machine.environmentID), interrupted != req.socketID {
                recordSupersededSocketLocked(environmentID: machine.environmentID, socketID: interrupted)
            }
            supersededSocketIDsByEnv[machine.environmentID]?.removeAll { $0 == req.socketID }
            pendingSocketIDByEnv[machine.environmentID] = req.socketID
            connectionStatusByEnv[machine.environmentID] = .connecting
            subscribedThreadsByEnv.removeValue(forKey: machine.environmentID)
            workspaceStateGeneration &+= 1
            return prev == req.socketID ? nil : prev
        }
        recordPendingDialTimestamp(environmentID: machine.environmentID, socketID: req.socketID)
        if let replacedPending { _ = cancelSupersededPendingDial(socketID: replacedPending, generation: previousGen, reason: "superseded-pending") }
        socketKeys.note(socketID: req.socketID, noisePubB64: req.remoteNoisePubB64)
        do {
            try bridge.openManagedSocket(environmentID: machine.environmentID, request: req)
            armForegroundReconnectWatchdogIfNeeded()
        } catch {
            clearPendingDialTimestamp(environmentID: machine.environmentID)
            let wasGoverned = socketGovernor.shouldAutoReconnect(environmentID: machine.environmentID)
            socketGovernor.releaseSocket(environmentID: machine.environmentID, socketID: req.socketID)
            let shouldRetry = lock.withLock { () -> Bool in
                if pendingSocketIDByEnv[machine.environmentID] == req.socketID { pendingSocketIDByEnv.removeValue(forKey: machine.environmentID); recordSupersededSocketLocked(environmentID: machine.environmentID, socketID: req.socketID) }
                connectionStatusByEnv[machine.environmentID] = .offline
                workspaceStateGeneration &+= 1
                return wasGoverned && pairedMachines[machine.environmentID] != nil && !revokedEnvIDs.contains(machine.environmentID)
            }
            notifyWorkspaceChanged()
            if shouldRetry {
                scheduleReconnectBackoff(for: machine.environmentID)
                armForegroundReconnectWatchdogIfNeeded()
            }
            throw error
        }
    }
}

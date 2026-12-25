import Foundation

/// What a connection to one machine does right now, in the words of the Rust supervisor (`FfiLinkPhase`).
public enum NativeLinkPhase: String, Sendable, Equatable { case connected, syncing, probing, reconnecting, degraded, suspended, offline }

/// One step in the life of a socket (`FfiLinkObservation`).
public enum NativeLinkObservation: Sendable, Equatable {
    case connecting
    case connected(isRelay: Bool, rttMs: UInt64?)
    case probeSent
    /// Without a time when something else used the link meanwhile: how long that took says nothing about the link.
    case answered(rttMs: UInt64?)
    case closed(closeCode: UInt16, retryAtMs: UInt64?)
    /// Nobody wants the machine connected any more. It is about the machine, whatever socket it names. A dial that is given up while
    /// another socket stays, or follows, is `closed`.
    case stopped
}

/// The connection to one machine (`FfiLinkHealth`), as far as the phone acts on it. Moments are milliseconds since 1970.
public struct NativeLinkHealth: Sendable, Equatable {
    public var environmentID: String
    public var phase: NativeLinkPhase
    public var smoothedRttMs: UInt64?
    public var phaseElapsedMs: UInt64
    /// No dial leaves before this moment.
    public var dialBlockedUntilMs: UInt64?
    /// Only this allows the words "slow connection".
    public var showSlowNotice: Bool

    public init(
        environmentID: String, phase: NativeLinkPhase, smoothedRttMs: UInt64? = nil, phaseElapsedMs: UInt64 = 0,
        dialBlockedUntilMs: UInt64? = nil, showSlowNotice: Bool = false
    ) {
        self.environmentID = environmentID
        self.phase = phase
        self.smoothedRttMs = smoothedRttMs
        self.phaseElapsedMs = phaseElapsedMs
        self.dialBlockedUntilMs = dialBlockedUntilMs
        self.showSlowNotice = showSlowNotice
    }
}

/// What Pen measures on one socket (`FfiPenSocketLinkHealth`), as far as the phone acts on it.
public struct NativePenSocketLinkHealth: Sendable, Equatable {
    /// How long no byte arrived, parts of a large frame included.
    public let idleMs: UInt64
    /// Bytes of an upload still wait to leave.
    public let uplinkBusy: Bool

    public init(idleMs: UInt64, uplinkBusy: Bool) {
        self.idleMs = idleMs
        self.uplinkBusy = uplinkBusy
    }
}

/// The link health calls of the Rust core. A core that does not have them yet answers nil or false, and the phone's own
/// `LiveLinkMonitor` decides instead.
public protocol NativeLinkHealthBridge: AnyObject, Sendable {
    /// False while the linked Rust core has no link health.
    var hasCoreLinkHealth: Bool { get }
    func setForegroundKeepaliveEnabled(_ enabled: Bool, nowMs: UInt64)
    func setParallelReplacementEnabled(_ enabled: Bool, nowMs: UInt64)
    func onForegroundWake(nowMs: UInt64)
    func onNetworkPathChange(nowMs: UInt64)
    func onInboundProgress(environmentID: String, socketID: String, idleMs: UInt64, uplinkBusy: Bool, nowMs: UInt64)
    func onKeepalivePong(environmentID: String, socketID: String, nowMs: UInt64)
    func setHostSyncing(environmentID: String, syncing: Bool, nowMs: UInt64)
    func reportLinkObservation(environmentID: String, socketID: String, observation: NativeLinkObservation, nowMs: UInt64)
    func linkHealth(environmentID: String, nowMs: UInt64) -> NativeLinkHealth?
    func nextDeadlineMs(nowMs: UInt64) -> UInt64?
    /// The sockets the governor wants asked for a sign of life since the last call.
    func takeDueProbes() -> [(environmentID: String, socketID: String)]

    func socketLinkHealth(socketID: String) -> NativePenSocketLinkHealth?
    func isClientPingGranted(socketID: String) -> Bool
    /// The number of the ping, which its `client_pong` repeats; nil when none left.
    func sendClientPing(socketID: String) -> UInt32?
    /// Retires only the tunnels of the path that is gone. False when the core cannot tell them apart.
    func penRetireStaleTunnels() -> Bool
}

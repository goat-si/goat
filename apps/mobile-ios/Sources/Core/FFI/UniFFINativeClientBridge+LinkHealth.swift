import Foundation

#if canImport(GoatClientCore)
import GoatClientCore

// The Rust core gets its link health calls while this app is already built against the core before them. Each call therefore has a
// stand-in below. Swift prefers the core's own function over a disfavored one, so the first build against a core that has the call
// uses it, without a flag to set. Against an older core the stand-in throws, and `LiveLinkMonitor` decides.

private struct LinkHealthNotInCore: Error {}

private enum LinkStandIn {
    enum Phase { case connected, syncing, probing, reconnecting, degraded, suspended, offline }
    enum Observation {
        case connecting, connected(routeKind: FfiSupervisorRouteKind, rttMs: UInt64?), probeSent, answered(rttMs: UInt64)
        case closed(closeCode: UInt16, retryAtMs: UInt64?), stopped
    }
    struct Health {
        let phase: Phase, smoothedRttMs: UInt64?, phaseElapsedMs: UInt64, dialBlockedUntilMs: UInt64?, showSlowNotice: Bool
    }
    struct SocketHealth { let idleMs: UInt64, uplinkBusy: Bool }
    struct Done {}
}

private protocol SupervisorLinkStandIn {}
extension SupervisorHandle: SupervisorLinkStandIn {}

private extension SupervisorLinkStandIn {
    @_disfavoredOverload func setForegroundKeepaliveEnabled(enabled: Bool, nowMs: UInt64) throws { throw LinkHealthNotInCore() }
    @_disfavoredOverload func setParallelReplacementEnabled(enabled: Bool, nowMs: UInt64) throws { throw LinkHealthNotInCore() }
    @_disfavoredOverload func onForegroundWake(nowMs: UInt64) throws -> LinkStandIn.Done { throw LinkHealthNotInCore() }
    @_disfavoredOverload func onNetworkPathChange(nowMs: UInt64) throws -> LinkStandIn.Done { throw LinkHealthNotInCore() }
    @_disfavoredOverload func onInboundProgress(
        environmentId: String, socketId: String, idleMs: UInt64, uplinkBusy: Bool, nowMs: UInt64
    ) throws -> LinkStandIn.Done { throw LinkHealthNotInCore() }
    @_disfavoredOverload func onKeepalivePong(environmentId: String, socketId: String, nowMs: UInt64) throws -> LinkStandIn.Done {
        throw LinkHealthNotInCore()
    }
    @_disfavoredOverload func setHostSyncing(environmentId: String, syncing: Bool, nowMs: UInt64) throws { throw LinkHealthNotInCore() }
    @_disfavoredOverload func reportLinkObservation(
        environmentId: String, socketId: String, observation: LinkStandIn.Observation, nowMs: UInt64
    ) throws -> LinkStandIn.Health { throw LinkHealthNotInCore() }
    @_disfavoredOverload func linkHealth(environmentId: String, nowMs: UInt64) throws -> LinkStandIn.Health { throw LinkHealthNotInCore() }
    @_disfavoredOverload func nextDeadlineMs(nowMs: UInt64) throws -> UInt64? { throw LinkHealthNotInCore() }
}

private protocol PenLinkStandIn {}
extension PenTransportManager: PenLinkStandIn {}

private extension PenLinkStandIn {
    @_disfavoredOverload func socketLinkHealth(socketId: String) throws -> LinkStandIn.SocketHealth? { throw LinkHealthNotInCore() }
    @_disfavoredOverload func offerTransportCapabilitiesWithPing(
        socketId: String, reqId: String, includeZstd: Bool, includeSchemaBinary: Bool, includeTerminalBinary: Bool, includeClientPing: Bool
    ) throws { throw LinkHealthNotInCore() }
    @_disfavoredOverload func isClientPingGranted(socketId: String) throws -> Bool { throw LinkHealthNotInCore() }
    @_disfavoredOverload func sendClientPing(socketId: String) throws -> UInt32 { throw LinkHealthNotInCore() }
}

@_disfavoredOverload private func penRetireStaleTunnels() throws -> LinkStandIn.Done { throw LinkHealthNotInCore() }
/// Outside the bridge, whose own function of that name would hide the core's.
private func retireStaleTunnelsInCore() throws { _ = try penRetireStaleTunnels() }

/// The core chooses the width of its numbers and whether one is optional.
private func ffi<T: BinaryInteger>(_ value: UInt64?) -> T? { value.map { T(clamping: $0) } }
private func ffi<T: BinaryInteger>(_ value: UInt64?) -> T { T(clamping: value ?? 0) }
private func wide<T: BinaryInteger>(_ value: T?) -> UInt64? { value.map { UInt64(clamping: $0) } }

extension UniFFINativeClientBridge: NativeLinkHealthBridge {
    @discardableResult
    private func supervised<T>(_ call: (SupervisorHandle) throws -> T) -> T? {
        do { return try call(handle.supervisor()) } catch is LinkHealthNotInCore { return nil } catch {
            GoatCoreLog.warning("Link health call failed: \(error)")
            return nil
        }
    }

    public var hasCoreLinkHealth: Bool {
        do { _ = try handle.supervisor().nextDeadlineMs(nowMs: Self.nowMs()) } catch is LinkHealthNotInCore { return false } catch {}
        return true
    }

    public func setForegroundKeepaliveEnabled(_ enabled: Bool, nowMs: UInt64) {
        supervised { try $0.setForegroundKeepaliveEnabled(enabled: enabled, nowMs: nowMs) }
    }

    public func setParallelReplacementEnabled(_ enabled: Bool, nowMs: UInt64) {
        supervised { try $0.setParallelReplacementEnabled(enabled: enabled, nowMs: nowMs) }
    }

    public func onForegroundWake(nowMs: UInt64) { supervised { _ = try $0.onForegroundWake(nowMs: nowMs) } }
    public func onNetworkPathChange(nowMs: UInt64) { supervised { _ = try $0.onNetworkPathChange(nowMs: nowMs) } }

    public func onInboundProgress(environmentID: String, socketID: String, idleMs: UInt64, uplinkBusy: Bool, nowMs: UInt64) {
        supervised {
            _ = try $0.onInboundProgress(environmentId: environmentID, socketId: socketID, idleMs: idleMs, uplinkBusy: uplinkBusy, nowMs: nowMs)
        }
    }

    public func onKeepalivePong(environmentID: String, socketID: String, nowMs: UInt64) {
        supervised { _ = try $0.onKeepalivePong(environmentId: environmentID, socketId: socketID, nowMs: nowMs) }
    }

    public func setHostSyncing(environmentID: String, syncing: Bool, nowMs: UInt64) {
        supervised { try $0.setHostSyncing(environmentId: environmentID, syncing: syncing, nowMs: nowMs) }
    }

    public func reportLinkObservation(environmentID: String, socketID: String, observation: NativeLinkObservation, nowMs: UInt64) {
        supervised { supervisor in
            switch observation {
            case .connecting:
                _ = try supervisor.reportLinkObservation(environmentId: environmentID, socketId: socketID, observation: .connecting, nowMs: nowMs)
            case .connected(let isRelay, let rttMs):
                let route: FfiSupervisorRouteKind = isRelay ? .penRelay : .directLan
                _ = try supervisor.reportLinkObservation(
                    environmentId: environmentID, socketId: socketID, observation: .connected(routeKind: route, rttMs: ffi(rttMs)), nowMs: nowMs
                )
            case .probeSent:
                _ = try supervisor.reportLinkObservation(environmentId: environmentID, socketId: socketID, observation: .probeSent, nowMs: nowMs)
            case .answered(let rttMs):
                _ = try supervisor.reportLinkObservation(
                    environmentId: environmentID, socketId: socketID, observation: .answered(rttMs: ffi(rttMs)), nowMs: nowMs
                )
            case .closed(let closeCode, let retryAtMs):
                _ = try supervisor.reportLinkObservation(
                    environmentId: environmentID, socketId: socketID,
                    observation: .closed(closeCode: ffi(UInt64(closeCode)), retryAtMs: ffi(retryAtMs)), nowMs: nowMs
                )
            case .stopped:
                _ = try supervisor.reportLinkObservation(environmentId: environmentID, socketId: socketID, observation: .stopped, nowMs: nowMs)
            }
        }
    }

    public func linkHealth(environmentID: String, nowMs: UInt64) -> NativeLinkHealth? {
        supervised { supervisor -> NativeLinkHealth in
            let health = try supervisor.linkHealth(environmentId: environmentID, nowMs: nowMs)
            let phase: NativeLinkPhase = switch health.phase {
            case .connected: .connected
            case .syncing: .syncing
            case .probing: .probing
            case .reconnecting: .reconnecting
            case .degraded: .degraded
            case .suspended: .suspended
            case .offline: .offline
            }
            return NativeLinkHealth(
                environmentID: environmentID, phase: phase, smoothedRttMs: wide(health.smoothedRttMs), phaseElapsedMs: wide(health.phaseElapsedMs) ?? 0,
                dialBlockedUntilMs: wide(health.dialBlockedUntilMs), showSlowNotice: health.showSlowNotice
            )
        }
    }

    public func nextDeadlineMs(nowMs: UInt64) -> UInt64? {
        supervised { supervisor -> UInt64? in
            let deadline = try supervisor.nextDeadlineMs(nowMs: nowMs)
            return deadline
        } ?? nil
    }

    /// Everything else in the queue is a dial or a close, and this client does both itself.
    public func takeDueProbes() -> [(environmentID: String, socketID: String)] {
        ((try? handle.supervisor().takeCommands()) ?? []).compactMap { command in
            switch command {
            case .sendKeepalivePing(let environmentID, let socketID), .probeSocket(let environmentID, let socketID): (environmentID, socketID)
            case .closeSocket(let environmentID, let socketID, let reason) where reason == .keepaliveTimeout: (environmentID, socketID)
            default: nil
            }
        }
    }

    public func socketLinkHealth(socketID: String) -> NativePenSocketLinkHealth? {
        let health = try? handle.penTransport().socketLinkHealth(socketId: socketID)
        return health.map { NativePenSocketLinkHealth(idleMs: $0.idleMs, uplinkBusy: $0.uplinkBusy) }
    }

    /// The host accepts one offer per socket. A core that offers by itself when the socket opens refuses this one.
    func offerClientPing(socketID: String, generation: UInt64) {
        do {
            try handle.penTransport().offerTransportCapabilitiesWithPing(
                socketId: socketID, reqId: "ios-\(generation)", includeZstd: true, includeSchemaBinary: includeSchemaBinary,
                includeTerminalBinary: false, includeClientPing: true
            )
        } catch is LinkHealthNotInCore {} catch {
            GoatCoreLog.info("client-ping/1 was not offered again socketId=\(socketID): \(error)")
        }
    }

    public func isClientPingGranted(socketID: String) -> Bool { (try? handle.penTransport().isClientPingGranted(socketId: socketID)) ?? false }
    public func sendClientPing(socketID: String) -> UInt32? { try? handle.penTransport().sendClientPing(socketId: socketID) }

    public func penRetireStaleTunnels() -> Bool {
        do { try retireStaleTunnelsInCore() } catch { return false }
        return true
    }
}
#else
extension UniFFINativeClientBridge: NativeLinkHealthBridge {
    public var hasCoreLinkHealth: Bool { false }
    public func setForegroundKeepaliveEnabled(_ enabled: Bool, nowMs: UInt64) {}
    public func setParallelReplacementEnabled(_ enabled: Bool, nowMs: UInt64) {}
    public func onForegroundWake(nowMs: UInt64) {}
    public func onNetworkPathChange(nowMs: UInt64) {}
    public func onInboundProgress(environmentID: String, socketID: String, idleMs: UInt64, uplinkBusy: Bool, nowMs: UInt64) {}
    public func onKeepalivePong(environmentID: String, socketID: String, nowMs: UInt64) {}
    public func setHostSyncing(environmentID: String, syncing: Bool, nowMs: UInt64) {}
    public func reportLinkObservation(environmentID: String, socketID: String, observation: NativeLinkObservation, nowMs: UInt64) {}
    public func linkHealth(environmentID: String, nowMs: UInt64) -> NativeLinkHealth? { nil }
    public func nextDeadlineMs(nowMs: UInt64) -> UInt64? { nil }
    public func takeDueProbes() -> [(environmentID: String, socketID: String)] { [] }
    public func socketLinkHealth(socketID: String) -> NativePenSocketLinkHealth? { nil }
    public func isClientPingGranted(socketID: String) -> Bool { false }
    public func sendClientPing(socketID: String) -> UInt32? { nil }
    public func penRetireStaleTunnels() -> Bool { false }
}
#endif

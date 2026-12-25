import Foundation

/// The phone's own view of each connection, by the rules of the Rust supervisor's link health. It decides while the linked core has no
/// link health, and it always keeps the time before which no dial may leave.
///
/// Nothing here calls out while the lock is held.
final class LiveLinkMonitor: @unchecked Sendable {
    /// A relay closes with this code once the account's monthly amount is used up.
    static let overCapCode: UInt16 = 4430
    /// GOAT on that machine no longer lists this phone. Other reasons for Pen's 4401 arrive here as 1006.
    static let unlistedCode: UInt16 = 4401
    static let overCapFloorMs: UInt64 = 60_000
    /// A connection that is being made again counts as slow after this long.
    static let slowReconnectMs: UInt64 = 3_000
    /// Answers that take this long on average make a connection slow, until they are well below it again.
    static let slowRttMs: UInt64 = 2_000
    static let normalRttMs: UInt64 = 1_200

    private struct Link {
        /// The socket that carries the machine. A replacement beside it is not noted until it takes over.
        var socketID: String?
        var connectedAtMs: UInt64 = 0
        var downSinceMs: UInt64?
        var probeSentAtMs: UInt64?
        var smoothedRttMs: UInt64?
        var answers = 0
        var isSlow = false
        var overCapUntilMs: UInt64?
        var isUnlisted = false
        /// What the host still sends to bring the phone up to date, and since when.
        var syncs: [String: UInt64] = [:]
        var uploads = 0
        /// How many syncs and uploads have begun.
        var workBegun: UInt64 = 0
    }

    private let lock = NSLock()
    private var links: [String: Link] = [:]
    private var cancelledDials: [String] = []

    // MARK: Steps

    /// Returns whether a sync ended because its socket is gone.
    @discardableResult
    func note(_ observation: NativeLinkObservation, environmentID: String, socketID: String, nowMs: UInt64) -> Bool {
        lock.withLock {
            var link = links[environmentID] ?? Link()
            let wasSyncing = !link.syncs.isEmpty
            switch observation {
            case .connecting:
                if link.socketID == nil { link.downSinceMs = link.downSinceMs ?? nowMs }
            case .connected:
                if link.socketID != socketID { (link.smoothedRttMs, link.answers, link.isSlow) = (nil, 0, false) }
                link.socketID = socketID
                link.connectedAtMs = nowMs
                (link.downSinceMs, link.probeSentAtMs, link.overCapUntilMs) = (nil, nil, nil)
                link.isUnlisted = false
            case .probeSent:
                if link.socketID == socketID { link.probeSentAtMs = link.probeSentAtMs ?? nowMs }
            case .answered(let rttMs):
                guard link.socketID == socketID else { break }
                link.probeSentAtMs = nil
                guard let rttMs else { break }
                let smoothed = link.smoothedRttMs.map { ($0 * 7 + rttMs) / 8 } ?? rttMs
                link.smoothedRttMs = smoothed
                link.answers += 1
                // One slow answer can be a page that was still arriving.
                link.isSlow = link.answers >= 2 && smoothed >= (link.isSlow ? Self.normalRttMs : Self.slowRttMs)
            case .closed(let closeCode, let retryAtMs):
                if closeCode == Self.overCapCode {
                    link.overCapUntilMs = max(link.overCapUntilMs ?? 0, retryAtMs ?? 0, nowMs + Self.overCapFloorMs)
                }
                if closeCode == Self.unlistedCode { link.isUnlisted = true }
                if link.socketID == socketID || link.socketID == nil {
                    link.downSinceMs = link.downSinceMs ?? nowMs
                    (link.socketID, link.probeSentAtMs) = (nil, nil)
                    link.syncs = [:]
                }
            case .stopped:
                guard link.socketID == socketID || link.socketID == nil else { break }
                (link.socketID, link.probeSentAtMs, link.downSinceMs) = (nil, nil, nil)
                link.syncs = [:]
            }
            links[environmentID] = link
            return wasSyncing && link.syncs.isEmpty
        }
    }

    func health(environmentID: String, nowMs: UInt64, isBackgrounded: Bool) -> NativeLinkHealth {
        let link = lock.withLock { links[environmentID] ?? Link() }
        let phase: NativeLinkPhase, since: UInt64
        if isBackgrounded {
            (phase, since) = (.suspended, nowMs)
        } else if link.socketID != nil {
            if let sent = link.probeSentAtMs { (phase, since) = (.probing, sent) }
            else if link.isSlow { (phase, since) = (.degraded, link.connectedAtMs) }
            else if let oldest = link.syncs.values.min() { (phase, since) = (.syncing, oldest) }
            else { (phase, since) = (.connected, link.connectedAtMs) }
        } else if let down = link.downSinceMs, !link.isUnlisted {
            (phase, since) = (.reconnecting, down)
        } else {
            (phase, since) = (.offline, nowMs)
        }
        let elapsed = nowMs > since ? nowMs - since : 0
        return NativeLinkHealth(
            environmentID: environmentID, phase: phase, smoothedRttMs: link.smoothedRttMs, phaseElapsedMs: elapsed,
            dialBlockedUntilMs: Self.blockedUntil(link, nowMs: nowMs),
            showSlowNotice: phase == .degraded || (phase == .reconnecting && elapsed >= Self.slowReconnectMs)
        )
    }

    // MARK: Dials

    private static func blockedUntil(_ link: Link, nowMs: UInt64) -> UInt64? {
        if link.isUnlisted { return .max }
        return link.overCapUntilMs.flatMap { $0 > nowMs ? $0 : nil }
    }

    /// The moment before which nothing may dial this machine; `.max` until a person asks again.
    func dialBlockedUntilMs(environmentID: String, nowMs: UInt64) -> UInt64? {
        lock.withLock { links[environmentID].flatMap { Self.blockedUntil($0, nowMs: nowMs) } }
    }

    /// A person asked for this machine, or paired it again. A used up relay amount stays used up.
    func forgetRefusal(environmentID: String) {
        lock.withLock {
            guard links[environmentID]?.isUnlisted == true else { return }
            links[environmentID]?.isUnlisted = false
        }
    }

    func forget(environmentID: String) { lock.withLock { _ = links.removeValue(forKey: environmentID) } }

    /// A dial that was given up can still report that it is connected.
    func noteCancelledDial(socketID: String) {
        lock.withLock {
            cancelledDials.append(socketID)
            if cancelledDials.count > 32 { cancelledDials.removeFirst() }
        }
    }

    func isCancelledDial(socketID: String) -> Bool { lock.withLock { cancelledDials.contains(socketID) } }

    // MARK: Work on the connection

    /// Returns whether the machine began, or ended, to send anything.
    func beginSync(environmentID: String, token: String, nowMs: UInt64) -> Bool {
        lock.withLock {
            let wasIdle = links[environmentID]?.syncs.isEmpty ?? true
            links[environmentID, default: Link()].syncs[token] = nowMs
            links[environmentID]?.workBegun &+= 1
            return wasIdle
        }
    }

    func endSync(environmentID: String, token: String) -> Bool {
        lock.withLock { links[environmentID]?.syncs.removeValue(forKey: token) != nil && links[environmentID]?.syncs.isEmpty == true }
    }

    func noteUpload(environmentID: String, begins: Bool) {
        lock.withLock {
            links[environmentID, default: Link()].uploads += begins ? 1 : -1
            if begins { links[environmentID]?.workBegun &+= 1 }
        }
    }

    /// Nil while a sync or an upload uses the link, and another number once one did. The same number twice means that none ran between.
    func quietMark(environmentID: String) -> UInt64? {
        lock.withLock {
            let link = links[environmentID] ?? Link()
            return link.syncs.isEmpty && link.uploads == 0 ? link.workBegun : nil
        }
    }

    func isUploading(environmentID: String) -> Bool { lock.withLock { (links[environmentID]?.uploads ?? 0) > 0 } }
}

/// One timer that a later one replaces.
final class LiveOneShotTimer: @unchecked Sendable {
    private let lock = NSLock()
    private var item: DispatchWorkItem?

    func arm(on queue: DispatchQueue, after delay: TimeInterval, _ work: @escaping @Sendable () -> Void) {
        let next = DispatchWorkItem(block: work)
        replace(with: next)
        queue.asyncAfter(deadline: .now() + delay, execute: next)
    }

    func cancel() { replace(with: nil) }

    private func replace(with next: DispatchWorkItem?) {
        lock.withLock { () -> DispatchWorkItem? in
            defer { item = next }
            return item
        }?.cancel()
    }
}

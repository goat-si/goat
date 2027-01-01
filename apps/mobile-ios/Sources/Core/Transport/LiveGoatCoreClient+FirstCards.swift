import Foundation

typealias HostSubscriptionRequest = (topic: String, paramsJSON: String?, cursor: String?)

/// The first cards request of every socket. It waits for the hello of its host, because a host with `zero_idle_bootstrap/1`
/// answers a request without its fields with every thread.
///
/// The hello and the change to connected arrive on two threads. Whoever takes the held request sends it, so it goes out once.
final class HeldFirstCards: @unchecked Sendable {
    struct Request { let cursor: String? }
    private struct Socket: Hashable { let environmentID: String, socketID: String }
    private enum State { case held(Request), sending, sent }

    /// As long as the host gives its own hello (`MESH_HELLO_WAIT_SECS`).
    static let defaultWaitNanoseconds: UInt64 = 10_000_000_000

    private let lock = NSLock()
    private var states: [Socket: State] = [:]
    private var waitNanoseconds = HeldFirstCards.defaultWaitNanoseconds

    var wait: UInt64 {
        get { lock.withLock { waitNanoseconds } }
        set { lock.withLock { waitNanoseconds = newValue } }
    }

    func hold(environmentID: String, socketID: String, cursor: String?) {
        lock.withLock {
            // Not every socket that is replaced is closed through `forget`.
            states = states.filter { socket, state in
                if case .held = state { return true }
                return socket.environmentID != environmentID
            }
            states[Socket(environmentID: environmentID, socketID: socketID)] = .held(Request(cursor: cursor))
        }
    }

    /// The held request of this socket, once. Whoever takes it sends it.
    func take(environmentID: String, socketID: String) -> Request? {
        let socket = Socket(environmentID: environmentID, socketID: socketID)
        return lock.withLock {
            guard case .held(let request) = states[socket] else { return nil }
            states[socket] = .sending
            return request
        }
    }

    func noteSent(environmentID: String, socketID: String) {
        let socket = Socket(environmentID: environmentID, socketID: socketID)
        lock.withLock { if case .sending = states[socket] { states[socket] = .sent } }
    }

    func isSent(environmentID: String, socketID: String) -> Bool {
        lock.withLock { if case .sent = states[Socket(environmentID: environmentID, socketID: socketID)] { true } else { false } }
    }

    func forget(environmentID: String, socketID: String) {
        lock.withLock { _ = states.removeValue(forKey: Socket(environmentID: environmentID, socketID: socketID)) }
    }
}

extension LiveGoatCoreClient {
    /// Keeps the cards request back until the hello, or until the wait is over. With a hello it goes out at once.
    func holdFirstCards(environmentID: String, socketID: String, cursor: String?) {
        heldFirstCards.hold(environmentID: environmentID, socketID: socketID, cursor: cursor)
        // Only now: a hello that came before this line found nothing to send and left it to this look.
        if frames.fleetPages.hasHello(from: socketID, environmentID: environmentID) {
            sendHeldFirstCards(environmentID: environmentID, socketID: socketID)
            return
        }
        let wait = heldFirstCards.wait
        Task.detached(priority: .utility) { [weak self] in
            try? await Task.sleep(nanoseconds: wait)
            guard let self else { return }
            guard self.isCurrentSocket(environmentID: environmentID, socketID: socketID) else {
                return self.heldFirstCards.forget(environmentID: environmentID, socketID: socketID)
            }
            guard self.sendHeldFirstCards(environmentID: environmentID, socketID: socketID) else { return }
            GoatCoreLog.warning("No hello in time env=\(environmentID) socketId=\(socketID); asked for cards without it")
        }
    }

    /// The host said what it can do. Sends the held request, or asks for more when that went out before. A socket that is just
    /// being taken over holds none yet, and one whose request is being sent looks for this hello itself.
    func requestCardsAfterHello(environmentID: String, socketID: String) {
        let socket = socketID.isEmpty ? (lock.withLock { socketIDByEnv[environmentID] } ?? "") : socketID
        if sendHeldFirstCards(environmentID: environmentID, socketID: socket) { return }
        if heldFirstCards.isSent(environmentID: environmentID, socketID: socket) {
            upgradeFirstCardsRequestIfNeeded(environmentID: environmentID, socketID: socket)
        }
    }

    /// Sends the held request with what the host has announced by now. False when this socket holds none.
    @discardableResult
    func sendHeldFirstCards(environmentID: String, socketID: String) -> Bool {
        guard let held = heldFirstCards.take(environmentID: environmentID, socketID: socketID) else { return false }
        let pages = frames.fleetPages
        guard let (page, isZeroIdle) = pages.claimFirstPage(environmentID: environmentID, socketID: socketID, upgradeSubID: nil) else { return true }
        if isZeroIdle { frames.groupsAndJobs.beginAnswer(environmentID: environmentID) }
        let homeID = socketGovernor.currentHomeEnvironmentID ?? lock.withLock { activeMachineID ?? machineOrder.first }
        let params = Self.cardsParamsJSON(includeRemote: homeID == nil || homeID == environmentID, firstPageJSON: page)
        let effectiveCursor = isZeroIdle ? nil : resolvedReconnectCardsCursor(for: environmentID, replayedCursor: held.cursor)
        dispatchWithRetries([("subscribe_cards", params, effectiveCursor)], environmentID: environmentID, socketID: socketID)
        heldFirstCards.noteSent(environmentID: environmentID, socketID: socketID)
        // A hello during the send was left to this look. For the page that was just asked for nothing goes out.
        if pages.hasHello(from: socketID, environmentID: environmentID) {
            upgradeFirstCardsRequestIfNeeded(environmentID: environmentID, socketID: socketID)
        }
        return true
    }

    func dispatchWithRetries(_ entries: [HostSubscriptionRequest], environmentID: String, socketID: String) {
        let failed = dispatchSubscriptionBatch(entries, environmentID: environmentID, socketID: socketID)
        guard !failed.isEmpty else { return }
        let delays = lock.withLock { subscriptionRetryDelaysNs }
        Task.detached(priority: .utility) { [weak self] in
            guard let self else { return }
            var remaining = failed
            for delayNs in delays {
                guard !remaining.isEmpty, self.isCurrentSocket(environmentID: environmentID, socketID: socketID) else { return }
                if delayNs > 0 { try? await Task.sleep(nanoseconds: delayNs) }
                guard self.isCurrentSocket(environmentID: environmentID, socketID: socketID) else { return }
                remaining = self.dispatchSubscriptionBatch(remaining, environmentID: environmentID, socketID: socketID)
            }
        }
    }
}

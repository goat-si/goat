import Foundation

typealias HostSubscriptionRequest = (topic: String, paramsJSON: String?, cursor: String?)

/// Cards requests that wait for the hello of their host. A host with `zero_idle_bootstrap/1` answers a request without its
/// fields with every thread, so the phone asks once it knows what the host can do.
final class HeldFirstCards: @unchecked Sendable {
    /// As long as the host gives its own hello (`MESH_HELLO_WAIT_SECS`).
    static let defaultWaitNanoseconds: UInt64 = 10_000_000_000

    private let lock = NSLock()
    private var heldByEnv: [String: (socketID: String, cursor: String?)] = [:]
    private var waitNanoseconds = HeldFirstCards.defaultWaitNanoseconds

    var wait: UInt64 {
        get { lock.withLock { waitNanoseconds } }
        set { lock.withLock { waitNanoseconds = newValue } }
    }

    func hold(environmentID: String, socketID: String, cursor: String?) {
        lock.withLock { heldByEnv[environmentID] = (socketID, cursor) }
    }

    /// The held request of this socket, once. Whoever takes it sends it.
    func take(environmentID: String, socketID: String) -> (socketID: String, cursor: String?)? {
        lock.withLock {
            guard let held = heldByEnv[environmentID], held.socketID == socketID else { return nil }
            heldByEnv[environmentID] = nil
            return held
        }
    }
}

extension LiveGoatCoreClient {
    /// Keeps the cards request back until the hello, or until the wait is over.
    func holdFirstCards(environmentID: String, socketID: String, cursor: String?) {
        heldFirstCards.hold(environmentID: environmentID, socketID: socketID, cursor: cursor)
        // The hello may have come between the look for it and this line.
        if frames.fleetPages.hasHello(from: socketID, environmentID: environmentID) {
            sendHeldFirstCards(environmentID: environmentID, socketID: socketID)
            return
        }
        let wait = heldFirstCards.wait
        Task.detached(priority: .utility) { [weak self] in
            try? await Task.sleep(nanoseconds: wait)
            guard let self, self.isCurrentSocket(environmentID: environmentID, socketID: socketID),
                  self.sendHeldFirstCards(environmentID: environmentID, socketID: socketID) else { return }
            GoatCoreLog.warning("No hello in time env=\(environmentID) socketId=\(socketID); asked for cards without it")
        }
    }

    /// Sends the held request with what the host has announced by now. False when this socket holds none.
    @discardableResult
    func sendHeldFirstCards(environmentID: String, socketID: String) -> Bool {
        guard let held = heldFirstCards.take(environmentID: environmentID, socketID: socketID) else { return false }
        let pages = frames.fleetPages, page = pages.firstPageJSON(for: environmentID)
        // The hello has already asked for the same page.
        guard pages.noteFirstPage(page, environmentID: environmentID, socketID: socketID) else { return true }
        // The id of an earlier connection would make the answer look like one of a replaced request.
        pages.setActiveLiveCardsSubID(nil, for: environmentID)
        _ = pages.noteFirstPage(page, environmentID: environmentID, socketID: socketID)
        let isZeroIdle = pages.supportsZeroIdle(for: environmentID)
        if isZeroIdle { frames.groupsAndJobs.beginAnswer(environmentID: environmentID) }
        let homeID = socketGovernor.currentHomeEnvironmentID ?? lock.withLock { activeMachineID ?? machineOrder.first }
        let params = Self.cardsParamsJSON(includeRemote: homeID == nil || homeID == environmentID, firstPageJSON: page)
        dispatchWithRetries([("subscribe_cards", params, isZeroIdle ? nil : held.cursor)], environmentID: environmentID, socketID: socketID)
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

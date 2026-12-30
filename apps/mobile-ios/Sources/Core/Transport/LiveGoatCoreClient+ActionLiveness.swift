import Foundation

/// iOS suspends the app with its connections open, and one that died meanwhile still looks open when an action from the Lock
/// Screen wakes the app. The action asks the computer for its status first and sends nothing until that exact question is answered.
extension LiveGoatCoreClient {
    /// The longest an action waits for a sign of life before it dials again.
    private static var longestActionProbe: Duration { .seconds(2) }

    private enum KeptSocket { case answered, silent, unproven }

    /// False when the action must not be sent. Without a connection it is true and the caller dials, which happens once: here
    /// only the connection that stayed silent is closed.
    func provesKeptSocket(environmentID: String, budget: Duration) async -> Bool {
        guard isEffectivelyBackgrounded() || ForegroundPresenceStore.shared.wasLaunchedInBackground,
              let socketID = lock.withLock({ socketIDByEnv[environmentID] }) else { return true }
        let subID = "probe-action-\(UUID().uuidString)"
        let answer = Task { await answersStatus(socketID: socketID, subID: subID) }
        let kept = await withTaskCancellationHandler {
            await askKeptSocket(environmentID: environmentID, socketID: socketID, budget: budget, answer: answer)
        } onCancel: { answer.cancel() }
        answer.cancel()
        endStatusProbe(environmentID: environmentID, socketID: socketID, subID: subID)
        guard kept == .silent else { return kept == .answered }
        if teardownLiveSocketForReconnect(environmentID: environmentID, socketID: socketID, reason: "action-probe-silent") {
            notifyWorkspaceChanged()
            resetPenPathsForRoaming(reason: "action-probe-silent")
        }
        return true
    }

    /// Frames that waited in the phone all arrive at once after a wake, so only a whole silent slice counts as dead. A connection
    /// that still delivers may be carrying the answer to another action.
    private func askKeptSocket(environmentID: String, socketID: String, budget: Duration, answer: Task<Bool, Never>) async -> KeptSocket {
        let state = connectionRecovery, deadline = ContinuousClock.now + budget, slice = min(Self.longestActionProbe, budget / 3)
        while true {
            let askedNs = DispatchTime.now().uptimeNanoseconds
            let isOver = await ThreadRefreshRace.finishes(within: slice) { _ = await answer.value }
            if Task.isCancelled { return .unproven }
            if isOver { return await answer.value ? .answered : .silent }
            guard state.heard(environmentID: environmentID, socketID: socketID, sinceNs: askedNs) else { return .silent }
            if ContinuousClock.now + slice > deadline { return .unproven }
        }
    }

    private func answersStatus(socketID: String, subID: String) async -> Bool {
        let state = connectionRecovery
        return await withTaskCancellationHandler {
            await withCheckedContinuation { waiter in
                state.addActionProbe(subID: subID, socketID: socketID, waiter: waiter)
                do {
                    if Task.isCancelled { throw CancellationError() }
                    try bridge.sendRawText(
                        socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(["type": "subscribe_host_status", "subId": subID])
                    )
                } catch {
                    state.endActionProbe(subID: subID, socketID: socketID, answered: false)
                }
            }
        } onCancel: {
            state.endActionProbe(subID: subID, socketID: socketID, answered: false)
        }
    }
}

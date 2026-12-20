import Foundation

/// Used by feature adapters only when an asynchronous operation is requested.
func mobileLiveClient(_ client: any GoatCoreClientProtocol) async throws -> LiveGoatCoreClient {
    try Task.checkCancellation()
    if let live = client as? LiveGoatCoreClient { return live }
    if let gated = client as? CutoverGatedGoatCoreClient {
        try await gated.ensureCutoverAllowed(operation: "using live mobile services")
        return try await mobileLiveClient(gated.underlying)
    }
    if let deferred = client as? DeferredLiveGoatCoreClient,
       let live = deferred.resolveForPenPairing() as? LiveGoatCoreClient { return live }
    throw GoatCoreError.coreBindingNotAttached(operation: "live mobile services")
}

extension LiveGoatCoreClient {
    func accountPhones(_ id: String, socket: String) async throws -> [SettingsMeshDevice] {
        if frames.botSettings.snapshot(for: id).phones == nil {
            try bridge.subscribeTopic(socketID: socket, environmentID: id, topic: "subscribe_phones", paramsJSON: nil, cursor: nil)
            _ = await frames.botSettings.waitForPhones(environmentID: id,
                timeoutNanoseconds: botSettingsHostStatusWaitTimeoutNanoseconds,
                isStillConnected: { [weak self] in (try? self?.requireAttachedSocket(for: id)) == socket })
        }
        try Task.checkCancellation()
        let snapshot = frames.botSettings.snapshot(for: id)
        guard try requireAttachedSocket(for: id) == socket, snapshot.canManageAccount, let phones = snapshot.phones else {
            throw GoatCoreError.rpcFailure(message: "Could not load paired phones.")
        }
        return phones
    }
}

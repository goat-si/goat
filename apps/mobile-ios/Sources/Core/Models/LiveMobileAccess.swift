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
    /// Returns any paired phone rows already observed on this socket without issuing
    /// `subscribe_phones`, which `phone_policy.rs:709-710` restricts to `LocalUiOnly` (`P1-27`).
    func accountPhones(_ id: String, socket: String) async throws -> [SettingsMeshDevice] {
        try Task.checkCancellation()
        let snapshot = frames.botSettings.snapshot(for: id)
        guard try requireAttachedSocket(for: id) == socket, snapshot.canManageAccount else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Refresh Account on an owner-paired computer."))
        }
        return snapshot.phones ?? []
    }
}

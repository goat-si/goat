import Foundation

/// remote_vault for one request of a thread. It goes to the host this phone is connected to, which passes it on to the
/// thread's machine or, when the item is in its own Vault, sends the item itself.
extension LiveGoatCoreClient: RemoteVaultClient {
    func locateRemoteVaultItems(threadID: String, requestID: String, origin: String) async throws -> [RemoteVaultItem] {
        guard let raw = try await remoteVault(threadID: threadID, requestID: requestID, action: ["type": "locate"], timeoutMs: 12_000) else { return [] }
        return RemoteVaultItem.parse(LiveGoatCoreClientProjections.parseJSONObject(raw), origin: origin)
    }

    func useRemoteVault(threadID: String, requestID: String, action: RemoteVaultAction) async throws {
        guard try await remoteVault(threadID: threadID, requestID: requestID, action: action.payload, timeoutMs: 45_000) != nil else {
            throw LiveStructuredRPCError(reason: "remote_outdated", message: "")
        }
    }

    /// Nil when the connected host does not take the command.
    private func remoteVault(threadID: String, requestID: String, action: [String: Any], timeoutMs: UInt64) async throws -> String? {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let environmentID = target.transportEnvironmentID
        let hubID = TerminalLauncherLogic.parseRemoteMachineKey(environmentID)?.environmentId ?? environmentID
        guard RemoteVaultHosts.shared.supports(hubID) else { return nil }
        var payload: [String: Any] = ["threadId": target.wireThreadID, "requestId": requestID, "action": action]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        return try await performCanonicalRPCWithStructuredError(
            environmentID: environmentID, method: "remote_vault", paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString, timeoutMs: timeoutMs
        ) ?? ""
    }
}

extension CutoverGatedGoatCoreClient: RemoteVaultClient {
    private func remoteVault() async throws -> any RemoteVaultClient {
        try await ensureCutoverAllowed(operation: "using a saved item of another machine")
        guard let client = underlying as? any RemoteVaultClient else { throw GoatCoreError.coreBindingNotAttached(operation: "remote vault") }
        return client
    }

    func locateRemoteVaultItems(threadID: String, requestID: String, origin: String) async throws -> [RemoteVaultItem] {
        try await remoteVault().locateRemoteVaultItems(threadID: threadID, requestID: requestID, origin: origin)
    }

    func useRemoteVault(threadID: String, requestID: String, action: RemoteVaultAction) async throws {
        try await remoteVault().useRemoteVault(threadID: threadID, requestID: requestID, action: action)
    }
}

extension DeferredLiveGoatCoreClient: RemoteVaultClient {
    private func remoteVault() throws -> any RemoteVaultClient {
        guard let client = resolveForPenPairing() as? any RemoteVaultClient else { throw GoatCoreError.coreBindingNotAttached(operation: "remote vault") }
        return client
    }

    func locateRemoteVaultItems(threadID: String, requestID: String, origin: String) async throws -> [RemoteVaultItem] {
        try await remoteVault().locateRemoteVaultItems(threadID: threadID, requestID: requestID, origin: origin)
    }

    func useRemoteVault(threadID: String, requestID: String, action: RemoteVaultAction) async throws {
        try await remoteVault().useRemoteVault(threadID: threadID, requestID: requestID, action: action)
    }
}

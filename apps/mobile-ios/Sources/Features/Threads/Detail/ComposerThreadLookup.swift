import Foundation

/// What the composer asks the thread's machine beyond the loaded snapshot.
public protocol ComposerThreadLookupProviding: Sendable {
    /// Provider status of the machine that runs the thread; nil when the phone is not paired with that machine.
    func watchComposerProviders(threadID: String, machineID: String?) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error>?
    /// The files the host holds for one queued input; nil when the input is not in the queue.
    func queuedInputAttachments(threadID: String, inputID: String) async throws -> [ComposerAttachmentItem]?
}

extension LiveGoatCoreClient: ComposerThreadLookupProviding {
    public func watchComposerProviders(
        threadID: String, machineID: String?
    ) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error>? {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        var environmentID = target.transportEnvironmentID
        if let node = target.remoteMachineNodeID {
            // The relaying machine's providers say nothing about this thread.
            let paired = frames.catalog.transportEnvironmentID(forLocalNodeID: node) ?? node
            guard lock.withLock({ pairedMachines[paired] != nil }) else { return nil }
            environmentID = paired
        }
        return try await subscribeProviderAccounts(environmentID: environmentID)
    }

    public func queuedInputAttachments(threadID: String, inputID: String) async throws -> [ComposerAttachmentItem]? {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "list_queued",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload), clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let state = (root["queueState"] as? [String: Any]) ?? root
        guard let inputs = state["queuedInputs"] as? [[String: Any]] else {
            throw GoatCoreError.rpcFailure(message: "The host did not return the queue.")
        }
        guard let input = inputs.first(where: { $0["inputId"] as? String == inputID }) else { return nil }
        return LiveGoatCoreClientProjections.decodeOutboxAttachments(input["attachments"])
    }
}

private extension GoatCoreClientForwarding {
    func composerLookup(_ operation: String) async throws -> any ComposerThreadLookupProviding {
        guard let lookup = try await forwardingTarget(operation: operation) as? any ComposerThreadLookupProviding else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return lookup
    }
}

extension CutoverGatedGoatCoreClient: ComposerThreadLookupProviding {
    public func watchComposerProviders(
        threadID: String, machineID: String?
    ) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error>? {
        try await composerLookup("watchComposerProviders").watchComposerProviders(threadID: threadID, machineID: machineID)
    }

    public func queuedInputAttachments(threadID: String, inputID: String) async throws -> [ComposerAttachmentItem]? {
        try await composerLookup("queuedInputAttachments").queuedInputAttachments(threadID: threadID, inputID: inputID)
    }
}

extension DeferredLiveGoatCoreClient: ComposerThreadLookupProviding {
    func watchComposerProviders(
        threadID: String, machineID: String?
    ) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error>? {
        try await composerLookup("watchComposerProviders").watchComposerProviders(threadID: threadID, machineID: machineID)
    }

    func queuedInputAttachments(threadID: String, inputID: String) async throws -> [ComposerAttachmentItem]? {
        try await composerLookup("queuedInputAttachments").queuedInputAttachments(threadID: threadID, inputID: inputID)
    }
}

import Foundation

extension LiveGoatCoreClient: SentAttachmentLoading {
    /// Fetch a sent attachment from its directly paired owner using a host-minted capability.
    public func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data {
        try Task.checkCancellation()
        let env = thread.environmentId
        if let scope = HostScopedThreadID.parse(thread.threadId), scope.environmentID != env {
            throw GoatCoreError.rpcFailure(message: "Thread belongs to a different computer.")
        }
        let rawThreadID = HostScopedThreadID.rawThreadID(from: thread.threadId)
        guard !env.isEmpty, !rawThreadID.isEmpty, !attachment.id.isEmpty,
              attachment.sizeBytes > 0, attachment.sizeBytes <= 50 * 1024 * 1024 else {
            throw GoatCoreError.rpcFailure(message: "Invalid attachment request.")
        }
        let (machine, socket) = try lock.withLock { () throws -> (PersistedPairedMachineRecord, String) in
            guard let machine = pairedMachines[env], let socket = socketIDByEnv[env], !revokedEnvIDs.contains(env) else {
                throw GoatCoreError.environmentOffline(environmentID: env)
            }
            return (machine, socket)
        }
        let permission = frames.botSettings.snapshot(for: env)
        guard permission.canOperate(connected: true) else {
            throw GoatCoreError.rpcFailure(message: "Attachment access is not permitted.")
        }
        // Relayed cards cannot be addressed via an unrelated paired host.
        let scoped = HostScopedThreadID.format(environmentID: env, threadID: rawThreadID)
        if let card = frames.threadList.lifecycleRecord(forScopedID: scoped), card.remoteMachineNodeID != nil {
            throw GoatCoreError.rpcFailure(message: "Connect directly to the attachment's computer.")
        }
        let params = LiveGoatCoreClientProjections.encodeJSON(
            GoatMcpAppWire.assetURLParams(threadID: rawThreadID, attachmentID: attachment.id)
        )
        let raw = try await performCanonicalRPC(environmentID: env, method: GoatMcpAppWire.assetURLMethod, paramsJSON: params)
        try Task.checkCancellation()
        guard let raw, let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let asset = root["assetUrl"] as? [String: Any], let path = asset["relativeUrl"] as? String,
              Self.isSentAttachmentAssetPath(path) else {
            throw GoatCoreError.rpcFailure(message: "Host returned an invalid attachment target.")
        }
        // Recheck pairing and permission after the await; never substitute another machine.
        guard lock.withLock({ pairedMachines[env] == machine && socketIDByEnv[env] == socket && !revokedEnvIDs.contains(env) }),
              frames.botSettings.snapshot(for: env).canOperate(connected: true) else {
            throw GoatCoreError.environmentOffline(environmentID: env)
        }
        let identity = try LiveGoatCoreClientPairing.loadPhoneIdentity(for: machine, bridge: bridge, store: machineStore)
        let req = PenHttpRequest(requestID: "pen-http-\(UUID().uuidString)", nodeID: machine.nodeID,
            remoteNoisePubB64: machine.remoteNoisePubB64, localNoiseKeyB64: identity.noiseKeyB64,
            relays: machine.relays.isEmpty ? bridge.compiledRelays() : machine.relays,
            direct: machine.direct, path: path)
        let response = try await bridge.penHttpFetchData(request: req, maxBytes: UInt64(attachment.sizeBytes))
        try Task.checkCancellation()
        guard lock.withLock({ pairedMachines[env] == machine && socketIDByEnv[env] == socket && !revokedEnvIDs.contains(env) }),
              frames.botSettings.snapshot(for: env).canOperate(connected: true) else {
            throw GoatCoreError.environmentOffline(environmentID: env)
        }
        guard (200..<300).contains(response.status), response.data.count == attachment.sizeBytes else {
            throw GoatCoreError.rpcFailure(message: "Could not load attachment (HTTP \(response.status)).")
        }
        return response.data
    }

    static func isSentAttachmentAssetPath(_ path: String) -> Bool {
        guard path.hasPrefix("/api/assets/"), !path.contains("\\"), !path.contains("?"), !path.contains("#"),
              !path.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else { return false }
        let parts = path.dropFirst("/api/assets/".count).split(separator: "/", omittingEmptySubsequences: false)
        guard parts.count == 2, !parts[0].isEmpty, parts[0].count <= 128, !parts[1].isEmpty else { return false }
        return parts.allSatisfy { part in
            guard let decoded = String(part).removingPercentEncoding, decoded != ".", decoded != ".." else { return false }
            return !decoded.contains("/") && !decoded.contains("\\")
                && decoded.rangeOfCharacter(from: .controlCharacters) == nil
        }
    }
}

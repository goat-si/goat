import Foundation

struct LiveSentMediaTarget: Sendable {
    let transportEnvironmentID: String
    let threadEnvironmentID: String
    let rawThreadID: String
    let remoteMachine: RemoteMachineWireTarget?

    var remoteMachineWire: [String: Any]? {
        remoteMachine?.wireObject
    }
}

extension LiveGoatCoreClient: SentAttachmentLoading {
    static let maxSentAttachmentBytes: UInt64 = 50 * 1024 * 1024

    /// Resolves the transport host, thread owner environment, raw thread ID, and optional fleet `machine` ref
    /// for a thread (directly paired, fleet-relayed, or `goat2-remote:<nodeId>:<rawThreadId>`).
    func resolveSentMediaTarget(thread: GoatThreadRef) throws -> LiveSentMediaTarget {
        let env = thread.environmentId.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedThreadID = thread.threadId.trimmingCharacters(in: .whitespacesAndNewlines)
        if let card = frames.threadList.lifecycleRecord(forScopedID: trimmedThreadID) {
            let matchesEnv = env.isEmpty
                || card.transportEnvironmentID == env
                || card.remoteMachineNodeID == env
            if matchesEnv {
                if let remoteNode = card.remoteMachineNodeID {
                    let name = Self.sanitizedMediaMachineName(card.remoteMachineName ?? remoteNode, fallback: remoteNode)
                    return LiveSentMediaTarget(
                        transportEnvironmentID: card.transportEnvironmentID,
                        threadEnvironmentID: remoteNode,
                        rawThreadID: card.rawThreadID,
                        remoteMachine: RemoteMachineWireTarget(nodeID: remoteNode, name: name)
                    )
                }
                return LiveSentMediaTarget(
                    transportEnvironmentID: card.transportEnvironmentID,
                    threadEnvironmentID: card.transportEnvironmentID,
                    rawThreadID: card.rawThreadID,
                    remoteMachine: nil
                )
            }
        }
        if let scope = HostScopedThreadID.parse(trimmedThreadID), scope.environmentID != env {
            // Allow fleet-relayed threads where thread.environmentId is the remote node ID and scope is transport env (or vice versa).
            if let peer = frames.catalog.fleetPeer(nodeID: env), peer.transportEnvironmentID == scope.environmentID {
                let rawInner = Self.parseSentMediaRemotePrefix(scope.threadID)?.rawThreadID ?? scope.threadID
                let name = Self.sanitizedMediaMachineName(peer.label, fallback: peer.nodeID)
                return LiveSentMediaTarget(
                    transportEnvironmentID: peer.transportEnvironmentID,
                    threadEnvironmentID: peer.nodeID,
                    rawThreadID: rawInner,
                    remoteMachine: RemoteMachineWireTarget(nodeID: peer.nodeID, name: name)
                )
            }
            if let peer = frames.catalog.fleetPeer(nodeID: scope.environmentID), peer.transportEnvironmentID == env {
                let rawInner = Self.parseSentMediaRemotePrefix(scope.threadID)?.rawThreadID ?? scope.threadID
                let name = Self.sanitizedMediaMachineName(peer.label, fallback: peer.nodeID)
                return LiveSentMediaTarget(
                    transportEnvironmentID: peer.transportEnvironmentID,
                    threadEnvironmentID: peer.nodeID,
                    rawThreadID: rawInner,
                    remoteMachine: RemoteMachineWireTarget(nodeID: peer.nodeID, name: name)
                )
            }
            throw GoatCoreError.rpcFailure(message: "Thread belongs to a different computer.")
        }
        let rawThreadID = HostScopedThreadID.rawThreadID(from: trimmedThreadID)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !env.isEmpty, !rawThreadID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Invalid thread reference.")
        }
        return resolveSentMediaTarget(environmentID: env, rawThreadID: rawThreadID)
    }

    func resolveSentMediaTarget(scopedOrRawThreadID: String) throws -> LiveSentMediaTarget {
        let trimmed = scopedOrRawThreadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread ID cannot be empty.")
        }
        if let card = frames.threadList.lifecycleRecord(forScopedID: trimmed) {
            if let remoteNode = card.remoteMachineNodeID {
                let name = Self.sanitizedMediaMachineName(card.remoteMachineName ?? remoteNode, fallback: remoteNode)
                return LiveSentMediaTarget(
                    transportEnvironmentID: card.transportEnvironmentID,
                    threadEnvironmentID: remoteNode,
                    rawThreadID: card.rawThreadID,
                    remoteMachine: RemoteMachineWireTarget(nodeID: remoteNode, name: name)
                )
            }
            return LiveSentMediaTarget(
                transportEnvironmentID: card.transportEnvironmentID,
                threadEnvironmentID: card.transportEnvironmentID,
                rawThreadID: card.rawThreadID,
                remoteMachine: nil
            )
        }
        if let parsed = HostScopedThreadID.parse(trimmed) {
            return resolveSentMediaTarget(environmentID: parsed.environmentID, rawThreadID: parsed.threadID)
        }
        let (envID, rawID) = try resolveEnvironmentAndThread(scopedOrRawThreadID: trimmed)
        return resolveSentMediaTarget(environmentID: envID, rawThreadID: rawID)
    }

    private func resolveSentMediaTarget(environmentID env: String, rawThreadID: String) -> LiveSentMediaTarget {
        let scoped = HostScopedThreadID.format(environmentID: env, threadID: rawThreadID)
        if let card = frames.threadList.lifecycleRecord(forScopedID: scoped),
           let remoteNode = card.remoteMachineNodeID {
            let name = Self.sanitizedMediaMachineName(card.remoteMachineName ?? remoteNode, fallback: remoteNode)
            return LiveSentMediaTarget(
                transportEnvironmentID: card.transportEnvironmentID,
                threadEnvironmentID: remoteNode,
                rawThreadID: card.rawThreadID,
                remoteMachine: RemoteMachineWireTarget(nodeID: remoteNode, name: name)
            )
        }
        if let remote = Self.parseSentMediaRemotePrefix(rawThreadID) {
            let knownName = frames.catalog.fleetPeer(nodeID: remote.nodeID)?.label
                ?? lock.withLock {
                    pairedMachines.values.first(where: { $0.nodeID == remote.nodeID || $0.environmentID == remote.nodeID })?.displayName
                }
            let name = Self.sanitizedMediaMachineName(knownName ?? remote.nodeID, fallback: remote.nodeID)
            return LiveSentMediaTarget(
                transportEnvironmentID: env,
                threadEnvironmentID: remote.nodeID,
                rawThreadID: remote.rawThreadID,
                remoteMachine: RemoteMachineWireTarget(nodeID: remote.nodeID, name: name)
            )
        }
        let isDirectlyPaired = lock.withLock { pairedMachines[env] != nil }
        if !isDirectlyPaired, let peer = frames.catalog.fleetPeer(nodeID: env) {
            let name = Self.sanitizedMediaMachineName(peer.label, fallback: peer.nodeID)
            return LiveSentMediaTarget(
                transportEnvironmentID: peer.transportEnvironmentID,
                threadEnvironmentID: peer.nodeID,
                rawThreadID: rawThreadID,
                remoteMachine: RemoteMachineWireTarget(nodeID: peer.nodeID, name: name)
            )
        }
        return LiveSentMediaTarget(
            transportEnvironmentID: env,
            threadEnvironmentID: env,
            rawThreadID: rawThreadID,
            remoteMachine: nil
        )
    }

    private static func parseSentMediaRemotePrefix(_ value: String) -> (nodeID: String, rawThreadID: String)? {
        guard value.hasPrefix("goat2-remote:") else { return nil }
        let rest = value.dropFirst("goat2-remote:".count)
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let nodeID = String(rest[..<colon]).trimmingCharacters(in: .whitespacesAndNewlines)
        let inner = String(rest[rest.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !nodeID.isEmpty, !inner.isEmpty else { return nil }
        return (nodeID, inner)
    }

    static func sanitizedMediaMachineName(_ raw: String, fallback: String) -> String {
        let cleaned = raw
            .unicodeScalars
            .filter { scalar in
                !CharacterSet.controlCharacters.contains(scalar)
                    && scalar.value != 0x2028
                    && scalar.value != 0x2029
            }
            .map(String.init)
            .joined()
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return cleaned.isEmpty ? fallback : String(cleaned.prefix(256))
    }

    /// Fetch a sent attachment from its paired host (or fleet-relayed peer via `machine: { nodeId, name }`)
    /// using a host-minted capability URL.
    public func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data {
        try Task.checkCancellation()
        let target = try resolveSentMediaTarget(thread: thread)
        let env = target.transportEnvironmentID
        let rawThreadID = target.rawThreadID
        guard !env.isEmpty, !rawThreadID.isEmpty, !attachment.id.isEmpty,
              attachment.sizeBytes >= 0, UInt64(attachment.sizeBytes) <= Self.maxSentAttachmentBytes else {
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
        var assetParams = GoatMcpAppWire.assetURLParams(threadID: rawThreadID, attachmentID: attachment.id)
        if let remoteMachine = target.remoteMachineWire {
            assetParams["machine"] = remoteMachine
        }
        let params = LiveGoatCoreClientProjections.encodeJSON(assetParams)
        let raw = try await performCanonicalRPC(
            environmentID: env,
            method: GoatMcpAppWire.assetURLMethod,
            paramsJSON: params,
            clientRequestID: UUID().uuidString
        )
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
        let relays = LiveGoatCoreClientPairing.resolvedRelays(
            relays: machine.relays,
            direct: machine.direct,
            compiledRelays: bridge.compiledRelays()
        ).relays
        let req = PenHttpRequest(
            requestID: "pen-http-\(UUID().uuidString)",
            nodeID: machine.nodeID,
            remoteNoisePubB64: machine.remoteNoisePubB64,
            localNoiseKeyB64: identity.noiseKeyB64,
            relays: relays,
            direct: machine.direct,
            path: path
        )
        let response = try await bridge.penHttpFetchData(request: req, maxBytes: Self.maxSentAttachmentBytes)
        try Task.checkCancellation()
        guard lock.withLock({ pairedMachines[env] == machine && socketIDByEnv[env] == socket && !revokedEnvIDs.contains(env) }),
              frames.botSettings.snapshot(for: env).canOperate(connected: true) else {
            throw GoatCoreError.environmentOffline(environmentID: env)
        }
        guard (200..<300).contains(response.status),
              !response.data.isEmpty,
              UInt64(response.data.count) <= Self.maxSentAttachmentBytes else {
            throw GoatCoreError.rpcFailure(message: "Could not load attachment (HTTP \(response.status)).")
        }
        return response.data
    }

    static let maxCachedAttachmentPreviewEntries = 16
    static let maxCachedAttachmentPreviewTotalBytes = 24 * 1024 * 1024

    func cacheUploadedAttachmentPreview(environmentID: String, attachmentID: String, data: Data) {
        guard !environmentID.isEmpty, !attachmentID.isEmpty, !data.isEmpty,
              data.count <= Self.maxCachedAttachmentPreviewTotalBytes else { return }
        let key = Self.uploadedAttachmentKey(environmentID: environmentID, attachmentID: attachmentID)
        lock.withLock {
            if let existing = uploadedAttachmentPreviewsByKey.removeValue(forKey: key) {
                uploadedAttachmentPreviewTotalBytes = max(0, uploadedAttachmentPreviewTotalBytes - existing.count)
                uploadedAttachmentPreviewOrder.removeAll { $0 == key }
            }
            uploadedAttachmentPreviewsByKey[key] = data
            uploadedAttachmentPreviewOrder.append(key)
            uploadedAttachmentPreviewTotalBytes += data.count
            while uploadedAttachmentPreviewOrder.count > Self.maxCachedAttachmentPreviewEntries
                || uploadedAttachmentPreviewTotalBytes > Self.maxCachedAttachmentPreviewTotalBytes
            {
                guard let evictedKey = uploadedAttachmentPreviewOrder.first else { break }
                uploadedAttachmentPreviewOrder.removeFirst()
                if let removed = uploadedAttachmentPreviewsByKey.removeValue(forKey: evictedKey) {
                    uploadedAttachmentPreviewTotalBytes = max(0, uploadedAttachmentPreviewTotalBytes - removed.count)
                }
            }
        }
    }

    func cachedUploadedAttachmentPreview(environmentID: String, attachmentID: String) -> Data? {
        guard !environmentID.isEmpty, !attachmentID.isEmpty else { return nil }
        let key = Self.uploadedAttachmentKey(environmentID: environmentID, attachmentID: attachmentID)
        return lock.withLock { uploadedAttachmentPreviewsByKey[key] }
    }

    func hydrateCachedAttachmentPreviews(
        environmentID: String,
        messages: [ThreadMessageItem]
    ) -> [ThreadMessageItem] {
        let hasCache = lock.withLock { !uploadedAttachmentPreviewsByKey.isEmpty }
        guard hasCache else { return messages }
        return messages.map { message in
            hydrateCachedAttachmentPreviews(environmentID: environmentID, message: message)
        }
    }

    func hydrateCachedAttachmentPreviews(
        environmentID: String,
        feed: ThreadFeedSource?
    ) -> ThreadFeedSource? {
        guard let feed else { return nil }
        let hasCache = lock.withLock { !uploadedAttachmentPreviewsByKey.isEmpty }
        guard hasCache else { return feed }
        var changed = false
        let updatedEntries: [ThreadFeedSourceEntry] = feed.entries.map { entry in
            guard case .message(let msg) = entry else { return entry }
            let hydrated = hydrateCachedAttachmentPreviews(environmentID: environmentID, message: msg.item)
            guard hydrated != msg.item else { return entry }
            changed = true
            return .message(ThreadFeedMessage(
                item: hydrated,
                runID: msg.runID,
                intent: msg.intent,
                phase: msg.phase,
                createdAt: msg.createdAt,
                updatedAt: msg.updatedAt,
                checkpoint: msg.checkpoint,
                artifacts: msg.artifacts,
                attachmentCount: msg.attachmentCount
            ))
        }
        guard changed else { return feed }
        return ThreadFeedSource(
            entries: updatedEntries,
            latestRun: feed.latestRun,
            activeWorkStartedAt: feed.activeWorkStartedAt,
            runlessWorkActive: feed.runlessWorkActive
        )
    }

    private func hydrateCachedAttachmentPreviews(
        environmentID: String,
        message: ThreadMessageItem
    ) -> ThreadMessageItem {
        guard !message.attachments.isEmpty else { return message }
        var changed = false
        let updatedAttachments: [ThreadMessageAttachment] = message.attachments.map { att in
            guard att.kind == .image, att.localPreviewData == nil,
                  let cached = cachedUploadedAttachmentPreview(environmentID: environmentID, attachmentID: att.id) else {
                return att
            }
            changed = true
            return ThreadMessageAttachment(
                id: att.id,
                kind: att.kind,
                name: att.name,
                mimeType: att.mimeType,
                sizeBytes: att.sizeBytes,
                source: att.source,
                localPreviewData: cached
            )
        }
        guard changed else { return message }
        return ThreadMessageItem(
            id: message.id,
            role: message.role,
            authorLabel: message.authorLabel,
            body: message.body,
            timestampLabel: message.timestampLabel,
            isStreaming: message.isStreaming,
            createdAt: message.createdAt,
            updatedAt: message.updatedAt,
            localTime: message.localTime,
            toolCalls: message.toolCalls,
            diffPreview: message.diffPreview,
            inlineApproval: message.inlineApproval,
            askRequest: message.askRequest,
            attachments: updatedAttachments,
            inlineAttachmentIDs: message.inlineAttachmentIDs
        )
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
